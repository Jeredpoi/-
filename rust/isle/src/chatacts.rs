//! Чат глазами острова: выполнить команды из ответа ИИ, выбрать файл, диктовка в поле ввода.

use crate::chatview::{Act, HIDDEN, Hit, News};
use crate::toast::{Action, Status};
use crate::voice::Say;
use crate::{App, aiacts, homeacts, journal, panel, theme};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetCapture, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS;

impl App {
    pub fn chat_press(&mut self, h: Hit) {
        let (x, y) = self.body_xy();
        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
        self.wake();
        let act = self.island.panel.chat.press(h, x, y, shift);
        if self.island.panel.chat.dragging() {
            unsafe { SetCapture(self.hwnd) };
        }
        self.chat_act(h, act);
    }

    pub fn chat_act(&mut self, h: Hit, act: Act) {
        match act {
            Act::None => {}
            Act::Copied => self.status("Скопировано", "", crate::textview::COPY, 1200),
            Act::Settings => crate::settings_window::open_at(self.hwnd, "ИИ"),
            Act::Attach => {
                let n = self.with_menu(Self::attach_menu);
                self.chat_attach(n);
            }
            Act::Mic => self.chat_mic(),
            Act::MicCancel => self.chat_mic_cancel(),
            Act::Run(a) => {
                let done = self.ai_run(&a);
                if let Hit::Run(i) = h {
                    self.island.panel.chat.resolved(i, done);
                }
            }
            Act::Open(url) => crate::shell_open(&url, None),
            Act::Removed(s) => self.show_status(Status {
                title: "Разговор удалён".into(),
                sub: "Нажми, чтобы вернуть".into(),
                icon: crate::INFO,
                accent: theme::accent(),
                action: Action::Chat(s),
                ms: 5000,
                important: true,
            }),
        }
        self.keep_chat_list();
        self.dirty = true;
    }

    /// Список разговоров спрятали или вернули — запомнить.
    pub fn keep_chat_list(&mut self) {
        let hidden = self.island.panel.chat.hidden;
        if hidden != crate::ai::flag(&self.settings, HIDDEN, false) {
            self.put_setting(HIDDEN, hidden.into());
        }
    }

    fn attach_menu(&mut self) -> u32 {
        let no = MENU_ITEM_FLAGS(0);
        let items = [(1, "Изображение…".to_string(), no), (2, "Файл…".into(), no)];
        crate::menu::popup(self.hwnd, &items)
    }

    fn chat_attach(&mut self, what: u32) {
        let filter = match what {
            1 => "Картинки\0*.png;*.jpg;*.jpeg;*.gif;*.webp;*.bmp\0\0",
            2 => "Все файлы\0*.*\0Текст и код\0*.txt;*.md;*.csv;*.json;*.xml;*.html;*.py;*.cs;*.js;*.ts;*.log\0\0",
            _ => return,
        };
        let files = self.dialog(move |hwnd| homeacts::pick_files(hwnd, filter, "Прикрепить к сообщению\0"));
        self.island.panel.chat.attach(files);
    }

    /// Микрофон в поле ввода: начать, второй раз — распознать.
    fn chat_mic(&mut self) {
        if self.voice.recording() {
            self.voice.stop(true);
            if self.island.panel.chat.owns_voice() {
                self.island.panel.chat.rec_busy();
            }
            return;
        }
        *self.wave.lock().unwrap_or_else(|e| e.into_inner()) = Default::default();
        self.island.panel.chat.wave = self.wave.clone();
        self.island.panel.chat.rec_start();
        self.voice.start(&self.settings);
    }

    pub fn chat_mic_cancel(&mut self) {
        self.voice.stop(false);
        self.island.panel.chat.rec_end(None, "");
        self.dirty = true;
    }

    /// Новость от диктовки, начатой из чата.
    pub fn chat_voice(&mut self, s: Say) {
        let chat = &mut self.island.panel.chat;
        match s {
            Say::Text(t) => chat.rec_end(Some(t), ""),
            Say::Working => chat.rec_busy(),
            Say::NoMic => chat.rec_end(None, "Микрофон недоступен: занят, отключён или запрещён в Параметрах"),
            Say::Fail(a, b) if b.is_empty() => chat.rec_end(None, a),
            Say::Fail(a, b) => chat.rec_end(None, &format!("{a}: {b}")),
            _ => {}
        }
        self.dirty = true;
    }

    /// Текст с вкладки «Текст» — вопросом в чат.
    pub fn chat_ask(&mut self, text: &str) {
        self.wake();
        self.island.panel.select(panel::CHAT);
        self.island.panel.chat.ask(text, vec![]);
    }

    /// Плашка о новом в чате: клик открывает чат.
    fn chat_note(&mut self, title: &str, sub: &str) {
        let sub: String = sub.split_whitespace().collect::<Vec<_>>().join(" ");
        self.show_status(Status {
            title: title.into(),
            sub: crate::voicecmd::short(&sub, 160),
            icon: crate::voicecmd::TALK,
            accent: theme::accent(),
            action: Action::Tab(panel::CHAT),
            ms: 7000,
            important: true,
        });
    }

    pub fn on_chat(&mut self) {
        for n in self.island.panel.chat.take() {
            match n {
                News::Answer(turn, r) => {
                    if !self.island.panel.chat.is_now(turn) {
                        // команды из такого ответа не выполняем: человек уже занят другим
                        let text = match r {
                            Ok(t) => aiacts::extract(&t).0,
                            Err(e) => e,
                        };
                        let text = if text.trim().is_empty() {
                            "Команда не выполнена: разговор был закрыт".into()
                        } else {
                            text
                        };
                        if self.island.panel.chat.late(turn, text) && self.island.state != crate::island::State::Expanded {
                            self.chat_note("ИИ ответил", "Ответ — в прошлом разговоре");
                        }
                        continue;
                    }
                    self.wake();
                    let (text, acts) = match r {
                        Ok(t) => aiacts::extract(&t),
                        Err(e) => (e, vec![]),
                    };
                    let (ask, now) = self.ai_split(acts);
                    let done: Vec<String> = now.iter().map(|a| self.ai_run(a)).collect();
                    let gap = if text.is_empty() || done.is_empty() { "" } else { "\n\n" };
                    let text = format!("{text}{gap}{}", done.join("\n"));
                    // остров уже свернули — ответ сам о себе скажет
                    if self.island.state != crate::island::State::Expanded {
                        match ask.first() {
                            Some(a) => self.chat_note("ИИ ждёт подтверждения", &a.label()),
                            None => self.chat_note("ИИ ответил", &crate::chatmd::plain(&text)),
                        }
                    }
                    self.island.panel.chat.answered(text, ask);
                }
                News::Title(id, t) => self.island.panel.chat.titled(&id, t),
                News::Limit(a, b) => self.show_status(Status {
                    title: a,
                    sub: b,
                    icon: crate::INFO,
                    accent: theme::status::WARNING,
                    action: Action::None,
                    ms: 6000,
                    important: true,
                }),
                News::File(r) => {
                    if r.is_err() {
                        journal::debug("chat", "вложение не прочиталось");
                    }
                    self.island.panel.chat.attached(r);
                }
                News::Models => {
                    let s = self.settings.clone();
                    self.island.panel.chat.apply(&s);
                }
            }
        }
        self.dirty = true;
    }
}
