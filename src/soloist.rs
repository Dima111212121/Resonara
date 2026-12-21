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
fn mode_file() -> Result<PathBuf, String> {
    Ok(folder()?.with_file_name("use-connect"))
}
pub fn preferred() -> bool {
    !mode_file().is_ok_and(|p| p.exists())
}
pub fn prefer(local: bool) {
    if let Ok(p) = mode_file() {
        if local {
            let _ = fs::remove_file(p);
        } else {
            let _ = fs::write(p, b"connect");
        }
    }
}
pub fn forget() {
    prefer(true);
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
    fn ctl(&self, args: &[&str]) -> Result<std::process::Output, String> {
        wait(
            command(&self.path)
                .args(["ctl", "--data-dir"])
                .arg(folder()?)
                .args(args)
                .stdout(Stdio::piped())
                .spawn()
                .map_err(|e| e.to_string())?,
        )
    }
    fn linked(&mut self, path: &Path) -> Result<Output, String> {
        for ms in [0, 150, 300, 600, 900, 1100] {
            thread::sleep(Duration::from_millis(ms));
            if !self.alive(path) {
                return Err("Soloist завершился. Проверьте ключ, версию и выход Windows.".into());
            }
            let status = self.ctl(&["status"])?;
            if !status.status.success() {
                continue;
            }
            match login(&status.stdout) {
                Some(false) => return Ok(Output::Pairing(path.into())),
                Some(true) => return Ok(Output::Linked(path.into())),
                None => continue,
            }
        }
        Err("Soloist не подтвердил вход. Проверьте версию движка и повторите запуск.".into())
    }
    fn snapshot(&self) -> Result<Value, String> {
        let out = self.ctl(&["now", "--json"])?;
        if !out.status.success() {
            return Err("Нет ответа Soloist. Проверьте подключение в разделе «Звук».".into());
        }
        serde_json::from_slice(&out.stdout)
            .map_err(|_| "Не удалось прочитать состояние Soloist.".into())
    }
    pub fn send(&mut self, path: &Path, cmd: &Cmd) -> Result<Output, String> {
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
            return Ok(Output::State(read_state(&self.snapshot()?)));
        }
        let args = arguments(cmd)?;
        if matches!(cmd, Cmd::Play(_) | Cmd::Resume) {
            let ready = self.linked(path)?;
            if matches!(ready, Output::Pairing(_)) {
                return Ok(ready);
            }
            if self.snapshot()?["is_active"] != true {
                if !self.ctl(&["activate"])?.status.success() {
                    return Err(
                        "Soloist не смог включить выход. В Spotify на ПК выберите Resonara.".into(),
                    );
                }
                let mut active = false;
                for ms in [100, 250, 500, 900, 1300] {
                    thread::sleep(Duration::from_millis(ms));
                    if self.snapshot()?["is_active"] == true {
                        active = true;
                        break;
                    }
                }
                if !active {
                    return Err("Spotify не переключился на Resonara. Выберите её в устройствах Spotify на ПК.".into());
                }
            }
        }
        let out = self.ctl(&args.iter().map(String::as_str).collect::<Vec<_>>())?;
        if !out.status.success() {
            return Err(
                "Soloist отклонил команду. Проверьте доступность записи и вход в Spotify.".into(),
            );
        }
        if let Cmd::Play(h) = cmd {
            for ms in [120, 220, 400, 750, 1100, 1400] {
                thread::sleep(Duration::from_millis(ms));
                let v = self.snapshot()?;
                if let Some(mut n) = read_state(&v) {
                    if crate::sound::matches_request(h, &n, &v) {
                        if h.kind == Kind::Track {
                            if n.hit.name.is_empty() {
                                n.hit.name.clone_from(&h.name)
                            }
                            if n.hit.by.is_empty() {
                                n.hit.by.clone_from(&h.by)
                            }
                            if n.hit.art.is_empty() {
                                n.hit.art.clone_from(&h.art)
                            }
                            if n.hit.ms == 0 {
                                n.hit.ms = h.ms
                            }
                        }
                        return Ok(Output::State(Some(n)));
                    }
                }
            }
            return Err(
                "Soloist не подтвердил запуск трека. Проверьте устройство в «Звук» и повторите ▶."
                    .into(),
            );
        }
        Ok(Output::Sent)
    }
}
fn login(out: &[u8]) -> Option<bool> {
    String::from_utf8_lossy(out)
        .lines()
        .find_map(|line| match line.trim() {
            "logged in: yes" => Some(true),
            "logged in: no" => Some(false),
            _ => None,
        })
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
        Cmd::Shuffle(b) => vec!["shuffle".into(), if *b { "on" } else { "off" }.into()],
        Cmd::Repeat(state) => vec!["repeat".into(), state.to_string()],
        Cmd::Volume(v) => vec!["volume".into(), v.min(&100).to_string()],
        Cmd::Seek(v) => vec!["seek".into(), v.to_string()],
        Cmd::State => vec!["now".into(), "--json".into()],
        _ => return Err("Не удалось выбрать запись Spotify".into()),
    })
}
fn read_state(v: &Value) -> Option<Now> {
    let d = &v["item"]["decorations"];
    let uri = spotify::clean(&v["item"]["uri"]);
    if v["is_active"] != true || v["status"] == "idle" || !spotify::valid_uri(&uri) {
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
        running: v["status"] == "playing",
        position: v["position"]["position_ms"].as_u64().unwrap_or(0),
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
        assert_eq!(arguments(&Cmd::Play(h.clone())).unwrap(), ["play", &h.uri]);
        h.uri = "--api-key".into();
        assert!(arguments(&Cmd::Play(h)).is_err());
        assert_eq!(arguments(&Cmd::State).unwrap(), ["now", "--json"]);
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
    fn live_process_without_login_is_not_ready() {
        assert_eq!(
            login(b"soloist: reachable\r\n  logged in: no\r\n"),
            Some(false)
        );
        assert_eq!(
            login(b"soloist: reachable\n  logged in: yes\n  active device: no\n"),
            Some(true)
        );
        assert_eq!(login(b"soloist: running\n"), None);
    }
    #[test]
    fn buffering_or_another_device_is_not_playing_here() {
        let mut v = serde_json::json!({"is_active":true,"status":"buffering","item":{"uri":"spotify:track:abcdefghijklmnopqrstuv"}});
        assert!(!read_state(&v).unwrap().running);
        v["is_active"] = Value::Bool(false);
        v["status"] = Value::String("playing".into());
        assert!(read_state(&v).is_none());
    }
}
