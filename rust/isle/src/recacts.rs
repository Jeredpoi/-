//! Запись экрана глазами острова: кнопка, Ctrl+Alt+R и плашка в чёлке. Как `Tools.Record` C#-версии:
//! OBS запущен — пишем в нём, иначе сами. Нажатие во время записи — стоп; пауза — отдельной кнопкой в чёлке.

use std::path::Path;

use crate::pill::{PillHit, RecChip};
use crate::recorder::{self, News, RUNNING};
use crate::recpick::Frame;
use crate::toast::{Action, Status};
use crate::{App, ai, journal, obs, recpick, shots, theme};
use serde_json::{Map, Value, json};

const RECORD: &str = crate::homeacts::RECORD;

/// Сочетание записи (`HotkeyRecord`): пустая строка — выключено.
pub fn key(s: &crate::settings::Settings) -> String {
    let k = s.rest.get("HotkeyRecord").and_then(|v| v.as_str());
    k.unwrap_or("Ctrl+Alt+R").into()
}

fn status(title: &str, sub: &str, accent: theme::Rgba, ms: u64, action: Action) -> Status {
    Status {
        title: title.into(),
        sub: sub.into(),
        icon: RECORD,
        accent,
        action,
        ms,
        important: true,
    }
}

fn size(b: u64) -> String {
    let mb = b as f64 / 1_048_576.0;
    if mb < 10.0 {
        format!("{mb:.1} МБ").replace('.', ",")
    } else {
        format!("{mb:.0} МБ")
    }
}

impl App {
    /// Одно поле — поверх свежего файла настроек.
    pub fn put_setting(&mut self, key: &str, v: Value) {
        self.settings.rest.insert(key.into(), v.clone());
        let mut map: Map<String, Value> = crate::storage::load("settings.json");
        map.insert(key.into(), v);
        crate::storage::save("settings.json", &map);
    }

    pub fn record(&mut self) {
        self.collapse();
        if self.rec_picking {
            return; // окно выбора уже открыто
        }
        if let Some(r) = &self.rec {
            if r.state() == RUNNING {
                r.stop();
                self.rec_changed();
            }
            return;
        }
        if obs::running() {
            return obs::press(self.hwnd, &self.settings);
        }
        // установщик закроет Isle и оборвал бы запись
        if crate::update::loading() {
            return self.status("Ставлю обновление", "Запись — после перезапуска", crate::INFO, 5000);
        }
        self.rec_pick(None);
    }

    fn rec_pick(&mut self, preset: Option<recorder::Area>) {
        self.rec_picking = true;
        let hwnd = self.hwnd.0 as isize;
        let sys = ai::flag(&self.settings, "RecordSystemAudio", true);
        let mic = ai::flag(&self.settings, "RecordMic", false);
        std::thread::spawn(move || {
            if preset.is_none() {
                // чёлка успевает свернуться и не мешает выделению
                std::thread::sleep(std::time::Duration::from_millis(crate::homeacts::COLLAPSE_MS));
            }
            let got = recpick::run(preset, sys, mic);
            recorder::push(windows::Win32::Foundation::HWND(hwnd as *mut _), News::Picked(got));
        });
    }

    pub fn on_rec(&mut self) {
        for n in recorder::take() {
            match n {
                News::Want(a) => {
                    if self.rec.is_none() && !self.rec_picking {
                        self.rec_pick(Some(a));
                    }
                }
                News::Picked(got) => {
                    self.rec_picking = false;
                    // вторая запись поверх идущей потеряла бы первую
                    let Some((area, sys, mic)) = got.filter(|_| self.rec.is_none()) else {
                        continue;
                    };
                    let area = area.fit();
                    self.put_setting("RecordSystemAudio", json!(sys));
                    self.put_setting("RecordMic", json!(mic));
                    // сам остров в видео не попадает
                    shots::hold(true);
                    self.rec_frame = Frame::new(area);
                    self.rec = Some(recorder::start(self.hwnd, area, sys, mic));
                }
                News::Started => {
                    let key = key(&self.settings);
                    let sub = if key.is_empty() {
                        "Пауза и стоп — кнопки в чёлке".into()
                    } else {
                        format!("Пауза и стоп — кнопки в чёлке, {key} — стоп")
                    };
                    self.show_status(status("Запись идёт", &sub, theme::status::ERROR, 2500, Action::None));
                }
                News::Saved(p, broke) => {
                    self.rec_over();
                    let mb = std::fs::metadata(&p).map_or(0, |m| m.len());
                    journal::info("record", &format!("сохранено {} МБ", mb >> 20));
                    let sub = format!("{} · {}", name(&p), size(mb));
                    if let Some(why) = broke {
                        let act = Action::Reveal(p.to_string_lossy().into_owned());
                        let sub = format!("{why}. Снятое сохранено: {sub}");
                        self.show_status(status("Запись оборвалась", &sub, theme::status::WARNING, 10_000, act));
                        continue;
                    }
                    self.rec_saved(&sub, Some(&p));
                }
                News::Failed(why) => {
                    self.rec_over();
                    self.show_status(status("Запись не удалась", &why, theme::status::ERROR, 6000, Action::None));
                }
                News::ObsOn => self.show_status(status(
                    "OBS: запись идёт",
                    "Нажми «Запись экрана» ещё раз, чтобы остановить",
                    theme::status::ERROR,
                    3000,
                    Action::None,
                )),
                News::ObsSaved(p) => {
                    let sub = p.as_deref().map_or("В папке записей OBS".into(), name);
                    self.rec_saved(&sub, p.as_deref());
                }
                // пока OBS молчал, запись уже начали другой кнопкой
                News::ObsSilent(_) if self.rec.is_some() || self.rec_picking => {}
                News::ObsSilent(why) => {
                    self.show_status(status("OBS не отвечает — пишу сам", &why, theme::status::WARNING, 4000, Action::None));
                    self.rec_pick(None);
                }
                News::ObsState => {}
            }
        }
        self.rec_changed();
    }

    fn rec_saved(&mut self, sub: &str, p: Option<&Path>) {
        let action = p.map_or(Action::None, |p| Action::Reveal(p.to_string_lossy().into_owned()));
        self.show_status(status("Запись сохранена", sub, theme::status::SUCCESS, 7000, action));
        self.island.pill.cheer();
    }

    /// Записи больше нет: остров снова виден на снимках, если так настроено.
    fn rec_over(&mut self) {
        (self.rec, self.rec_frame) = (None, None);
        shots::hold(false);
    }

    fn rec_changed(&mut self) {
        if let (Some(f), Some(r)) = (&self.rec_frame, &self.rec) {
            f.set_paused(r.paused());
        }
        self.rec_chip();
        self.wake();
        self.dirty = true;
    }

    /// Плашка записи в чёлке: своя — с кнопками, OBS — просто «REC» или «LIVE».
    pub fn rec_chip(&mut self) {
        use std::sync::atomic::Ordering::Relaxed;
        let chip = match &self.rec {
            Some(r) => Some(RecChip {
                own: true,
                text: match r.state() {
                    recorder::SAVING => "Сохраняю".into(),
                    _ => format!("{}:{:02}", r.secs() / 60, r.secs() % 60),
                },
                paused: r.paused(),
                sys: r.sys(),
                mic: r.mic(),
                saving: r.state() == recorder::SAVING,
            }),
            None => match (obs::RECORDING.load(Relaxed), obs::STREAMING.load(Relaxed)) {
                (false, false) => None,
                (true, false) => Some("REC"),
                (false, true) => Some("LIVE"),
                (true, true) => Some("LIVE · REC"),
            }
            .map(|t| RecChip {
                text: t.into(),
                ..Default::default()
            }),
        };
        if chip != self.island.pill.rec {
            self.island.pill.rec = chip;
            self.dirty = true;
        }
    }

    /// Кнопки своей записи в чёлке.
    pub fn rec_press(&mut self, h: PillHit) {
        let Some(r) = self.rec.as_ref().filter(|r| r.state() == RUNNING) else {
            return;
        };
        match h {
            PillHit::RecSys => r.flip_sys(),
            PillHit::RecMic => r.flip_mic(),
            PillHit::RecPause => r.set_pause(true),
            PillHit::RecResume => r.set_pause(false),
            _ => return self.record(),
        }
        self.rec_changed();
    }
}

fn name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}
