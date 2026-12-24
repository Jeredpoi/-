//! Системные значки файлов и программ: достаются в фоне один раз, рисуются из готовых картинок.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::gfx::Gfx;
use crate::home::cover_bitmap;
use crate::media::Cover;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};

/// Приставка ключа, когда пути нет, а есть имя программы и её номер (AUMID).
const APP: &str = "app:";

/// Ключ значка программы по имени и номеру.
pub fn app(name: &str, id: &str) -> String {
    format!("{APP}{name}\n{id}")
}

fn load(key: &str) -> Option<Cover> {
    match key.strip_prefix(APP).and_then(|k| k.split_once('\n')) {
        Some((name, id)) => crate::appicon::find(name, id, None),
        None => crate::shelf::shell_icon(key).ok().filter(crate::appicon::drawn),
    }
}

type Loaded = Arc<Mutex<(HashMap<String, Option<Arc<Cover>>>, bool)>>;

#[derive(Default)]
pub struct Icons {
    data: Loaded,
    asked: Vec<String>,
    ready: RefCell<HashMap<String, ID2D1Bitmap1>>,
}

impl Icons {
    /// Попросить значки (повторно тот же путь не грузится).
    pub fn want(&mut self, paths: impl IntoIterator<Item = String>) {
        let todo: Vec<String> = paths.into_iter().filter(|p| !self.asked.contains(p)).collect();
        if todo.is_empty() {
            return;
        }
        self.asked.extend(todo.iter().cloned());
        let data = self.data.clone();
        std::thread::spawn(move || unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let mut todo = todo;
            // сразу после входа в Windows или с сетевого диска значок приходит не с первого раза
            for pause in [0, 700, 3000, 10_000] {
                std::thread::sleep(std::time::Duration::from_millis(pause));
                todo.retain(|p| {
                    let c = load(p).map(Arc::new);
                    let again = c.is_none();
                    if let Ok(mut d) = data.lock() {
                        d.0.insert(p.clone(), c);
                        d.1 = true;
                    }
                    again
                });
                if todo.is_empty() {
                    break;
                }
            }
            if !todo.is_empty() {
                crate::journal::debug("icons", &format!("без значка осталось: {}", todo.len()));
            }
            if com {
                CoUninitialize();
            }
        });
    }

    /// Пришли новые? `true` — перерисовать.
    pub fn news(&self) -> bool {
        self.data.lock().map(|mut d| std::mem::take(&mut d.1)).unwrap_or(false)
    }

    #[cfg(test)]
    pub fn has(&self, path: &str) -> bool {
        self.data.lock().is_ok_and(|d| d.0.get(path).is_some_and(Option::is_some))
    }

    pub fn rebuild(&self) {
        self.ready.borrow_mut().clear();
    }

    /// Нарисовать значок в квадрат `size`. `false` — его (ещё) нет.
    pub fn draw(&self, g: &Gfx, path: &str, x: f32, y: f32, size: f32, alpha: f32) -> bool {
        let mut ready = self.ready.borrow_mut();
        if !ready.contains_key(path) {
            let src = self.data.lock().ok().and_then(|d| d.0.get(path).cloned().flatten());
            let Some(b) = src.and_then(|c| cover_bitmap(g, &c).ok()) else { return false };
            ready.insert(path.to_string(), b);
        }
        let Some(b) = ready.get(path) else { return false };
        unsafe {
            let sz = b.GetSize();
            let s = size / sz.width.max(sz.height).max(1.0);
            let (w, h) = (sz.width * s, sz.height * s);
            let (l, t) = (x + (size - w) / 2.0, y + (size - h) / 2.0);
            g.ctx.DrawBitmap(
                b,
                Some(&crate::gfx::rect(l, t, l + w, t + h)),
                alpha,
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                None,
                None,
            );
        }
        true
    }
}
