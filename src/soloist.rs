//! Start a separately installed official player. The API key only goes to setup-api-key over stdin.
use super::{
    sound::{Cmd, Now, Output},
    spotify::{self, Hit, Kind},
};
use serde_json::Value;
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;
fn folder() -> Result<PathBuf, String> {
    Ok(crate::db_path()
        .ok_or("Профиль недоступен")?
        .with_file_name("soloist"))
}
fn config() -> Result<PathBuf, String> {
    Ok(folder()?.with_file_name("soloist-path.json"))
}
pub fn saved() -> Option<PathBuf> {
    let path: PathBuf = serde_json::from_slice(&fs::read(config().ok()?).ok()?).ok()?;
    valid(&path).then_some(path)
}
pub fn forget() {
    if let Ok(p) = config() {
        let _ = fs::remove_file(p);
    }
}
fn valid(p: &Path) -> bool {
    p.is_absolute()
        && p.is_file()
        && p.file_name()
            .is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case("soloist.exe"))
}
fn command(p: &Path) -> Command {
    let mut c = Command::new(p);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x08000000);
    }
    c.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    c
}
fn wait(mut child: Child) -> Result<std::process::Output, String> {
    // Drain command output concurrently so a full Windows pipe cannot stall ctl.
    let pump = child.stdout.take().map(|pipe| {
        thread::spawn(move || {
            let mut data = Vec::new();
            pipe.take(1024 * 1024).read_to_end(&mut data).map(|_| data)
        })
    });
    let limit = Instant::now() + Duration::from_secs(12);
    while child.try_wait().map_err(|e| e.to_string())?.is_none() {
        if Instant::now() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Soloist не ответил вовремя.".into());
        }
        thread::sleep(Duration::from_millis(35));
    }
    let mut output = child.wait_with_output().map_err(|e| e.to_string())?;
    if let Some(pump) = pump {
        output.stdout = pump
            .join()
            .map_err(|_| "Сбой чтения Soloist")?
            .map_err(|e| e.to_string())?;
    }
    Ok(output)
}
#[derive(Default)]
pub struct Engine {
    child: Option<Child>,
    path: PathBuf,
}
impl Drop for Engine {
    fn drop(&mut self) {
        self.stop()
    }
}
impl Engine {
    pub fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
    pub fn launch(&mut self, path: &Path, key: Zeroizing<String>) -> Result<Output, String> {
        if !valid(path) {
            return Err("Выберите распакованный официальный soloist.exe.".into());
        }
        let dir = folder()?;
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        if self
            .child
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(None)))
            && self.path == path
            && key.is_empty()
        {
            return Ok(Output::Started);
        }
        self.stop();
        if !key.trim().is_empty() {
            let mut child = command(path)
                .arg("setup-api-key")
                .arg("--data-dir")
                .arg(&dir)
                .stdin(Stdio::piped())
                .spawn()
                .map_err(|e| e.to_string())?;
            let mut input = child.stdin.take().ok_or("Нет канала ввода Soloist")?;
            let ok = writeln!(input, "{}", key.trim()).is_ok();
            drop(input);
            if !wait(child)?.status.success() || !ok {
                return Err("Soloist не принял ключ. Проверьте ключ и версию движка.".into());
            }
        }
        drop(key);
        let mut c = command(path)
            .args(["--device-name", "Resonara", "--ws", "127.0.0.1:0"])
            .arg("--data-dir")
            .arg(&dir)
            .spawn()
            .map_err(|e| e.to_string())?;
        thread::sleep(Duration::from_millis(1000));
        if c.try_wait().map_err(|e| e.to_string())?.is_some() {
            return Err(
                "Soloist завершился. Проверьте ключ, версию движка и устройство вывода.".into(),
            );
        }
        self.child = Some(c);
        self.path = path.to_owned();
        fs::write(
            config()?,
            serde_json::to_vec(path).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        Ok(Output::Started)
    }
    pub fn send(&mut self, path: &Path, cmd: &Cmd) -> Result<Output, String> {
        let args = arguments(cmd)?;
        if !self
            .child
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(None)))
            || self.path != path
        {
            self.launch(path, Zeroizing::new(String::new()))?;
        }
        let make = || -> Result<Command, String> {
            let mut c = command(path);
            c.args(["ctl", "--data-dir"]).arg(folder()?);
            Ok(c)
        };
        if matches!(cmd, Cmd::Play(_)) {
            let _ = wait(make()?.arg("activate").spawn().map_err(|e| e.to_string())?);
        }
        let out = wait(
            make()?
                .args(args)
                .stdout(Stdio::piped())
                .spawn()
                .map_err(|e| e.to_string())?,
        )?;
        if !out.status.success() {
            return Err("Soloist не выполнил команду. Выберите Resonara в меню устройств Spotify в той же сети и повторите.".into());
        }
        if matches!(cmd, Cmd::State) {
            let v: Value = serde_json::from_slice(&out.stdout)
                .map_err(|_| "Обновите Soloist. Не удалось прочитать состояние.")?;
            Ok(Output::State(read_state(&v)))
        } else {
            Ok(Output::Sent)
        }
    }
}
fn arguments(cmd: &Cmd) -> Result<Vec<String>, String> {
    Ok(match cmd {
        Cmd::Play(h) | Cmd::Queue(h) if !h.blocked && spotify::valid_uri(&h.uri) => {
            let queue = matches!(cmd, Cmd::Queue(_));
            if queue && h.kind != Kind::Track {
                return Err("В очередь можно добавить только трек.".into());
            }
            vec![
                if queue { "add-to-queue" } else { "play" }.into(),
                h.uri.clone(),
            ]
        }
        Cmd::Pause => vec!["pause".into()],
        Cmd::Resume => vec!["play".into()],
        Cmd::Next => vec!["next".into()],
        Cmd::Prev => vec!["prev".into()],
        Cmd::Volume(v) => vec!["volume".into(), v.min(&100).to_string()],
        Cmd::Seek(v) => vec!["seek".into(), v.to_string()],
        Cmd::State => vec!["now".into(), "--json".into()],
        _ => return Err("Не удалось выбрать запись Spotify".into()),
    })
}
fn read_state(v: &Value) -> Option<Now> {
    let d = &v["item"]["decorations"];
    let uri = spotify::clean(&v["item"]["uri"]);
    if v["status"] == "idle" || !spotify::valid_uri(&uri) {
        return None;
    }
    let art = d["visual_identity"]["cover"]
        .as_array()
        .and_then(|list| list.first())
        .map(|a| spotify::clean(&a["url"]))
        .unwrap_or_default();
    let by = d["creators"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| spotify::clean(&a["decorations"]["identity"]["name"]))
        .collect::<Vec<_>>()
        .join(", ");
    Some(Now {
        hit: Hit {
            kind: Kind::Track,
            uri,
            name: spotify::clean(&d["identity"]["name"]),
            by,
            art,
            ms: d["playback"]["duration_ms"].as_u64().unwrap_or(0),
            explicit: d["playback"]["content_ratings"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| x == "explicit")),
            blocked: false,
        },
        running: v["status"] == "playing" || v["status"] == "buffering",
        position: v["position"]["position_ms"].as_u64().unwrap_or(0),
        volume: v["volume"].as_u64().map(|x| x.min(100) as u8),
        device: "Resonara · Soloist".into(),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_playable_uris() {
        let mut h = Hit {
            uri: "spotify:track:abcdefghijklmnopqrstuv".into(),
            kind: Kind::Track,
            ..Default::default()
        };
        assert_eq!(arguments(&Cmd::Play(h.clone())).unwrap(), ["play", &h.uri]);
        h.uri = "--api-key".into();
        assert!(arguments(&Cmd::Play(h)).is_err());
        assert_eq!(arguments(&Cmd::State).unwrap(), ["now", "--json"]);
    }
    #[test]
    fn reads_position() {
        let v = serde_json::json!({"status":"playing","item":{"uri":"spotify:track:abcdefghijklmnopqrstuv","decorations":{"identity":{"name":"In the End"},"playback":{"duration_ms":220000}}},"position":{"position_ms":5400},"volume":64});
        let n = read_state(&v).unwrap();
        assert_eq!(n.position, 5400);
        assert!(n.running);
        assert_eq!(n.hit.name, "In the End");
        assert_eq!(n.hit.ms, 220000)
    }
}
