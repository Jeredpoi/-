//! Действия вкладки «Телефон» и новости от странички (`phonelink`).

use std::path::Path;
use std::time::{Duration, Instant};

use crate::caldata;
use crate::island::State;
use crate::phonelink::{self, News};
use crate::phoneview::{Act, Item, LINK, Notice, PHONE, size};
use crate::toast::{Action, Status};
use crate::{App, appcatalog, clip, cliptab, homeacts, journal, panel, shell_open, textview, theme};
use serde_json::{Value, json};
use windows::Win32::UI::Shell::{IShellItem, SHCreateItemFromParsingName};
use windows::core::HSTRING;

const STORE: &str = "ms-windows-store://pdp/?productid=9NMPJ99VJBWV";
pub const PHONE_LINK: &str = "Microsoft.YourPhone_8wekyb3d8bbwe!App";
/// без привязанного телефона столько простоя — и сервер выключается
const IDLE: Duration = Duration::from_secs(15 * 60);

/// Уведомление переслала «Связь с телефоном».
pub fn from_phone(app: &str, id: &str) -> bool {
    let app = app.to_lowercase();
    let id = id.to_lowercase();
    let names = ["связь с телефоном", "phone link", "ваш телефон", "your phone"];
    id.contains("yourphone") || id.contains("phoneexperience") || names.contains(&app.as_str())
}

fn said(title: &str, sub: &str, icon: &'static str, accent: theme::Rgba, ms: u64) -> Status {
    Status {
        title: title.into(),
        sub: sub.into(),
        icon,
        accent,
        action: Action::None,
        ms,
        important: true,
    }
}

impl App {
    fn phone_str(&self, key: &str) -> Option<String> {
        let v = self.settings.rest.get(key).and_then(Value::as_str);
        v.filter(|s| !s.is_empty()).map(Into::into)
    }

    /// Вид узнаёт привязку, https и время из настроек.
    pub fn phone_apply(&mut self) {
        let paired = self.phone_str("PhonePairedName");
        let https = self.settings.rest.get("PhoneHttps").and_then(Value::as_bool).unwrap_or(true);
        let h24 = crate::h24(&self.settings);
        let v = &mut self.island.panel.phone;
        (v.paired, v.https, v.h24) = (paired, https, h24);
        v.refresh();
    }

    /// Привязанный телефон должен достучаться сразу после запуска Isle.
    pub fn phone_boot(&mut self) {
        self.island.panel.phone.attach(self.hwnd, phonelink::WM_PHONE);
        if self.phone_str("PhonePairedName").is_some() {
            self.phone_start();
        }
        self.phone_apply();
    }

    fn phone_start(&mut self) {
        if phonelink::running() {
            return;
        }
        // ключ и порт постоянные: телефон открывает ту же ссылку и после перезапуска
        let token = self.phone_str("PhoneToken").unwrap_or_else(|| {
            let t = phonelink::random(8);
            self.put_setting("PhoneToken", json!(t));
            t
        });
        let saved = self
            .settings
            .rest
            .get("PhonePort")
            .and_then(Value::as_u64)
            .filter(|p| (1024..=65535).contains(p));
        let port = saved.unwrap_or_else(|| 47000 + u64::from_str_radix(&phonelink::random(2), 16).unwrap_or(0) % 2000);
        if saved.is_none() {
            self.put_setting("PhonePort", json!(port));
        }
        phonelink::start(self.hwnd, &token, port as u16);
    }

    /// Каждый такт: вкладку открыли или закрыли, пора ли выключаться.
    pub fn phone_tick(&mut self) {
        let on = self.island.state == State::Expanded && self.island.panel.current == panel::PHONE;
        if on != std::mem::replace(&mut self.phone_open, on) {
            if on {
                self.phone_start();
                self.phone_apply();
                self.island.panel.phone.shown();
            } else {
                self.island.panel.phone.hidden();
            }
            self.dirty = true;
        }
        if on || self.island.panel.phone.paired.is_some() {
            self.phone_used = Instant::now();
        } else if phonelink::running() && self.phone_used.elapsed() > IDLE && phonelink::idle() > IDLE {
            phonelink::stop();
            self.island.panel.phone.refresh();
        }
    }

    pub fn on_phone(&mut self) {
        self.island.panel.phone.on_worker(&self.gfx);
        for n in phonelink::take() {
            match n {
                News::Changed => self.island.panel.phone.refresh(),
                News::Opened(name) => {
                    let new = self.island.panel.phone.paired.is_none();
                    if new {
                        journal::info("phone", "телефон привязан");
                        self.put_setting("PhonePairedName", json!(name));
                        self.island.panel.phone.paired = Some(name);
                    }
                    self.island.panel.phone.connected(new);
                }
                News::Text(t) => self.phone_text(t),
                News::File(p, n, pic) => {
                    self.island.toasts.face = pic.map(std::sync::Arc::new);
                    self.phone_file(&p, n);
                }
                News::Copied(true, photo) => {
                    let what = if photo {
                        "Фото скопировано"
                    } else {
                        "Файл скопирован"
                    };
                    self.show_status(said(what, "", textview::COPY, theme::accent(), 1200));
                }
                News::Copied(false, _) => self.phone_busy(),
            }
        }
        self.wake();
        self.dirty = true;
    }

    fn phone_busy(&mut self) {
        let s = said(
            "Не получилось скопировать",
            "Буфер занят другой программой",
            textview::COPY,
            theme::status::ERROR,
            3000,
        );
        self.show_status(s);
    }

    fn phone_text(&mut self, t: String) {
        clip::ignore(400); // в историю кладём сами, с пометкой «Телефон»
        let ok = clip::copy_text(self.hwnd, &t);
        let hist = &mut self.island.panel.clip.history;
        hist.add_outside("Телефон", Some(&t), &[], &self.settings);
        let cut: String = t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
        self.phone_add(Item {
            text: Some(t),
            ..Default::default()
        });
        let title = if ok {
            "Текст с телефона — в буфере"
        } else {
            "Текст с телефона"
        };
        self.show_status(Status {
            action: Action::Tab(crate::panel::PHONE),
            ..said(title, &cut, PHONE, theme::status::SUCCESS, 3000)
        });
    }

    fn phone_file(&mut self, path: &Path, bytes: u64) {
        let p = path.to_string_lossy().into_owned();
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.island
            .panel
            .clip
            .history
            .add_outside("Телефон", None, std::slice::from_ref(&p), &self.settings);
        let title = if phonelink::is_photo(path) {
            "Фото с телефона"
        } else {
            "Файл с телефона"
        };
        self.show_status(Status {
            action: Action::Reveal(p.clone()),
            ..said(title, &format!("{name} · {}", size(bytes)), PHONE, theme::status::SUCCESS, 3500)
        });
        self.phone_add(Item {
            name: Some(name),
            path: Some(p),
            size: bytes,
            ..Default::default()
        });
    }

    fn phone_add(&mut self, it: Item) {
        self.island.pill.cheer();
        self.island.panel.phone.add(Item {
            time: caldata::to_json_dt(caldata::now()),
            ..it
        });
    }

    /// Уведомление с телефона — ещё и в список на вкладке.
    pub fn phone_notice(&mut self, n: &crate::notify::Note) {
        if from_phone(&n.app, &n.app_id) {
            self.island.panel.phone.add_notice(Notice {
                title: n.title.clone(),
                body: n.body.clone(),
                logo: n.logo.clone(),
                at: caldata::now(),
            });
        }
    }

    /// Файлы — на страничку телефона.
    pub fn phone_offer(&mut self, files: &[String]) {
        self.phone_start(); // без сервера телефон их не увидит
        let n = phonelink::offer(files);
        journal::debug("phone", &format!("на телефон: файлов {n}"));
        self.island.panel.phone.refresh();
        self.dirty = true;
    }

    pub fn phone_act(&mut self, act: Act) {
        self.dirty = true;
        match act {
            Act::None => {}
            Act::CopyLink(None) => {
                let s = said("Адреса пока нет", "Подключи компьютер к Wi-Fi или кабелю", LINK, theme::status::ERROR, 3000);
                self.show_status(s);
            }
            Act::CopyLink(Some(u)) => {
                if clip::copy_text(self.hwnd, &u) {
                    self.show_status(said("Ссылка скопирована", "Открой её в браузере телефона", LINK, theme::accent(), 2000));
                }
            }
            Act::Copy(it) => self.phone_copy(it),
            Act::Open(p) if self.phone_has(&p) => {
                shell_open(&p, None);
                self.phone_fold();
            }
            Act::Folder(p) if self.phone_has(&p) => {
                shell_open("explorer.exe", Some(&format!("/select,\"{p}\"")));
                self.phone_fold();
            }
            Act::Open(_) | Act::Folder(_) => {}
            Act::Https => {
                let on = !self.island.panel.phone.https;
                self.put_setting("PhoneHttps", json!(on));
                self.phone_apply();
            }
            Act::Repair => {
                let t = phonelink::random(8);
                phonelink::set_token(&t);
                self.put_setting("PhoneToken", json!(t));
                self.put_setting("PhonePairedName", Value::Null);
                journal::info("phone", "привязка сброшена, ключ новый");
                self.phone_start();
                self.phone_apply();
            }
            Act::Connect => self.phone_connect(),
            Act::Pick => {
                let files = homeacts::pick_files(self.hwnd, "Все файлы\0*.*\0\0", "Отправить на телефон\0");
                self.after_drag(); // пока выбирали, остров терял фокус
                if !files.is_empty() {
                    self.phone_offer(&files);
                }
            }
            Act::Clip => match clip::paste_text(self.hwnd).filter(|t| !t.trim().is_empty()) {
                Some(t) => {
                    self.phone_start();
                    phonelink::offer_text(&t);
                    self.island.panel.phone.refresh();
                }
                None => self.show_status(said("В буфере нет текста", "", textview::COPY, theme::status::ERROR, 2000)),
            },
        }
    }

    fn phone_has(&mut self, p: &str) -> bool {
        let ok = Path::new(p).is_file();
        if !ok {
            let name = crate::shelf::name_of(p).to_string();
            self.show_status(said("Файла больше нет", &name, PHONE, theme::status::ERROR, 2000));
        }
        ok
    }

    fn phone_fold(&mut self) {
        self.collapse();
    }

    fn phone_copy(&mut self, it: Item) {
        clip::ignore(1500); // в истории он уже есть
        if let Some(t) = &it.text {
            if clip::copy_text(self.hwnd, t) {
                self.show_status(said("Скопировано", "", textview::COPY, theme::accent(), 1200));
            } else {
                self.phone_busy();
            }
            return;
        }
        let photo = it.is_photo();
        let Some(p) = it.path.filter(|p| self.phone_has(p)) else { return };
        let hwnd = self.hwnd.0 as isize;
        // большое фото читается долго — не в потоке окна
        std::thread::spawn(move || {
            let pixels = photo.then(|| crate::clipimg::whole(Path::new(&p))).flatten();
            clip::ignore(1500);
            let ok = clip::copy_file(windows::Win32::Foundation::HWND(hwnd as *mut _), &p, pixels.as_ref());
            phonelink::copied(ok, photo);
        });
    }

    /// «Связь с телефоном»; нет её — Microsoft Store, а не вышло и это — раздел в Параметрах.
    fn phone_connect(&mut self) {
        let app = format!("{}{PHONE_LINK}", appcatalog::APPS_PREFIX);
        let have = unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(app.as_str()), None) }.is_ok();
        journal::info(
            "phone",
            if have {
                "открываю «Связь с телефоном»"
            } else {
                "«Связи с телефоном» нет — открываю Store"
            },
        );
        let ways: &[&str] = if have { &[&app, "ms-phone:"] } else { &[STORE] };
        if ways.iter().chain(&["ms-settings:mobile-devices"]).any(|w| cliptab::shell(w, None)) {
            self.phone_fold();
        } else {
            let s = said("Не открылась «Связь с телефоном»", "Найди её в меню «Пуск»", PHONE, theme::status::ERROR, 3000);
            self.show_status(s);
        }
    }
}
