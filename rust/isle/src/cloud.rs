//! Ответ в облачную сессию Claude Code официальной командой `claude -p --cloud <сессия>`: сообщение
//! встаёт в очередь самой сессии, окно Claude не участвует. Нужны установленный Claude Code и вход в нём.
//! Номер сессии и текст ответа в журнал не пишем.

use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const NO_WINDOW: u32 = 0x0800_0000;
/// Команда только ставит сообщение в очередь и выходит; дольше — что-то не так.
const WAIT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Put {
    Yes,
    /// точно не ушло: можно отвечать другим путём
    No,
    /// неизвестно, ушло ли: повторять нельзя, иначе ответ придёт дважды
    Unknown,
}

/// Номер облачной сессии из аргумента уведомления: `session_…` или `cse_…`.
pub fn session(launch: &str) -> Option<String> {
    ["session_", "cse_"].iter().find_map(|p| {
        launch.match_indices(p).find_map(|(at, _)| {
            // «local_session_…» и «mysession_» — не то
            if launch[..at].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
                return None;
            }
            let id: String = launch[at + p.len()..].chars().take_while(char::is_ascii_alphanumeric).collect();
            (id.len() >= 12).then(|| format!("{p}{id}"))
        })
    })
}

/// Номер любой сессии Claude: облачной или локальной (`local_<uuid>`).
pub fn any_session(s: &str) -> Option<String> {
    session(s).or_else(|| {
        s.match_indices("local_").find_map(|(at, p)| {
            if s[..at].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
                return None;
            }
            let id: String = s[at + p.len()..].chars().take_while(|c| c.is_ascii_hexdigit() || *c == '-').collect();
            (id.len() == 36).then(|| format!("{p}{id}"))
        })
    })
}

/// Где Claude Code: своя установка, PATH, npm, потом тот, что скачало приложение Claude.
fn program() -> Option<PathBuf> {
    let dir = |v: &str| std::env::var_os(v).map(PathBuf::from);
    let mut all: Vec<PathBuf> = dir("USERPROFILE").map(|d| d.join(r".local\bin\claude.exe")).into_iter().collect();
    if let Some(p) = std::env::var_os("PATH") {
        let dirs: Vec<PathBuf> = std::env::split_paths(&p).filter(|d| d.is_absolute()).collect();
        all.extend(dirs.iter().map(|d| d.join("claude.exe")));
        all.extend(dirs.iter().map(|d| d.join("claude.cmd")));
    }
    if let Some(d) = dir("APPDATA") {
        all.push(d.join(r"npm\claude.cmd"));
        let mut own: Vec<_> = std::fs::read_dir(d.join(r"Claude\claude-code")).into_iter().flatten().flatten().collect();
        own.sort_by_key(|e| e.metadata().and_then(|m| m.modified()).ok());
        all.extend(own.iter().rev().map(|e| e.path().join("claude.exe")));
    }
    all.into_iter().find(|p| p.is_file())
}

/// Положить `text` в сессию. Ждёт — звать не из главного потока.
pub fn put(id: &str, text: &str) -> Put {
    let Some(exe) = program() else {
        crate::journal::info("cloud", "Claude Code не установлен");
        return Put::No;
    };
    let began = Instant::now();
    let run = Command::new(exe)
        .args(["-p", "--cloud", id, "--output-format", "json"])
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(NO_WINDOW)
        .spawn();
    let Ok(mut run) = run else {
        crate::journal::info("cloud", "Claude Code не запустился");
        return Put::No;
    };
    // текст — через ввод, а не в командной строке: её видят другие программы
    if let Some(mut i) = run.stdin.take() {
        let _ = i.write_all(text.as_bytes());
    }
    let code = loop {
        match run.try_wait() {
            Ok(Some(s)) => break s.code(),
            Ok(None) if began.elapsed() < WAIT => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = run.kill();
                let _ = run.wait();
                crate::journal::info("cloud", "Claude Code не ответил вовремя");
                return Put::Unknown;
            }
        }
    };
    let mut out = String::new();
    if let Some(mut o) = run.stdout.take() {
        let _ = std::io::Read::read_to_string(&mut o, &mut out);
    }
    let put = verdict(code, &out);
    crate::journal::info(
        "cloud",
        &format!("ответ в облачную сессию: {put:?}, код {code:?}, {} мс", began.elapsed().as_millis()),
    );
    put
}

fn verdict(code: Option<i32>, out: &str) -> Put {
    let ok = serde_json::from_str::<serde_json::Value>(out.trim()).ok().and_then(|v| v["ok"].as_bool());
    match (ok, code) {
        (Some(true), _) => Put::Yes,
        (Some(false), _) => Put::No,
        // ошибки настройки (нет входа, запрет организации) приходят без JSON
        (None, Some(c)) if c != 0 => Put::No,
        _ => Put::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn номер_сессии_из_уведомления() {
        let id = "session_01AbCdEfGhIjKlMn";
        for l in [
            format!("claude://claude.ai/code/{id}"),
            format!("action=open&id={id}&x=1"),
            format!("https://claude.ai/code/{id}?a=b"),
            format!("claude%3A%2F%2Fcode%2F..={id}"),
        ] {
            assert_eq!(session(&l).as_deref(), Some(id), "{l}");
        }
        assert_eq!(session("x=cse_0123456789abcd").as_deref(), Some("cse_0123456789abcd"));
        assert_eq!(session("local_session_0123456789abcd"), None);
        assert_eq!(session("session_id=5"), None);
        let local = "local_01234567-89ab-cdef-0123-456789abcdef";
        assert_eq!(any_session(&format!("session-{local}")).as_deref(), Some(local));
        assert_eq!(any_session(&format!("session-{id}")).as_deref(), Some(id));
        assert_eq!(any_session("local_0123"), None);
    }

    #[test]
    fn ушло_ли() {
        assert_eq!(verdict(Some(0), r#"{"ok":true,"session_id":"x","url":"y"}"#), Put::Yes);
        assert_eq!(verdict(Some(1), r#"{"ok":false,"session_id":"x","error":"archived"}"#), Put::No);
        assert_eq!(verdict(Some(1), ""), Put::No);
        assert_eq!(verdict(Some(0), "что-то новое"), Put::Unknown, "второй раз слать нельзя");
    }
}
