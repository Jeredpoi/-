//! Музыка из любого плеера, который отдаёт данные в системные медиа-кнопки Windows (SMTC).
//! Всё общение с Windows — в отдельном потоке: вызовы WinRT бывают медленными, интерфейс не ждёт.
//! Поток кладёт снимок состояния в общую ячейку и будит окно сообщением.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::journal;
use windows::Foundation::{AsyncStatus, IAsyncOperation, TypedEventHandler};
use windows::Graphics::Imaging::*;
use windows::Media::Control::*;
use windows::Media::MediaPlaybackAutoRepeatMode;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::Result;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

/// Обложка: пиксели BGRA (с умноженной альфой), уже уменьшенные.
#[derive(Clone)]
pub struct Cover {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

#[derive(Clone, Default)]
pub struct Info {
    pub has_session: bool,
    pub title: String,
    pub artist: String,
    pub source: String,
    pub playing: bool,
    pub pos: f64, // секунды на момент `stamp`
    pub dur: f64,
    pub stamp: Option<Instant>,
    pub seekable: bool,
    pub shuffle: Option<bool>, // None — плеер не умеет
    pub repeat: Option<Repeat>,
    pub cover: Option<Arc<Cover>>,
    /// Сколько всего медиасессий в системе (значок источника на «Главной»).
    pub sources: u32,
    /// Все источники — для меню выбора.
    pub list: Arc<Vec<Source>>,
    /// Выбранный вручную источник (None — сам, по тому, что играет).
    pub preferred: Option<String>,
}

/// Источник музыки в меню «Главной».
#[derive(Clone, Default)]
pub struct Source {
    pub id: String,
    pub name: String,
    pub title: String,
    pub playing: bool,
}

impl Info {
    /// Место для слов песни: плеер сообщает время с опозданием, да и глаз читает раньше, чем слышит ухо.
    pub fn sung_pos(&self) -> f64 {
        self.live_pos() + if self.playing { 0.22 } else { 0.0 }
    }

    /// Позиция сейчас: пока играет, время идёт само, без опроса Windows.
    pub fn live_pos(&self) -> f64 {
        let p = match (self.playing, self.stamp) {
            (true, Some(t)) => self.pos + t.elapsed().as_secs_f64(),
            _ => self.pos,
        };
        if self.dur > 0.0 { p.min(self.dur) } else { p }
    }
}

pub enum Cmd {
    Refresh,
    Toggle,
    Next,
    Prev,
    Seek(f64),
    Shuffle,
    Repeat,
    /// перейти к n-му треку очереди (1 — следующий)
    Skip(u32),
    /// выбрать источник (None — автоматически)
    Choose(Option<String>),
}

pub struct Media {
    tx: Sender<Cmd>,
    shared: Arc<Mutex<Info>>,
}

impl Media {
    /// Запустить поток. `msg` придёт окну `hwnd`, когда состояние изменилось.
    pub fn start(hwnd: HWND, msg: u32) -> Self {
        crate::spotify::owner(hwnd, msg);
        let (tx, rx) = channel();
        let shared = Arc::new(Mutex::new(Info::default()));
        let (s, t, h) = (shared.clone(), tx.clone(), hwnd.0 as isize);
        let _ = std::thread::Builder::new().name("media".into()).spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            if let Err(e) = Worker::run(rx, t, s, h, msg) {
                journal::warn("media", &format!("медиа-сессии недоступны: {e}"));
            }
        });
        Self { tx, shared }
    }

    pub fn info(&self) -> Info {
        self.shared.lock().map(|i| i.clone()).unwrap_or_default()
    }

    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
}

struct Worker {
    mgr: GlobalSystemMediaTransportControlsSessionManager,
    session: Option<GlobalSystemMediaTransportControlsSession>,
    tokens: (i64, i64, i64),
    tx: Sender<Cmd>,
    shared: Arc<Mutex<Info>>,
    hwnd: isize,
    msg: u32,
    key: String,
    // оптимистичное состояние после нажатия: Windows сообщает о паузе с опозданием и на миг вернула бы старое
    hold: Option<(Instant, bool)>,
    /// когда перечитать обложку: плеер мог прислать новое название раньше новой картинки
    recheck: Option<Instant>,
    preferred: Option<String>,
    /// названия треков остальных источников — для меню
    titles: std::collections::HashMap<String, String>,
}

/// Сколько ждать ответа плеера. Зависший плеер не отвечает вовсе: ждать его без предела — значит
/// остановить весь поток музыки (кнопки не нажимаются, пауза не замечается).
const WAIT: Duration = Duration::from_millis(1500);

/// Дождаться операции Windows, но не дольше `limit`.
pub fn wait<T: windows::core::RuntimeType + 'static>(op: &IAsyncOperation<T>, limit: Duration) -> Result<T> {
    let t0 = Instant::now();
    while op.Status()? == AsyncStatus::Started {
        if t0.elapsed() >= limit {
            let _ = op.Cancel();
            return Err(windows::core::Error::from_hresult(windows::Win32::Foundation::RPC_E_TIMEOUT));
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    op.GetResults()
}

/// Медиа-клавиша — запасной путь, когда плеер не принял команду напрямую.
fn media_key(vk: VIRTUAL_KEY) {
    let key = |up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                ..Default::default()
            },
        },
    };
    unsafe { SendInput(&[key(false), key(true)], size_of::<INPUT>() as i32) };
}

fn secs(t: windows::Foundation::TimeSpan) -> f64 {
    t.duration as f64 / 1e7
}

/// Имя плеера по идентификатору приложения — коротко и понятно.
pub fn pretty_app(aumid: &str) -> String {
    let a = aumid.to_lowercase();
    for (k, v) in [
        ("spotify", "Spotify"),
        ("chrome", "Google Chrome"),
        ("msedge", "Microsoft Edge"),
        ("firefox", "Firefox"),
        ("yandex", "Яндекс"),
        ("opera", "Opera"),
        ("telegram", "Telegram"),
        ("zunemusic", "Медиаплеер"),
        ("media player", "Медиаплеер"),
        ("vlc", "VLC"),
        ("aimp", "AIMP"),
    ] {
        if a.contains(k) {
            return v.into();
        }
    }
    // Firefox регистрируется хешем папки установки: 16 шестнадцатеричных знаков
    if aumid.len() == 16 && aumid.chars().all(|c| c.is_ascii_hexdigit()) {
        return "Firefox".into();
    }
    let name = aumid.rsplit(['\\', '/']).next().unwrap_or(aumid);
    let name = name.split('!').next().unwrap_or(name);
    name.strip_suffix(".exe").unwrap_or(name).to_string()
}

impl Worker {
    fn run(rx: Receiver<Cmd>, tx: Sender<Cmd>, shared: Arc<Mutex<Info>>, hwnd: isize, msg: u32) -> Result<()> {
        let mgr = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()?.join()?;
        let t1 = tx.clone();
        mgr.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
            let _ = t1.send(Cmd::Refresh);
            Ok(())
        }))?;
        let t2 = tx.clone();
        mgr.SessionsChanged(&TypedEventHandler::new(move |_, _| {
            let _ = t2.send(Cmd::Refresh);
            Ok(())
        }))?;
        let mut w = Worker {
            mgr,
            session: None,
            tokens: (0, 0, 0),
            tx,
            shared,
            hwnd,
            msg,
            key: String::new(),
            hold: None,
            recheck: None,
            preferred: None,
            titles: Default::default(),
        };
        w.refresh();
        loop {
            // события Windows приходят пачками — обновляемся один раз на пачку;
            // раз в 3 с перепроверяем сами: не все плееры шлют события исправно
            let first = match rx.recv_timeout(Duration::from_secs(3)) {
                Ok(c) => Some(c),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            };
            let mut cmds: Vec<Cmd> = first.into_iter().collect();
            std::thread::sleep(Duration::from_millis(15));
            cmds.extend(rx.try_iter());
            for c in cmds {
                if let Err(e) = w.command(c) {
                    journal::debug("media", &format!("команда не прошла: {e}"));
                }
            }
            w.refresh();
        }
    }

    fn pick(&self) -> Option<GlobalSystemMediaTransportControlsSession> {
        // выбранный вручную → играющий сейчас → системный текущий
        if let Some(id) = &self.preferred
            && let Ok(all) = self.mgr.GetSessions()
        {
            for i in 0..all.Size().unwrap_or(0) {
                if let Ok(s) = all.GetAt(i)
                    && s.SourceAppUserModelId().is_ok_and(|a| a.to_string_lossy() == *id)
                {
                    return Some(s);
                }
            }
        }
        let cur = self.mgr.GetCurrentSession().ok();
        let playing = |s: &GlobalSystemMediaTransportControlsSession| {
            s.GetPlaybackInfo().and_then(|p| p.PlaybackStatus()).ok() == Some(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
        };
        if let Some(c) = &cur
            && playing(c)
        {
            return cur;
        }
        if let Ok(all) = self.mgr.GetSessions() {
            for i in 0..all.Size().unwrap_or(0) {
                if let Ok(s) = all.GetAt(i)
                    && playing(&s)
                {
                    return Some(s);
                }
            }
        }
        cur
    }

    /// Все источники для меню. Названия чужих треков спрашиваем коротко: меню важнее, чем медленный плеер.
    fn sources(&mut self) -> Vec<Source> {
        let Ok(all) = self.mgr.GetSessions() else { return Vec::new() };
        let mut out: Vec<Source> = Vec::new();
        let n = all.Size().unwrap_or(0);
        for i in 0..n {
            let Ok(s) = all.GetAt(i) else { continue };
            let id = s.SourceAppUserModelId().map(|h| h.to_string_lossy()).unwrap_or_default();
            if out.iter().any(|o| o.id == id) {
                continue;
            }
            if n > 1
                && let Ok(p) = s.TryGetMediaPropertiesAsync().and_then(|a| wait(&a, Duration::from_millis(250)))
            {
                self.titles.insert(id.clone(), p.Title().map(|h| h.to_string_lossy()).unwrap_or_default());
            }
            out.push(Source {
                name: pretty_app(&id),
                title: self.titles.get(&id).cloned().unwrap_or_default(),
                playing: s.GetPlaybackInfo().and_then(|p| p.PlaybackStatus()).ok() == Some(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing),
                id,
            });
        }
        self.titles.retain(|k, _| out.iter().any(|o| o.id == *k));
        out
    }

    fn attach(&mut self, s: Option<GlobalSystemMediaTransportControlsSession>) {
        if self.session == s {
            return;
        }
        if let Some(old) = &self.session {
            let _ = old.RemoveMediaPropertiesChanged(self.tokens.0);
            let _ = old.RemovePlaybackInfoChanged(self.tokens.1);
            let _ = old.RemoveTimelinePropertiesChanged(self.tokens.2);
        }
        self.session = s;
        if let Some(s) = &self.session {
            // у каждого события свой тип аргументов — обработчик собираем макросом
            macro_rules! on {
                ($ev:ident) => {{
                    let tx = self.tx.clone();
                    s.$ev(&TypedEventHandler::new(move |_, _| {
                        let _ = tx.send(Cmd::Refresh);
                        Ok(())
                    }))
                    .unwrap_or(0)
                }};
            }
            self.tokens = (on!(MediaPropertiesChanged), on!(PlaybackInfoChanged), on!(TimelinePropertiesChanged));
        }
    }

    fn refresh(&mut self) {
        let s = self.pick();
        self.attach(s);
        let mut info = Info::default();
        crate::spotify::PLAYING.store(false, Relaxed);
        let mut thumb = None;
        info.list = Arc::new(self.sources());
        info.sources = info.list.len() as u32;
        info.preferred = self.preferred.clone();
        if let Some(s) = &self.session {
            info.has_session = true;
            info.source = pretty_app(&s.SourceAppUserModelId().map(|h| h.to_string_lossy()).unwrap_or_default());
            if let Ok(p) = s.TryGetMediaPropertiesAsync().and_then(|a| wait(&a, WAIT)) {
                info.title = p.Title().map(|h| h.to_string_lossy()).unwrap_or_default();
                info.artist = p.Artist().map(|h| h.to_string_lossy()).unwrap_or_default();
                thumb = p.Thumbnail().ok();
            }
            if let Ok(pb) = s.GetPlaybackInfo() {
                info.playing = pb.PlaybackStatus().ok() == Some(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing);
                let c = pb.Controls().ok();
                let can =
                    |f: fn(&GlobalSystemMediaTransportControlsSessionPlaybackControls) -> Result<bool>| c.as_ref().and_then(|c| f(c).ok()).unwrap_or(false);
                info.seekable = can(|c| c.IsPlaybackPositionEnabled());
                if can(|c| c.IsShuffleEnabled()) {
                    info.shuffle = Some(pb.IsShuffleActive().and_then(|r| r.Value()).unwrap_or(false));
                }
                if can(|c| c.IsRepeatEnabled()) {
                    info.repeat = Some(match pb.AutoRepeatMode().and_then(|r| r.Value()) {
                        Ok(MediaPlaybackAutoRepeatMode::Track) => Repeat::One,
                        Ok(MediaPlaybackAutoRepeatMode::List) => Repeat::All,
                        _ => Repeat::Off,
                    });
                }
            }
            // повтор и перемешивание точнее знает сам Spotify
            crate::spotify::PLAYING.store(info.source == "Spotify", Relaxed);
            if let Some((on, r)) = crate::spotify::modes() {
                (info.shuffle, info.repeat) = (Some(on), Some(r));
            }
            if let Ok(tl) = s.GetTimelineProperties() {
                info.dur = (secs(tl.EndTime().unwrap_or_default()) - secs(tl.StartTime().unwrap_or_default())).max(0.0);
                info.pos = secs(tl.Position().unwrap_or_default());
                // позиция снята в момент LastUpdatedTime — сдвигаем отсчёт, чтобы время не прыгало назад
                let now = unsafe { GetSystemTimeAsFileTime() };
                let now = ((now.dwHighDateTime as i64) << 32) | now.dwLowDateTime as i64;
                let age = tl.LastUpdatedTime().map(|t| (now - t.universal_time) as f64 / 1e7).unwrap_or(0.0);
                let age = if (0.0..12.0 * 3600.0).contains(&age) { age } else { 0.0 };
                info.stamp = Instant::now().checked_sub(Duration::from_secs_f64(age));
            }
        }
        if let Some((until, playing)) = self.hold {
            if Instant::now() < until && info.playing != playing {
                info.playing = playing;
            } else if Instant::now() >= until {
                self.hold = None;
            }
        }

        let key = format!("{}|{}", info.title, info.artist);
        let changed = key != self.key && !info.title.is_empty();
        {
            let old = self.shared.lock().map(|i| i.clone()).unwrap_or_default();
            if !changed && key == self.key {
                info.cover = old.cover.clone();
                // плеер округляет время: мелкую поправку берём частями, чтобы подсветка слов не дёргалась
                let off = old.live_pos() - info.live_pos();
                if old.playing && info.playing && off.abs() < 0.35 {
                    info.pos = (info.pos + off * 0.7).max(0.0);
                }
            }
            if changed && info.pos > 3.0 && old.title != info.title {
                // плееры иногда присылают позицию прошлого трека — новый начинается с нуля
                info.pos = 0.0;
                info.stamp = Some(Instant::now());
            }
        }
        // сначала текст и время, обложку догружаем следом — не ждём её
        if changed {
            self.recheck = Some(Instant::now() + Duration::from_secs(2));
        }
        let again = self.recheck.is_some_and(|t| Instant::now() >= t);
        if again {
            self.recheck = None;
        }
        let need_cover = (info.cover.is_none() || again) && thumb.is_some();
        self.publish(info.clone());
        if changed {
            // название трека в журнал не пишем (пользовательские данные) — только плеер и состояние
            journal::info(
                "media",
                &format!("трек сменился, плеер {}{}", info.source, if info.playing { ", играет" } else { ", пауза" }),
            );
        }
        self.key = key;
        if info.source == "Spotify" && (changed || info.playing) {
            let tx = self.tx.clone();
            crate::spotify::sync(changed, move || {
                let _ = tx.send(Cmd::Refresh);
            });
        }
        if need_cover && let Some(t) = thumb {
            match load_cover(&t) {
                Ok(c) => {
                    if let Ok(mut cur) = self.shared.lock()
                        && cur.title == info.title
                        && cur.cover.as_ref().is_none_or(|o| o.bgra != c.bgra)
                    {
                        cur.cover = Some(Arc::new(c));
                    }
                    self.notify();
                }
                Err(e) => journal::debug("media", &format!("обложка не загрузилась: {e}")),
            }
        }
    }

    fn publish(&self, info: Info) {
        if let Ok(mut cur) = self.shared.lock() {
            *cur = info;
        }
        self.notify();
    }

    fn notify(&self) {
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as *mut _)), self.msg, WPARAM(0), LPARAM(0));
        }
    }

    fn command(&mut self, c: Cmd) -> Result<()> {
        if let Cmd::Choose(id) = c {
            self.preferred = id;
            return Ok(());
        }
        let Some(s) = self.session.clone() else {
            // Windows не видит плеер — остаются медиа-клавиши
            match c {
                Cmd::Toggle => media_key(VK_MEDIA_PLAY_PAUSE),
                Cmd::Next => media_key(VK_MEDIA_NEXT_TRACK),
                Cmd::Prev => media_key(VK_MEDIA_PREV_TRACK),
                _ => {}
            }
            return Ok(());
        };
        let short = Duration::from_millis(700);
        match c {
            Cmd::Refresh | Cmd::Choose(_) => {}
            Cmd::Toggle => {
                // интерфейс меняется сразу, Windows догонит
                let playing = !self.shared.lock().map(|i| i.playing).unwrap_or(false);
                self.hold = Some((Instant::now() + Duration::from_millis(1500), playing));
                if let Ok(mut cur) = self.shared.lock() {
                    cur.pos = cur.live_pos();
                    cur.stamp = Some(Instant::now());
                    cur.playing = playing;
                }
                self.notify();
                if !wait(&s.TryTogglePlayPauseAsync()?, short)? {
                    // отказал явно (а не промолчал: иначе пауза могла бы нажаться дважды)
                    journal::debug("media", "плеер не принял паузу — нажата медиа-клавиша");
                    media_key(VK_MEDIA_PLAY_PAUSE);
                }
            }
            Cmd::Next => {
                if !wait(&s.TrySkipNextAsync()?, short)? {
                    media_key(VK_MEDIA_NEXT_TRACK);
                }
            }
            Cmd::Skip(n) => {
                // Spotify умеет только «дальше»
                for k in 0..n {
                    if k > 0 {
                        std::thread::sleep(Duration::from_millis(350));
                    }
                    if !wait(&s.TrySkipNextAsync()?, short)? {
                        break;
                    }
                }
            }
            Cmd::Prev => {
                if !wait(&s.TrySkipPreviousAsync()?, short)? {
                    media_key(VK_MEDIA_PREV_TRACK);
                }
            }
            Cmd::Seek(sec) => {
                if let Ok(mut cur) = self.shared.lock() {
                    cur.pos = sec;
                    cur.stamp = Some(Instant::now());
                }
                self.notify();
                wait(&s.TryChangePlaybackPositionAsync((sec * 1e7) as i64)?, short)?;
            }
            Cmd::Shuffle => {
                let on = self.shared.lock().ok().and_then(|i| i.shuffle).unwrap_or(false);
                let ok = crate::spotify::set_shuffle(!on) || wait(&s.TryChangeShuffleActiveAsync(!on)?, short)?;
                journal::info(
                    "media",
                    &format!("перемешивание: {}{}", if on { "выкл" } else { "вкл" }, if ok { "" } else { " — плеер отказал" }),
                );
            }
            Cmd::Repeat => {
                let cur = self.shared.lock().ok().and_then(|i| i.repeat).unwrap_or_default();
                let (next, mode, to) = match cur {
                    Repeat::Off => ("все", MediaPlaybackAutoRepeatMode::List, Repeat::All),
                    Repeat::All => ("один", MediaPlaybackAutoRepeatMode::Track, Repeat::One),
                    Repeat::One => ("выкл", MediaPlaybackAutoRepeatMode::None, Repeat::Off),
                };
                let ok = crate::spotify::set_repeat(to) || wait(&s.TryChangeAutoRepeatModeAsync(mode)?, short)?;
                journal::info("media", &format!("повтор: {next}{}", if ok { "" } else { " — плеер отказал" }));
            }
        }
        Ok(())
    }
}

/// Сторона уменьшенной обложки, пикселей: карточка 84 DIP, на 4K при 200 % — 168, с запасом.
const COVER_PX: u32 = 200;

fn load_cover(r: &windows::Storage::Streams::IRandomAccessStreamReference) -> Result<Cover> {
    load_image(r, COVER_PX)
}

/// Картинка из потока WinRT, уменьшенная так, чтобы короткая сторона стала не больше `side` пикселей.
pub fn load_image(r: &windows::Storage::Streams::IRandomAccessStreamReference, side: u32) -> Result<Cover> {
    let stream = wait(&r.OpenReadAsync()?, WAIT)?;
    let dec = wait(&BitmapDecoder::CreateAsync(&stream)?, WAIT)?;
    let (w, h) = (dec.OrientedPixelWidth()?.max(1), dec.OrientedPixelHeight()?.max(1));
    // уменьшаем так, чтобы короткая сторона стала side (обложка потом обрезается по квадрату)
    let k = (side as f64 / w.min(h) as f64).min(1.0);
    let (sw, sh) = (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1));
    let t = BitmapTransform::new()?;
    t.SetScaledWidth(sw)?;
    t.SetScaledHeight(sh)?;
    t.SetInterpolationMode(BitmapInterpolationMode::Fant)?;
    let px = wait(
        &dec.GetPixelDataTransformedAsync(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Premultiplied,
            &t,
            ExifOrientationMode::RespectExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )?,
        WAIT,
    )?;
    let data = px.DetachPixelData()?;
    Ok(Cover {
        w: sw,
        h: sh,
        bgra: data.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn имена_плееров() {
        assert_eq!(pretty_app("Spotify.exe"), "Spotify");
        assert_eq!(pretty_app("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), "Медиаплеер");
        assert_eq!(pretty_app(r"C:\Apps\foobar2000.exe"), "foobar2000");
        assert_eq!(pretty_app("Some.App_abc!Main"), "Some.App_abc");
        assert_eq!(pretty_app("308046B0AF4A39CB"), "Firefox");
    }

    #[test]
    fn живая_позиция() {
        let i = Info {
            playing: false,
            pos: 10.0,
            dur: 5.0,
            ..Default::default()
        };
        assert_eq!(i.live_pos(), 5.0);
    }
}
