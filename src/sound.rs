//! A Spotify-only transport. It never submits local tracks to a service.
use crate::spotify::{self, Hit, Kind, Session};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use url::Url;

#[derive(Debug, Clone)]
pub enum Cmd {
    Play(Hit),
    Queue(Hit),
    Pause,
    Resume,
    Next,
    Prev,
    Seek(u64),
    Volume(u8),
    Devices,
    State,
}
#[derive(Default, Clone, Debug)]
pub struct Now {
    pub hit: Hit,
    pub running: bool,
    pub position: u64,
    pub volume: Option<u8>,
    pub device: String,
}
#[derive(Debug)]
pub struct Device {
    pub name: String,
    pub id: String,
    pub active: bool,
}
pub enum Output {
    Sent,
    Devices(Vec<Device>),
    State(Option<Now>),
    Started,
}
pub struct Report {
    pub cmd: Option<Cmd>,
    pub result: Result<Output, String>,
    pub session: Option<Session>,
}
#[derive(Default)]
pub struct Sound {
    pub dialog: bool,
    pub local: bool,
    pub path: PathBuf,
    pub key: String,
    pub engine: Arc<Mutex<crate::soloist::Engine>>,
    pub devices: Vec<Device>,
    pub device: String,
    pub name: String,
    pub now: Option<Now>,
    pub pending: VecDeque<Cmd>,
    pub poll_at: Option<Instant>,
    pub updated: Option<Instant>,
    pub status: String,
    pub queue: Vec<Hit>,
    pub preview: Option<Hit>,
    pub seek: Option<u64>,
    pub gain: Option<u8>,
}
impl Drop for Sound {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.key.zeroize()
    }
}
impl Sound {
    pub fn new() -> Self {
        let mut s = Self::default();
        if !cfg!(test) {
            if let Some(path) = crate::soloist::saved() {
                s.path = path;
                s.local = true
            }
        }
        s
    }
    pub fn pos(&self) -> u64 {
        self.now
            .as_ref()
            .map(|n| {
                n.position
                    .saturating_add(if n.running {
                        self.updated
                            .map(|t| t.elapsed().as_millis() as u64)
                            .unwrap_or(0)
                    } else {
                        0
                    })
                    .min(n.hit.ms)
            })
            .unwrap_or(0)
    }
    pub fn add(&mut self, cmd: Cmd) {
        if matches!(cmd, Cmd::Play(_)) {
            self.pending
                .retain(|c| !matches!(c, Cmd::Play(_) | Cmd::State));
        }
        if self.pending.len() < 50 {
            self.pending.push_back(cmd)
        }
    }
    pub fn accept(&mut self, cmd: Option<Cmd>, result: Result<Output, String>) {
        self.status.clear();
        let mut refresh = false;
        match result {
            Err(e) => {
                self.status = e;
                self.pending.clear();
                self.poll_at = None;
                if self.now.is_none() || matches!(cmd, Some(Cmd::Play(_)) | None) {
                    self.dialog = true
                }
            }
            Ok(Output::Started) => {
                self.status="Soloist запущен. При первом входе выберите Resonara в меню устройств Spotify в той же сети.".into();
            }
            Ok(Output::Devices(devices)) => {
                if devices.is_empty() {
                    self.status =
                        "Активных устройств нет. Запустите Spotify на ПК или настройте Soloist."
                            .into()
                }
                self.devices = devices;
            }
            Ok(Output::Sent) => {
                match cmd {
                    Some(Cmd::Play(h)) => {
                        self.now = Some(Now {
                            hit: h,
                            running: true,
                            device: if self.local {
                                "Resonara".into()
                            } else {
                                self.name.clone()
                            },
                            ..Default::default()
                        });
                        self.updated = Some(Instant::now());
                        self.dialog = false;
                        self.preview = None;
                        self.queue.clear();
                    }
                    Some(Cmd::Queue(h)) => {
                        self.status = format!("В очереди Spotify  ·  {}", h.name);
                        self.queue.push(h);
                    }
                    Some(Cmd::Pause | Cmd::Resume) => {
                        let position = self.pos();
                        if let Some(n) = &mut self.now {
                            n.running = matches!(cmd, Some(Cmd::Resume));
                            n.position = position
                        }
                        self.updated = Some(Instant::now());
                    }
                    Some(Cmd::Seek(v)) => {
                        if let Some(n) = &mut self.now {
                            n.position = v
                        }
                        self.updated = Some(Instant::now());
                    }
                    Some(Cmd::Volume(v)) => {
                        if let Some(n) = &mut self.now {
                            n.volume = Some(v)
                        }
                    }
                    _ => {}
                }
                refresh = self.now.is_some() || !self.queue.is_empty()
            }
            Ok(Output::State(now)) => {
                if let Some(n) = &now {
                    if self
                        .now
                        .as_ref()
                        .is_some_and(|old| old.hit.uri != n.hit.uri)
                        && self.queue.first().is_some_and(|t| t.uri == n.hit.uri)
                    {
                        self.queue.remove(0);
                    }
                }
                self.now = now;
                self.updated = Some(Instant::now());
                self.poll_at = self.now.as_ref().filter(|n| n.running).map(|n| {
                    let wait = if self.local { 5000 } else { 20000 };
                    Instant::now()
                        + Duration::from_millis(
                            n.hit
                                .ms
                                .saturating_sub(n.position)
                                .saturating_add(1100)
                                .clamp(2500, wait),
                        )
                });
            }
        }
        if refresh {
            self.poll_at = Some(Instant::now() + Duration::from_millis(800))
        }
    }
}

fn endpoint(cmd: &Cmd, device: &str) -> Result<(&'static str, Url, Option<Value>), String> {
    let (method, action, body) = match cmd {
        Cmd::Devices => ("GET", "/devices", None),
        Cmd::State => ("GET", "", None),
        Cmd::Play(h) if spotify::valid_uri(&h.uri) && !h.blocked => {
            let body = if h.kind == Kind::Track {
                json!({"uris":[h.uri]})
            } else {
                json!({"context_uri":h.uri})
            };
            ("PUT", "/play", Some(body))
        }
        Cmd::Queue(h)
            if h.uri.starts_with("spotify:track:") && spotify::valid_uri(&h.uri) && !h.blocked =>
        {
            ("POST", "/queue", None)
        }
        Cmd::Resume => ("PUT", "/play", None),
        Cmd::Pause => ("PUT", "/pause", None),
        Cmd::Next => ("POST", "/next", None),
        Cmd::Prev => ("POST", "/previous", None),
        Cmd::Seek(_) => ("PUT", "/seek", None),
        Cmd::Volume(_) => ("PUT", "/volume", None),
        _ => return Err("Запись недоступна в Spotify".into()),
    };
    let mut url = Url::parse(&format!("https://api.spotify.com/v1/me/player{action}")).unwrap();
    if method != "GET" && !device.is_empty() {
        url.query_pairs_mut().append_pair("device_id", device);
    }
    match cmd {
        Cmd::Queue(h) => {
            url.query_pairs_mut().append_pair("uri", &h.uri);
        }
        Cmd::Volume(n) => {
            url.query_pairs_mut()
                .append_pair("volume_percent", &n.min(&100).to_string());
        }
        Cmd::Seek(n) => {
            url.query_pairs_mut()
                .append_pair("position_ms", &n.to_string());
        }
        _ => {}
    }
    Ok((method, url, body))
}
pub fn connect(session: &mut Session, cmd: &Cmd, device: &str) -> Result<Output, String> {
    let (method, url, body) = endpoint(cmd, device)?;
    let v = session
        .request(method, &url, body.as_ref())?
        .unwrap_or_default();
    match cmd {
        Cmd::Devices => Ok(Output::Devices(
            v["devices"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|d| d["is_restricted"] != true)
                .filter_map(|d| {
                    Some(Device {
                        id: d["id"].as_str()?.into(),
                        name: spotify::clean(&d["name"]),
                        active: d["is_active"] == true,
                    })
                })
                .collect(),
        )),
        Cmd::State => {
            let d = &v["device"];
            if !device.is_empty() && d["id"].as_str().is_some_and(|id| id != device) {
                return Ok(Output::State(None));
            }
            Ok(Output::State(spotify::hit(&v["item"], Kind::Track).map(
                |hit| Now {
                    hit,
                    running: v["is_playing"] == true,
                    position: v["progress_ms"].as_u64().unwrap_or(0),
                    volume: if d["supports_volume"] == false {
                        None
                    } else {
                        d["volume_percent"].as_u64().map(|n| n.min(100) as u8)
                    },
                    device: spotify::clean(&d["name"]),
                },
            )))
        }
        _ => Ok(Output::Sent),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn play_and_queue_target_correct_recording() {
        let mut h = Hit {
            kind: Kind::Track,
            uri: "spotify:track:abcdefghijklmnopqrstuv".into(),
            ..Default::default()
        };
        let (m, url, body) = endpoint(&Cmd::Play(h.clone()), "room&x=2").unwrap();
        assert_eq!(m, "PUT");
        assert_eq!(url.path(), "/v1/me/player/play");
        assert_eq!(url.query_pairs().count(), 1);
        assert_eq!(body.unwrap()["uris"][0], h.uri);
        let (m, url, _) = endpoint(&Cmd::Queue(h.clone()), "").unwrap();
        assert_eq!(m, "POST");
        assert_eq!(url.path(), "/v1/me/player/queue");
        h.kind = Kind::Album;
        h.uri = h.uri.replace(":track:", ":album:");
        assert_eq!(
            endpoint(&Cmd::Play(h.clone()), "").unwrap().2.unwrap()["context_uri"],
            h.uri
        );
        assert!(endpoint(&Cmd::Queue(h.clone()), "").is_err());
        h.blocked = true;
        assert!(endpoint(&Cmd::Play(h), "").is_err());
    }
}
