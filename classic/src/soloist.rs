//! Start a separately installed official player. The API key only goes to setup-api-key over stdin.
use super::{
    sound::{Cmd, Now, Output},
    spotify::{self, Hit, Kind},
};
use crate::link;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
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
pub fn configured_before() -> bool {
    config().is_ok_and(|p| p.is_file())
}
pub fn saved() -> Option<PathBuf> {
    let p: PathBuf = serde_json::from_slice(&fs::read(config().ok()?).ok()?).ok()?;
    if valid(&p) {
        Some(p)
    } else {
        crate::install::installed()
    }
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
    let limit = Instant::now() + Duration::from_secs(12);
    while child.try_wait().map_err(|e| e.to_string())?.is_none() {
        if Instant::now() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Soloist не ответил вовремя.".into());
        }
        thread::sleep(Duration::from_millis(35));
    }
    child.wait_with_output().map_err(|e| e.to_string())
}
#[derive(Default)]
pub struct Engine {
    pub initial: Option<u8>,
    child: Option<Child>,
    link: link::Link,
    path: PathBuf,
}
impl Drop for Engine {
    fn drop(&mut self) {
        self.stop()
    }
}
impl Engine {
    pub fn stop(&mut self) {
        self.link = Default::default();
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
        if self.alive(path) && key.trim().is_empty() {
            return self.linked(path);
        }
        crate::install::check(path)?;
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
        let c = command(path)
            .args([
                "--device-name",
                "Resonara",
                "--ws",
                "127.0.0.1:0",
                "--integrator-name",
                "Resonara",
            ])
            .arg("--data-dir")
            .arg(&dir)
            .args(
                self.initial
                    .map(|v| ["--initial-volume".to_owned(), v.min(100).to_string()])
                    .into_iter()
                    .flatten(),
            )
            .spawn()
            .map_err(|e| e.to_string())?;
        self.child = Some(c);
        self.path = path.to_owned();
        fs::write(
            config()?,
            serde_json::to_vec(path).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        self.linked(path)
    }
    fn alive(&mut self, path: &Path) -> bool {
        self.path == path
            && self
                .child
                .as_mut()
                .is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }
    fn request(&mut self, v: Value) -> Result<Value, String> {
        self.link.request(&folder()?, v)
    }
    fn auth(&mut self) -> Result<Value, String> {
        self.request(json!({"command":"get_auth_state"}))
    }
    fn linked(&mut self, path: &Path) -> Result<Output, String> {
        for ms in [0, 100, 200, 350, 550, 900, 1300] {
            thread::sleep(Duration::from_millis(ms));
            if !self.alive(path) {
                return Err("Soloist завершился. Проверьте ключ, версию и выход Windows.".into());
            }
            if let Ok(v) = self.auth() {
                match v["logged_in"].as_bool() {
                    Some(true) => return Ok(Output::Linked(path.to_owned())),
                    Some(false) => return Ok(Output::Pairing(path.to_owned())),
                    None => {}
                }
            }
        }
        Err("Soloist не подтвердил вход. Повторите запуск в настройках звука.".into())
    }
    fn snapshot(&mut self) -> Result<Value, String> {
        self.request(link::command(&Cmd::State)?)
    }
    pub fn send(
        &mut self,
        path: &Path,
        cmd: &Cmd,
        context: impl FnOnce() -> bool,
    ) -> Result<Output, String> {
        if !self.alive(path) {
            let outcome = self.launch(path, Zeroizing::new(String::new()))?;
            if matches!(outcome, Output::Pairing(_)) {
                return Ok(outcome);
            }
        }
        if matches!(cmd, Cmd::Probe) {
            return self.linked(path);
        }
        if matches!(cmd, Cmd::State) {
            let v = self.snapshot()?;
            if v["is_active"] == false {
                return Ok(Output::Away);
            }
            if v["status"] == "buffering" {
                return Ok(Output::Waiting);
            }
            return Ok(Output::State(read_state(&v).map(Box::new)));
        }
        if let Cmd::Repeat(mode) = cmd {
            // Soloist exposes two separate switches, including when turning repeat off.
            for (name, value) in [
                ("set_repeat_track", "track"),
                ("set_repeat_context", "context"),
            ] {
                if *mode != value {
                    self.request(json!({"command":name,"enabled":false}))?;
                }
            }
            if *mode != "off" {
                let name = if *mode == "track" {
                    "set_repeat_track"
                } else {
                    "set_repeat_context"
                };
                self.request(json!({"command":name,"enabled":true}))?;
            }
            return Ok(Output::Sent);
        }
        let request = link::command(cmd)?;
        if matches!(cmd, Cmd::Play(_) | Cmd::Resume) {
            let auth = self.auth()?;
            if auth["logged_in"] != true {
                return Ok(Output::Pairing(path.into()));
            }
            if auth["is_active"] != true {
                self.request(json!({"command":"activate"}))?;
                let mut active = false;
                for ms in [40, 100, 220, 400, 900, 1300] {
                    thread::sleep(Duration::from_millis(ms));
                    if self.auth()?["is_active"] == true {
                        active = true;
                        break;
                    }
                }
                if !active {
                    return Err("Spotify не переключился на Resonara. Выберите её в устройствах Spotify на ПК.".into());
                }
            }
        }
        if !matches!(cmd, Cmd::Play(_)) || !context() {
            self.request(request)?;
        }
        if let Cmd::Volume(goal) = cmd {
            for ms in [0, 25, 70, 160, 300] {
                thread::sleep(Duration::from_millis(ms));
                let v = self.snapshot()?;
                if v["is_active"] != true {
                    return Err("Выход изменился. Проверьте устройство в настройках звука.".into());
                }
                if v["volume"].as_u64() == Some(*goal as u64) {
                    return Ok(Output::Level(*goal));
                }
            }
            return Err(
                "Soloist не подтвердил изменение громкости. Проверьте выход в настройках звука."
                    .into(),
            );
        }
        if let Cmd::Play(h) = cmd {
            for ms in [30, 65, 120, 220, 400, 750, 1100, 1400] {
                thread::sleep(Duration::from_millis(ms));
                let v = self.snapshot()?;
                if let Some(n) = read_state(&v) {
                    if crate::sound::matches_request(h, &n, &v) {
                        return Ok(Output::State(Some(Box::new(n))));
                    }
                }
            }
            return Err(
                "Soloist не подтвердил запуск трека. Проверьте устройство в настройках звука и повторите ▶."
                    .into(),
            );
        }
        Ok(Output::Sent)
    }
}
// Soloist reports an anchor, not necessarily the position at the time of our poll.
// Same clock model as Spotifast, with a stationary fallback on pause.
fn progress(v: &Value, now: u64) -> u64 {
    let anchor = &v["position"];
    let start = anchor["position_ms"].as_u64().unwrap_or(0);
    let time = anchor["timestamp_ms"].as_u64().unwrap_or(0);
    if time == 0 || v["status"] != "playing" {
        return start;
    }
    let speed = anchor["speed"].as_f64().unwrap_or(0.).clamp(0., 4.);
    start.saturating_add((now.saturating_sub(time) as f64 * speed) as u64)
}
fn read_state(v: &Value) -> Option<Now> {
    let d = &v["item"]["decorations"];
    let uri = spotify::clean(&v["item"]["uri"]);
    if v["is_active"] != true || v["status"] == "idle" || !spotify::valid_uri(&uri) {
        return None;
    }
    // Spotifast protocol.rs: Soloist embeds the album and creator entities.
    let covers = if d["visual_identity"]["cover"]
        .as_array()
        .is_some_and(|v| !v.is_empty())
    {
        &d["visual_identity"]["cover"]
    } else {
        &d["parent"]["entity"]["decorations"]["visual_identity"]["cover"]
    };
    let art = covers
        .as_array()
        .and_then(|list| {
            list.iter()
                .find(|row| row["size"] == "default")
                .or_else(|| list.first())
        })
        .map(|a| spotify::clean(&a["url"]))
        .unwrap_or_default();
    let by = d["creators"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| spotify::clean(&a.get("entity").unwrap_or(a)["decorations"]["identity"]["name"]))
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    Some(Now {
        hit: Hit {
            slot: None,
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
        running: v["status"] == "playing",
        position: progress(
            v,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
        ),
        context: spotify::clean(&v["context"]["uri"]),
        volume: v["volume"].as_u64().map(|x| x.min(100) as u8),
        device: "Resonara · Soloist".into(),
        id: String::new(),
        shuffle: v["options"]["shuffle"] == true,
        repeat: spotify::clean(&v["options"]["repeat"]),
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
        assert_eq!(link::command(&Cmd::Play(h.clone())).unwrap()["uri"], h.uri);
        h.uri = "--api-key".into();
        assert!(link::command(&Cmd::Play(h)).is_err());
        assert_eq!(link::command(&Cmd::State).unwrap()["command"], "get_state");
    }
    #[test]
    fn reads_position() {
        let v = serde_json::json!({"is_active":true,"status":"playing","item":{"uri":"spotify:track:abcdefghijklmnopqrstuv","decorations":{"identity":{"name":"In the End"},"playback":{"duration_ms":220000}}},"position":{"position_ms":5400},"volume":64});
        let n = read_state(&v).unwrap();
        assert_eq!(n.position, 5400);
        assert!(n.running);
        assert_eq!(n.hit.name, "In the End");
        assert_eq!(n.hit.ms, 220000)
    }
    #[test]
    fn buffering_or_another_device_is_not_playing_here() {
        let mut v = serde_json::json!({"is_active":true,"status":"buffering","item":{"uri":"spotify:track:abcdefghijklmnopqrstuv"}});
        assert!(!read_state(&v).unwrap().running);
        v["is_active"] = Value::Bool(false);
        v["status"] = Value::String("playing".into());
        assert!(read_state(&v).is_none());
    }

    #[test]
    fn nested_spotifast_metadata_and_clock() {
        let mut v = json!({"is_active":true,"status":"playing","item":{"uri":"spotify:track:abcdefghijklmnopqrstuv","decorations":{"identity":{"name":"Numb"},"playback":{"duration_ms":184000},"creators":[{"entity":{"decorations":{"identity":{"name":"Linkin Park"}}}}],"parent":{"entity":{"decorations":{"visual_identity":{"cover":[{"size":"default","url":"https://i.scdn.co/image/abc"}]}}}}}},"position":{"position_ms":2200,"timestamp_ms":10000,"speed":1.0}});
        let n = read_state(&v).unwrap();
        assert_eq!(n.hit.by, "Linkin Park");
        assert_eq!(n.hit.art, "https://i.scdn.co/image/abc");
        assert_eq!(progress(&v, 12400), 4600);
        assert_eq!(progress(&v, 9000), 2200);
        v["status"] = json!("paused");
        assert_eq!(progress(&v, 12400), 2200);
    }
}
