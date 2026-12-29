//! Загрузки, игры и полноэкранные окна глазами острова.

use std::time::{Duration, Instant};

use crate::downloads::{self, Down, News};
use crate::island::State;
use crate::toast::{Action, Status};
use crate::{App, ai, journal, theme};

const GAMEPAD: &str = "M7.5 8h9a4.5 4.5 0 0 1 4.4 5.5l-.8 3.6a2 2 0 0 1-3.5.8L15 16H9l-1.6 1.9a2 2 0 0 1-3.5-.8l-.8-3.6A4.5 4.5 0 0 1 7.5 8zM8 11v3M6.5 12.5h3M15.5 12h.01M17.5 13.5h.01";
/// сколько «Загружено» держится в чёлке
const DONE: Duration = Duration::from_secs(8);

#[derive(Default)]
pub struct Loads {
    /// что качается сейчас
    now: Option<Down>,
    done_at: Option<Instant>,
    meter: Option<crate::sysctl::Meter>,
    pub front: crate::watch::Watch,
    /// игра, о которой уже сказали, и когда её видели
    game: (String, Option<Instant>),
}

impl App {
    pub fn on_loads(&mut self) {
        for n in downloads::take() {
            match n {
                News::Now(d) => {
                    self.loads.now = d;
                    if self.loads.done_at.is_none() {
                        self.island.pill.set_load(&self.gfx, self.loads.now.clone());
                    }
                }
                News::Done(d) if self.island.state == State::Collapsed && self.island.pill.has_room() => {
                    self.loads.done_at = Some(Instant::now());
                    self.island.pill.set_load(&self.gfx, Some(d));
                    self.island.pill.feel(crate::feel::Feel::Gift);
                }
                News::Done(d) => {
                    self.island.pill.feel(crate::feel::Feel::Gift);
                    let title = if d.steam() {
                        "Загружено в Steam"
                    } else {
                        "Загрузка завершена"
                    };
                    let sub = if d.steam() { d.name.clone() } else { format!("{} · {}", d.source, d.name) };
                    self.load_toast(title, sub, theme::status::SUCCESS, 7000, &d);
                }
                News::Paused(d) => {
                    let sub = format!("{} · {} %", d.name, (d.progress.unwrap_or(0.0) * 100.0) as u32);
                    self.load_toast("Загрузка приостановлена", sub, theme::status::WARNING, 4000, &d);
                }
            }
        }
        self.wake();
        self.dirty = true;
    }

    fn load_toast(&mut self, title: &str, sub: String, accent: theme::Rgba, ms: u64, d: &Down) {
        let folder = d.folder.as_ref().map(|f| f.to_string_lossy().into_owned());
        self.show_status(Status {
            title: title.into(),
            sub,
            icon: crate::DOWNLOAD,
            accent,
            action: folder.map_or(Action::None, Action::Folder),
            ms,
            important: true,
        });
    }

    /// Кнопка папки у готовой загрузки: открыть и убрать плашку.
    pub fn load_folder(&mut self) {
        if let Some(f) = self.island.pill.load().and_then(|d| d.folder.clone()) {
            crate::shell_open(&f.to_string_lossy(), None);
        }
        self.load_over();
    }

    fn load_over(&mut self) {
        self.loads.done_at = None;
        self.island.pill.set_load(&self.gfx, self.loads.now.clone());
        self.wake();
        self.dirty = true;
    }

    /// Каждый такт: срок «Загружено», игра и полноэкранное окно впереди.
    pub fn loads_tick(&mut self) {
        if self.loads.done_at.is_some_and(|t| t.elapsed() > DONE) {
            self.load_over();
        }
        if self.loads.front.poll() {
            let front = self.loads.front.front.clone();
            self.island.hidden = front.full && ai::flag(&self.settings, "HideInFullscreen", true);
            self.game_changed(front.game);
            self.wake();
            self.dirty = true;
        }
        let playing = self.loads.front.front.game.is_some() && ai::flag(&self.settings, "LoadInGames", true);
        let load = playing.then(|| self.loads.meter.get_or_insert_with(crate::sysctl::Meter::new).get());
        self.dirty |= self.island.pill.set_game(load);
    }

    fn game_changed(&mut self, game: Option<String>) {
        let now = Some(Instant::now());
        let Some(name) = game else {
            self.loads.game.1 = now;
            return;
        };
        // вышли на минуту и вернулись — второй раз не объявляем
        let again = self.loads.game.0 == name && self.loads.game.1.is_some_and(|t| t.elapsed().as_secs() < 600);
        self.loads.game = (name, now);
        if again || !ai::flag(&self.settings, "LoadInGames", true) {
            return;
        }
        journal::info("watch", "игровой режим");
        self.show_status(Status {
            title: "Игровой режим".into(),
            sub: "Показываю нагрузку ПК".into(),
            icon: GAMEPAD,
            accent: theme::status::SUCCESS,
            action: Action::None,
            ms: 2800,
            important: true,
        });
    }
}
