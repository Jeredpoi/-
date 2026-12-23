//! Диктовка глазами острова: плашки, волна и вставка текста в прежнее окно.

use crate::island::State;
use crate::toast::{Action, Status};
use crate::voice::{self, Say};
use crate::{App, ai, clip, theme, toast};
use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;

pub const MIC: &str = "M12 3.5a3 3 0 0 0-3 3V12a3 3 0 0 0 6 0V6.5a3 3 0 0 0-3-3M18 11.5a6 6 0 0 1-12 0M12 17.5v3";

impl App {
    /// Ctrl+Alt+D, кнопка на «Главной» или клик по плашке: начать запись, второй раз — распознать.
    pub fn voice_toggle(&mut self) {
        if self.voice.recording() {
            self.voice.stop(true);
            if self.island.panel.chat.owns_voice() {
                self.island.panel.chat.rec_busy();
                self.dirty = true;
                return;
            }
            return self.voice_say("Распознаю…", "", MIC, theme::accent(), 90_000, false);
        }
        let key = crate::voice_key(&self.settings);
        self.voice_begin(&if key.is_empty() {
            "Говори. Клик по плашке — вставить текст".into()
        } else {
            format!("Говори. {key} ещё раз — вставить текст")
        });
    }

    pub fn voice_begin(&mut self, sub: &str) {
        // с открытой панели — фокус обратно в прежнее окно: текст вставится туда
        if self.island.state == State::Expanded {
            self.island.collapse();
            self.begin_anim();
            if !self.prev_fg.is_invalid() {
                unsafe {
                    let _ = SetForegroundWindow(self.prev_fg);
                }
            }
        }
        *self.wave.lock().unwrap_or_else(|e| e.into_inner()) = Default::default();
        self.voice.start(&self.settings);
        self.voice_say("Слушаю…", sub, MIC, theme::status::ERROR, 330_000, true);
    }

    pub fn voice_cancel(&mut self) {
        self.voice.stop(false);
        self.voice_say("Запись отменена", "", MIC, theme::accent(), 1000, false);
    }

    /// Плашка диктовки сменяется на месте.
    pub fn voice_say(&mut self, title: &str, sub: &str, icon: &'static str, accent: theme::Rgba, ms: u64, wave: bool) {
        let s = Status {
            title: title.into(),
            sub: sub.into(),
            icon,
            accent,
            action: Action::None,
            ms,
            important: true,
        };
        self.voice_show(s, wave);
    }

    /// То же, но с действием по клику.
    pub fn voice_show(&mut self, s: Status, wave: bool) {
        self.island.toasts.world = self.island.pill.has_clawd().then(|| self.island.pill.world());
        let wave = wave.then(|| self.wave.clone());
        if self.island.toasts.voice(&self.gfx, s, wave) {
            if let Some((w, h)) = self.island.toasts.cur.as_ref().map(|c| (c.w, c.h)) {
                self.island.show_toast(w, h);
            }
            self.begin_anim();
            self.dirty = true;
        } else if self.island.state != State::Expanded && !self.island.toasts.ringing() {
            self.next_toast();
        }
    }

    pub fn on_voice(&mut self) {
        for s in self.voice.take() {
            // пока распознавали прошлую запись, начали новую — её плашку не трогаем
            let busy = self.voice.recording();
            if self.island.panel.chat.owns_voice() && matches!(s, Say::Text(_) | Say::NoMic | Say::Working | Say::Fail(..)) {
                self.chat_voice(s);
                continue;
            }
            match s {
                Say::Limit(a, b) => self.show_status(Status {
                    title: a,
                    sub: b,
                    icon: crate::INFO,
                    accent: theme::status::WARNING,
                    action: Action::None,
                    ms: 6000,
                    important: true,
                }),
                Say::Text(t) => self.voice_done(t, busy),
                Say::Command(t) => self.command_said(t),
                Say::Answer(t, r) => self.command_answer(t, r),
                Say::Edited(r) => self.command_edited(r),
                _ if busy => {}
                Say::Rewriting(q, n) => self.voice_say(&q, &format!("Переписываю {n} симв.…"), crate::voicecmd::TALK, theme::accent(), 45_000, false),
                Say::NoMic => self.voice_say(
                    "Микрофон недоступен",
                    "Занят другой программой, отключён или запрещён в Параметрах",
                    MIC,
                    theme::status::ERROR,
                    4000,
                    false,
                ),
                Say::Working => self.voice_say("Распознаю…", "", MIC, theme::accent(), 90_000, false),
                Say::Fail(a, b) => self.voice_say(a, &b, MIC, theme::status::ERROR, if b.is_empty() { 2500 } else { 6000 }, false),
            }
        }
    }

    fn voice_done(&mut self, t: String, busy: bool) {
        if !clip::copy_text(self.hwnd, &t) {
            return self.voice_say(
                "Буфер обмена занят",
                "Другая программа его не отпускает — попробуй ещё раз",
                MIC,
                theme::status::ERROR,
                4000,
                false,
            );
        }
        // вставляем туда, где курсор сейчас: за время распознавания окно могли сменить
        if ai::flag(&self.settings, "VoiceAutoPaste", true) && self.island.state != State::Expanded {
            clip::paste_here();
        }
        if !busy {
            let title = format!("Текст в буфере · {} симв.", t.chars().count());
            self.voice_say(&title, &voice::preview(&t), toast::DONE, theme::status::SUCCESS, 4000, false);
        }
    }
}
