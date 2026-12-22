//! Перетаскивание файлов: приём на остров (`IDropTarget`) и вынос файла с полки в другое окно.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use crate::{Ev, push};
use windows::Win32::Foundation::{HWND, POINTL};
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, TYMED_HGLOBAL};
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{BHID_DataObject, DragQueryFileW, HDROP, IShellItem, SHCreateDataObject, SHCreateItemFromParsingName, SHDoDragDrop};
use windows::core::{HSTRING, Ref, Result, implement};

#[implement(IDropTarget)]
struct Target {
    files: AtomicBool,
}

fn format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

fn paths(data: &IDataObject) -> Vec<String> {
    let mut out = Vec::new();
    unsafe {
        let Ok(mut m) = data.GetData(&format()) else { return out };
        let drop = HDROP(m.u.hGlobal.0);
        for i in 0..DragQueryFileW(drop, u32::MAX, None) {
            let len = DragQueryFileW(drop, i, None) as usize;
            let mut buf = vec![0u16; len + 1];
            DragQueryFileW(drop, i, Some(&mut buf));
            out.push(String::from_utf16_lossy(&buf[..len]));
        }
        ReleaseStgMedium(&mut m);
    }
    out.retain(|p| !p.is_empty());
    out
}

impl Target_Impl {
    /// На полке хранится только ссылка, поэтому «переместить» не отвечаем никогда — иначе источник удалит файл.
    fn answer(&self, effect: *mut DROPEFFECT) {
        if effect.is_null() {
            return;
        }
        unsafe {
            let allowed = *effect;
            *effect = if !self.files.load(Relaxed) {
                DROPEFFECT_NONE
            } else if allowed.0 & DROPEFFECT_LINK.0 != 0 {
                DROPEFFECT_LINK
            } else {
                DROPEFFECT(allowed.0 & DROPEFFECT_COPY.0)
            };
        }
    }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let has = data.as_ref().is_some_and(|d| unsafe { d.QueryGetData(&format()) }.is_ok());
        self.files.store(has, Relaxed);
        self.answer(effect);
        if has {
            push(Ev::DragOver(true));
        }
        Ok(())
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.answer(effect);
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        push(Ev::DragOver(false));
        Ok(())
    }

    fn Drop(&self, data: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        push(Ev::DragOver(false));
        let files = data.as_ref().map(paths).unwrap_or_default();
        self.files.store(!files.is_empty(), Relaxed);
        self.answer(effect);
        if !files.is_empty() {
            push(Ev::Dropped(files));
        }
        Ok(())
    }
}

/// Принимать файлы на окно. Нужен `OleInitialize` в этом потоке.
pub fn accept(hwnd: HWND) {
    let t: IDropTarget = Target { files: AtomicBool::new(false) }.into();
    if let Err(e) = unsafe { RegisterDragDrop(hwnd, &t) } {
        crate::journal::warn("shelf", &format!("приём файлов не включился: {:08X}", e.code().0));
    }
}

/// Тащить запись буфера: файлы или текст. Только «копировать»: с «переместить» Проводник забирал бы сам файл.
pub fn drag_clip(hwnd: HWND, files: &[String], text: &str) {
    let r = (|| -> Result<()> {
        unsafe {
            let data: IDataObject = if let [one] = files {
                // один файл — системным объектом: у курсора будет его миниатюра
                let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(one.as_str()), None)?;
                item.BindToHandler(None, &BHID_DataObject)?
            } else {
                let (fmt, bytes) = match crate::clip::hdrop(files) {
                    Some(b) => (CF_HDROP, b),
                    None => (CF_UNICODETEXT, text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()),
                };
                let d: IDataObject = SHCreateDataObject(None, None, None)?;
                let mut m = STGMEDIUM {
                    tymed: TYMED_HGLOBAL.0 as u32,
                    ..Default::default()
                };
                m.u.hGlobal = crate::clip::global_of(&bytes)?;
                let f = FORMATETC { cfFormat: fmt.0, ..format() };
                // после успеха памятью владеет объект
                if let Err(e) = d.SetData(&f, &m, true) {
                    ReleaseStgMedium(&mut m);
                    return Err(e);
                }
                d
            };
            SHDoDragDrop(Some(hwnd), &data, None, DROPEFFECT_COPY)?;
        }
        Ok(())
    })();
    if let Err(e) = r {
        crate::journal::debug("clipboard", &format!("перетаскивание не вышло: {:08X}", e.code().0));
    }
}

/// Тащить файл из острова. Возвращается, когда кнопку мыши отпустили.
pub fn drag_out(hwnd: HWND, path: &str) {
    let r = (|| -> Result<()> {
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
            let data: IDataObject = item.BindToHandler(None, &BHID_DataObject)?;
            SHDoDragDrop(Some(hwnd), &data, None, DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK)?;
        }
        Ok(())
    })();
    if let Err(e) = r {
        crate::journal::debug("shelf", &format!("перетаскивание не вышло: {:08X}", e.code().0));
    }
}
