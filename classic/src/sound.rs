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
    Shuffle(bool),
    Repeat(&'static str),
    Probe,
    Devices,
    State,
}
#[derive(Default, Clone, Debug)]
pub struct Now {
    pub hit: Hit,
    pub running: bool,
    pub position: u64,
    pub context: String,
    pub volume: Option<u8>,
    pub device: String,
    pub id: String,
    pub shuffle: bool,
    pub repeat: String,
}
#[derive(Debug, Clone)]
pub struct Device {
    pub name: String,
    pub id: String,
    pub active: bool,
    pub computer: bool,
    pub kind: String,
}
pub enum Output {
    Away,
    Waiting,
    Sent,
    Level(u8),
    Devices(Vec<Device>),
    State(Option<Box<Now>>),
    Linked(PathBuf),
    Pairing(PathBuf),
}
pub struct Report {
    pub cmd: Option<Cmd>,
    pub result: Result<Output, String>,
    pub session: Option<Session>,
}
#[derive(Default)]
pub struct Sound {
    pub dialog: bool,
    pub working: bool,
    pub list: Option<crate::sequence::Sequence>,
    pub staged: Option<crate::sequence::Sequence>,
    pub syncing: bool,
    failures: u8,
    pub native: Option<Hit>,
    pub resume_position: Option<(String, u64)>,
    pub requested: Option<u8>,
    pub last_slide: Option<Instant>,
    pub linear: bool,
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
    pub unmute: u8,
    pub pairing: Option<Instant>,
    pub resume_after_pair: bool,
    pub fullscreen: bool,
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
        // An explicit Connect target belongs to this session only.
        s.local = true;
        if !cfg!(test) {
            if let Some(path) = crate::soloist::saved() {
                s.path = path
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
    pub fn cancel_wait(&mut self) {
        self.failures = 0;
        self.syncing = false;
        self.requested = None;
        self.gain = None;
        self.resume_after_pair = false;
        self.pairing = None;
        self.poll_at = None;
        self.pending.clear();
        self.status.clear();
    }
    pub fn mode(&mut self, local: bool) {
        if local == self.local {
            return;
        }
        self.cancel_wait();
        self.list = None;
        self.staged = None;
        self.now = None;
        self.seek = None;
        self.gain = None;
        self.native = None;
        self.name.clear();
        self.device.clear();
        self.queue.clear();
        self.local = local;
    }
    pub fn active_source(&self) -> Option<&Hit> {
        self.now.as_ref()?;
        self.list
            .as_ref()
            .map(|l| &l.source)
            .or(self.native.as_ref())
    }
    pub fn stage(&mut self, l: crate::sequence::Sequence) -> Hit {
        let hit = l.current().clone();
        self.staged = Some(l);
        hit
    }
    pub fn step(&mut self, back: bool, natural: bool) -> Option<Hit> {
        let mut l = self.staged.as_ref().or(self.list.as_ref())?.clone();
        if !l.advance(back, natural) {
            return None;
        }
        Some(self.stage(l))
    }
    fn boundary(&mut self, now: Option<&Now>) -> bool {
        let Some(was) = self.now.as_ref() else {
            return false;
        };
        if self.list.is_none()
            || self.staged.is_some()
            || !was.running
            || was.hit.ms == 0
            || self.pos().saturating_add(320) < was.hit.ms
        {
            return false;
        }
        let same = now.is_some_and(|n| {
            n.hit.uri == was.hit.uri && n.running && n.position.saturating_add(1500) >= was.position
        });
        if same {
            return false;
        }
        if let Some(next) = self.step(false, true) {
            if now.is_some_and(|n| n.running && n.hit.uri == next.uri) {
                self.list = self.staged.take();
                return false;
            }
            self.preview = Some(next.clone());
            self.add(Cmd::Play(next));
            self.poll_at = None;
            true
        } else {
            if now.is_some_and(|n| n.running) {
                self.add(Cmd::Pause)
            }
            if let Some(n) = &mut self.now {
                n.position = n.hit.ms;
                n.running = false
            }
            self.poll_at = None;
            self.status = "Список закончился".into();
            true
        }
    }
    pub fn add(&mut self, cmd: Cmd) {
        if matches!(cmd, Cmd::Seek(_)) {
            self.pending
                .retain(|c| !matches!(c, Cmd::Seek(_) | Cmd::State));
        }
        if let Cmd::Volume(v) = cmd {
            self.requested = Some(v);
            self.pending
                .retain(|old| !matches!(old, Cmd::Volume(_) | Cmd::State));
            self.pending.push_front(cmd);
            return;
        }
        if let Cmd::Play(h) = &cmd {
            if self
                .resume_position
                .as_ref()
                .is_some_and(|(uri, _)| *uri != h.uri)
            {
                self.resume_position = None
            }
            self.pending.retain(|c| matches!(c, Cmd::Volume(_)));
            self.seek = None;
            self.gain = None;
        }
        if self.pending.len() < 50 {
            self.pending.push_back(cmd)
        }
    }
    pub fn accept(&mut self, cmd: Option<Cmd>, result: Result<Output, String>) {
        if matches!(cmd, Some(Cmd::Probe)) && self.pairing.is_none() {
            return;
        }
        let newer = self.pending.iter().any(|c| matches!(c, Cmd::Play(_)));
        let play = matches!(cmd, Some(Cmd::Play(_)));
        if matches!(cmd, Some(Cmd::Probe)) && self.pairing.is_some_and(|end| Instant::now() >= end)
        {
            self.cancel_wait();
            self.status = "Время ожидания истекло. Для повтора нажмите ▶.".into();
            return;
        }
        if matches!(cmd, Some(Cmd::Volume(_))) {
            if !self.pending.iter().any(|c| matches!(c, Cmd::Volume(_))) {
                self.requested = None;
            }
            if let Err(e) = &result {
                if self.requested.is_none() {
                    self.status = e.clone();
                    self.poll_at = Some(Instant::now() + Duration::from_millis(200));
                }
                return;
            }
        }
        if !matches!(cmd, Some(Cmd::State | Cmd::Devices)) {
            self.status.clear();
        }
        if result.is_ok() && matches!(cmd, Some(Cmd::Play(_) | Cmd::State)) {
            self.failures = 0
        }
        let mut refresh = false;
        match result {
            Err(e) => {
                if matches!(cmd, Some(Cmd::Devices)) {
                    self.devices.clear();
                    if self.pairing.is_none() {
                        self.status = e
                    }
                    return;
                }
                if !newer {
                    self.resume_after_pair = false;
                    self.pairing = None;
                    if play
                        && !self.local
                        && self.device.is_empty()
                        && e == NO_PC
                        && self.path.is_file()
                    {
                        self.local = true;
                        if let Some(h) = self.preview.clone() {
                            self.add(Cmd::Play(h));
                            return;
                        }
                    }
                    self.status = e;
                    if matches!(cmd, Some(Cmd::State)) {
                        self.failures = self.failures.saturating_add(1);
                        if self.failures >= 3 {
                            self.now = None;
                            self.list = None;
                            self.poll_at = None;
                            self.syncing = false;
                            return;
                        }
                    }
                    if play {
                        self.resume_position = None;
                        self.staged = None;
                    }
                    if self.now.is_some() || play || matches!(cmd, Some(Cmd::State)) {
                        self.syncing = true;
                        self.poll_at = Some(
                            Instant::now()
                                + Duration::from_millis(if matches!(cmd, Some(Cmd::State)) {
                                    1500
                                } else {
                                    180
                                }),
                        );
                    } else {
                        self.poll_at = None
                    }
                    if !matches!(cmd, Some(Cmd::State)) {
                        self.pending.retain(|c| matches!(c, Cmd::Volume(_)))
                    }
                }
            }
            Ok(Output::Waiting) => self.poll_at = Some(Instant::now() + Duration::from_millis(350)),
            Ok(Output::Away) => {
                self.now = None;
                self.list = None;
                self.native = None;
                self.poll_at = None;
                self.syncing = false;
                if !newer {
                    self.status =
                        "Сейчас звук на другом устройстве. Выберите песню, чтобы слушать здесь."
                            .into();
                }
            }
            Ok(Output::Pairing(path)) => {
                self.path = path;
                self.resume_after_pair |= play || cmd.is_none() && self.preview.is_some();
                let end = *self
                    .pairing
                    .get_or_insert_with(|| Instant::now() + Duration::from_secs(120));
                if Instant::now() >= end {
                    self.cancel_wait();
                    self.status =
                        "Вход не подтверждён. Выберите Resonara в Spotify на ПК и нажмите ▶."
                            .into();
                } else {
                    self.poll_at = Some(Instant::now() + Duration::from_secs(2));
                    self.status="В Spotify на ПК выберите «Подключиться к устройству» → Resonara. Жду подключения…".into();
                }
            }
            Ok(Output::Linked(path)) => {
                self.path = path;
                self.pairing = None;
                self.poll_at = None;
                self.status = "Spotify подключён на этом ПК.".into();
                if (self.resume_after_pair || cmd.is_none()) && !newer {
                    if let Some(h) = self.preview.clone() {
                        self.pending.push_front(Cmd::Play(h))
                    }
                }
                self.resume_after_pair = false;
            }
            Ok(Output::Devices(devices)) => {
                if devices.is_empty() && !self.local {
                    self.status =
                        "Активных устройств нет. Запустите Spotify на ПК или настройте Soloist."
                            .into()
                }
                self.devices = devices;
            }
            Ok(Output::Level(actual)) => {
                if let Some(n) = &mut self.now {
                    n.volume = Some(actual)
                }
            }
            Ok(Output::Sent) => {
                match cmd {
                    Some(Cmd::Queue(h)) => {
                        self.status = format!("В очереди Spotify  ·  {}", h.name);
                        self.queue.push(h);
                    }
                    Some(Cmd::Shuffle(on)) => {
                        if let Some(n) = &mut self.now {
                            n.shuffle = on
                        }
                    }
                    Some(Cmd::Repeat(mode)) => {
                        if let Some(n) = &mut self.now {
                            n.repeat = mode.into()
                        }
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
                    _ => {}
                }
                refresh = self.now.is_some() || !self.queue.is_empty()
            }
            Ok(Output::State(snapshot)) => {
                let mut now = snapshot.map(|n| *n);
                if self.syncing && !newer && now.as_ref().is_some_and(|n| n.running) {
                    self.status.clear();
                    self.preview = None
                }
                self.syncing = false;
                if matches!(cmd, Some(Cmd::State)) && !newer && self.boundary(now.as_ref()) {
                    return;
                }
                if play && !newer && now.is_some() {
                    self.native = match &cmd {
                        Some(Cmd::Play(h)) if h.kind != Kind::Track => Some(h.clone()),
                        _ => None,
                    };
                    self.list = self
                        .staged
                        .take()
                        .filter(|s| now.as_ref().is_some_and(|n| n.hit.uri == s.current().uri));
                }
                if let Some(n) = &now {
                    if !n.context.is_empty()
                        && self.native.as_ref().is_some_and(|s| s.uri != n.context)
                    {
                        self.native = None;
                    }
                }
                if let (Some(n), Some(l)) = (&now, &mut self.list) {
                    if !l.follow(&n.hit.uri) {
                        self.list = None
                    }
                }
                if let (Some(n), Some(l)) = (&mut now, &self.list) {
                    let known = l.current();
                    if n.hit.by.is_empty() {
                        n.hit.by.clone_from(&known.by)
                    }
                    if n.hit.art.is_empty() {
                        n.hit.art.clone_from(&known.art)
                    }
                    if n.hit.name.is_empty() {
                        n.hit.name.clone_from(&known.name)
                    }
                    if n.hit.ms == 0 {
                        n.hit.ms = known.ms
                    }
                }
                if let Some(n) = now.as_mut() {
                    let original = match &cmd {
                        Some(Cmd::Play(h)) if h.uri == n.hit.uri => Some(h),
                        _ => self
                            .now
                            .as_ref()
                            .map(|prev| &prev.hit)
                            .filter(|h| h.uri == n.hit.uri)
                            .or_else(|| self.queue.iter().find(|h| h.uri == n.hit.uri)),
                    };
                    if let Some(h) = original {
                        if n.hit.by.is_empty() {
                            n.hit.by.clone_from(&h.by)
                        }
                        if n.hit.art.is_empty() {
                            n.hit.art.clone_from(&h.art)
                        }
                        if n.hit.name.is_empty() {
                            n.hit.name.clone_from(&h.name)
                        }
                        if n.hit.ms == 0 {
                            n.hit.ms = h.ms
                        }
                    }
                }
                if play && !newer && now.is_some() {
                    self.preview = None;
                    if let Some((uri, pos)) = self.resume_position.take() {
                        if now.as_ref().is_some_and(|n| {
                            n.hit.uri == uri && pos > 1000 && pos + 1000 < n.hit.ms
                        }) {
                            self.add(Cmd::Seek(pos));
                        }
                    }
                    self.queue.clear();
                    self.dialog = false;
                    zeroize::Zeroize::zeroize(&mut self.key);
                    if !self.local && !self.device.is_empty() {
                        if let Some(n) = &now {
                            self.device = n.id.clone();
                            self.name = n.device.clone();
                        }
                    }
                }
                if now.is_none() && self.now.as_ref().is_some_and(|n| n.running) {
                    self.status = "Воспроизведение на выбранном устройстве остановлено.".into();
                }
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
                self.poll_at = self.now.as_ref().map(|n| {
                    let wait = if self.local { 1200 } else { 10000 };
                    if !n.running {
                        return Instant::now()
                            + Duration::from_millis(if self.local { 1800 } else { 12000 });
                    }
                    Instant::now()
                        + Duration::from_millis(
                            n.hit
                                .ms
                                .saturating_sub(n.position)
                                .saturating_add(25)
                                .clamp(180, wait),
                        )
                });
            }
        }
        if refresh {
            self.poll_at =
                Some(Instant::now() + Duration::from_millis(if self.local { 90 } else { 450 }))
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
        Cmd::Repeat(_) => ("PUT", "/repeat", None),
        Cmd::Shuffle(_) => ("PUT", "/shuffle", None),
        _ => return Err("Запись недоступна в Spotify".into()),
    };
    let mut url = Url::parse(&format!("https://api.spotify.com/v1/me/player{action}")).unwrap();
    if method != "GET" && !device.is_empty() {
        url.query_pairs_mut().append_pair("device_id", device);
    }
    match cmd {
        Cmd::Shuffle(b) => {
            url.query_pairs_mut()
                .append_pair("state", if *b { "true" } else { "false" });
        }
        Cmd::Repeat(state) => {
            url.query_pairs_mut().append_pair("state", state);
        }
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
trait Api {
    fn call(&mut self, method: &str, url: &Url, body: Option<&Value>) -> Result<Value, String>;
    fn wait(&self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms))
    }
    fn send(&mut self, cmd: &Cmd, device: &str) -> Result<Value, String> {
        let (method, url, body) = endpoint(cmd, device)?;
        self.call(method, &url, body.as_ref())
    }
    fn devices(&mut self) -> Result<Vec<Device>, String> {
        let v = self.send(&Cmd::Devices, "")?;
        Ok(v["devices"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|d| d["is_restricted"] != true)
            .filter_map(|d| {
                let name = spotify::clean(&d["name"]);
                Some(Device {
                    id: d["id"].as_str()?.to_owned(),
                    active: d["is_active"] == true,
                    kind: spotify::clean(&d["type"]),
                    computer: d["type"]
                        .as_str()
                        .is_some_and(|s| s.eq_ignore_ascii_case("computer"))
                        || (d["type"]
                            .as_str()
                            .is_none_or(|s| s.eq_ignore_ascii_case("unknown"))
                            && name.eq_ignore_ascii_case("Spotifast")),
                    name,
                })
            })
            .filter(|d| !d.id.is_empty())
            .collect())
    }
    fn activate(&mut self, d: &Device) -> Result<(), String> {
        self.call(
            "PUT",
            &Url::parse("https://api.spotify.com/v1/me/player").unwrap(),
            Some(&json!({"device_ids":[d.id],"play":false})),
        )?;
        for ms in [250, 400, 650, 1000] {
            self.wait(ms);
            if self
                .devices()?
                .iter()
                .any(|other| other.id == d.id && other.active)
            {
                return Ok(());
            }
        }
        Err(format!(
            "«{}» не подключился. В настройках звука выберите активный компьютер.",
            d.name
        ))
    }
}
impl Api for Session {
    fn call(&mut self, method: &str, url: &Url, body: Option<&Value>) -> Result<Value, String> {
        Ok(self.request(method, url, body)?.unwrap_or_default())
    }
}
const NO_PC: &str = "В настройках звука выберите устройство или подключите Soloist.";
fn choose(list: &[Device], id: &str, name: &str) -> Result<Device, String> {
    if !id.is_empty() {
        if let Some(d) = list.iter().find(|d| d.id == id) {
            return Ok(d.clone());
        }
        let mut matches = list.iter().filter(|d| !name.is_empty() && d.name == name);
        if let (Some(d), None) = (matches.next(), matches.next()) {
            return Ok(d.clone());
        }
        return Err(
            "Выбранное устройство изменилось. Выберите его снова в настройках звука.".into(),
        );
    }
    if let Some(d) = list.iter().find(|d| d.active && d.computer) {
        return Ok(d.clone());
    }
    if let Ok(host) = std::env::var("COMPUTERNAME") {
        let mut pcs = list
            .iter()
            .filter(|d| d.computer && d.name.eq_ignore_ascii_case(&host));
        if let (Some(d), None) = (pcs.next(), pcs.next()) {
            return Ok(d.clone());
        }
    }
    Err(NO_PC.into())
}
fn state(v: &Value, id: &str) -> Option<Now> {
    let d = &v["device"];
    if (!id.is_empty() && d["id"].as_str() != Some(id)) || d["is_active"] == false {
        return None;
    }
    Some(Now {
        hit: spotify::hit(&v["item"], Kind::Track)?,
        running: v["is_playing"] == true,
        context: spotify::clean(&v["context"]["uri"]),
        position: v["progress_ms"].as_u64().unwrap_or(0),
        volume: if d["supports_volume"] == false {
            None
        } else {
            d["volume_percent"].as_u64().map(|n| n.min(100) as u8)
        },
        device: spotify::clean(&d["name"]),
        id: spotify::clean(&d["id"]),
        shuffle: v["shuffle_state"] == true,
        repeat: spotify::clean(&v["repeat_state"]),
    })
}
pub(super) fn matches_request(h: &Hit, n: &Now, v: &Value) -> bool {
    n.running
        && if h.kind == Kind::Track {
            n.hit.uri == h.uri || v["item"]["linked_from"]["uri"] == h.uri
        } else {
            v["context"]["uri"] == h.uri
        }
}
// Adapted from Spotifast's PlayRequest body. Use the original item index,
// including positions skipped while parsing unavailable playlist entries.
pub fn context_body(l: &crate::sequence::Sequence) -> Option<Value> {
    if l.shuffle
        || !spotify::valid_uri(&l.source.uri)
        || !matches!(l.source.kind, Kind::Playlist | Kind::Album)
    {
        return None;
    }
    let index = l.current().slot?;
    Some(json!({"context_uri":l.source.uri,"offset":{"position":index}}))
}
fn contextual(api: &mut impl Api, id: &str, body: &Value) -> Result<(), String> {
    let (_, url, _) = endpoint(&Cmd::Resume, id)?;
    api.call("PUT", &url, Some(body))?;
    Ok(())
}
pub fn local_context(s: &mut Session, body: &Value) -> bool {
    let Ok(devices) = s.devices() else {
        return false;
    };
    let mut matched = devices.iter().filter(|d| d.name == "Resonara" && d.active);
    let (Some(d), None) = (matched.next(), matched.next()) else {
        return false;
    };
    contextual(s, &d.id, body).is_ok()
}
#[cfg(test)]
fn play(api: &mut impl Api, h: &Hit, id: &str, name: &str) -> Result<Output, String> {
    play_with(api, h, id, name, None)
}
fn play_with(
    api: &mut impl Api,
    h: &Hit,
    id: &str,
    name: &str,
    context: Option<&Value>,
) -> Result<Output, String> {
    let cmd = Cmd::Play(h.clone());
    endpoint(&cmd, id)?; // Never transfer playback for invalid or unavailable content.
    let mut target = choose(&api.devices()?, id, name)?;
    if !target.active {
        api.activate(&target)?
    }
    let mut send = |device: &str| -> Result<(), String> {
        if let Some(body) = context {
            contextual(api, device, body)
        } else {
            api.send(&cmd, device).map(|_| ())
        }
    };
    if let Err(e) = send(&target.id) {
        if e != spotify::NO_DEVICE {
            return Err(e);
        }
        target = choose(&api.devices()?, &target.id, &target.name)?;
        api.activate(&target)?;
        if let Some(body) = context {
            contextual(api, &target.id, body)?
        } else {
            api.send(&cmd, &target.id)?;
        }
    }
    for ms in [220, 380, 650, 1000, 1400] {
        api.wait(ms);
        let v = api.send(&Cmd::State, "")?;
        if let Some(n) = state(&v, &target.id) {
            if matches_request(h, &n, &v) {
                return Ok(Output::State(Some(Box::new(n))));
            }
        }
    }
    Err(format!(
        "«{}» не подтвердил запуск. Проверьте выход в настройках звука и повторите ▶.",
        target.name
    ))
}
pub fn connect(
    session: &mut Session,
    cmd: &Cmd,
    device: &str,
    name: &str,
    context: Option<&Value>,
) -> Result<Output, String> {
    match cmd {
        Cmd::Devices => Ok(Output::Devices(session.devices()?)),
        Cmd::Play(h) => play_with(session, h, device, name, context),
        Cmd::State => {
            let v = session.send(cmd, device)?;
            if !device.is_empty() && v["device"]["id"].as_str().is_some_and(|id| id != device) {
                return Ok(Output::Away);
            }
            Ok(Output::State(state(&v, device).map(Box::new)))
        }
        Cmd::Volume(level) => {
            session.send(cmd, device)?;
            for wait in [100, 260, 480] {
                session.wait(wait);
                if let Some(n) = state(&session.send(&Cmd::State, device)?, device) {
                    if n.volume == Some(*level) {
                        return Ok(Output::Level(*level));
                    }
                }
            }
            Err("Устройство Spotify не подтвердило громкость.".into())
        }
        _ => {
            session.send(cmd, device)?;
            Ok(Output::Sent)
        }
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
    fn song() -> Hit {
        Hit {
            kind: Kind::Track,
            uri: "spotify:track:abcdefghijklmnopqrstuv".into(),
            name: "In the End".into(),
            ..Default::default()
        }
    }
    #[derive(Default)]
    struct Mock {
        replies: VecDeque<Result<Value, String>>,
        log: Vec<(String, Url, Option<Value>)>,
    }
    impl Api for Mock {
        fn call(&mut self, m: &str, u: &Url, b: Option<&Value>) -> Result<Value, String> {
            self.log.push((m.into(), u.clone(), b.cloned()));
            self.replies.pop_front().expect("unexpected command")
        }
        fn wait(&self, _: u64) {}
    }
    fn devices(id: &str, active: bool) -> Value {
        json!({"devices":[
            {"id":"private","type":"Computer","is_active":true,"is_restricted":true},
            {"id":"phone","type":"Smartphone","name":"Handheld","is_active":!active},
            {"id":id,"type":"Computer","name":"Spotifast","is_active":active}
        ]})
    }
    fn current(id: &str) -> Value {
        json!({"device":{"id":id,"name":"Spotifast","volume_percent":0,"is_active":true},
        "is_playing":true,"item":{"id":"abcdefghijklmnopqrstuv","name":"In the End"}})
    }
    #[test]
    fn transfer_before_play_then_confirm_same_device_and_song() {
        let mut mock = Mock::default();
        let mut old = current("pc");
        old["item"]["id"] = json!("abcdefghijklmnopqrstuw");
        mock.replies.extend(
            [
                devices("pc", false),
                Value::Null,
                devices("pc", false),
                devices("pc", true),
                Value::Null,
                current("phone"),
                old,
                current("pc"),
            ]
            .map(Ok),
        );
        let result = play(&mut mock, &song(), "stale", "Spotifast").unwrap();
        assert!(
            matches!(result,Output::State(Some(n)) if n.running && n.volume==Some(0)&&n.id=="pc")
        );
        assert!(mock.replies.is_empty());
        assert_eq!(
            mock.log[1].2,
            Some(json!({"device_ids":["pc"],"play":false}))
        );
        assert_eq!(mock.log[1].1.path(), "/v1/me/player");
        assert_eq!(mock.log[4].1.query(), Some("device_id=pc"));
        assert_eq!(mock.log[4].2, Some(json!({"uris":[song().uri]})));
    }
    #[test]
    fn auto_selects_active_computer_and_recovers_once_from_no_device() {
        let mut mock = Mock::default();
        mock.replies.extend([
            Ok(devices("pc", true)),
            Err(spotify::NO_DEVICE.into()),
            Ok(devices("new", false)),
            Ok(Value::Null),
            Ok(devices("new", true)),
            Ok(Value::Null),
            Ok(current("new")),
        ]);
        assert!(
            matches!(play(&mut mock,&song(),"","").unwrap(),Output::State(Some(n)) if n.id=="new")
        );
        assert_eq!(mock.log[1].1.query(), Some("device_id=pc"));
        assert_eq!(mock.log[5].1.query(), Some("device_id=new"));
    }
    #[test]
    fn no_auto_phone_no_ambiguous_id_no_false_success() {
        let mut mock = Mock::default();
        mock.replies.push_back(Ok(devices("pc", false)));
        let mut list = mock.devices().unwrap();
        assert!(!list.iter().any(|d| d.id == "private"));
        assert!(choose(&list[..1], "", "").is_err());
        list.push(list[1].clone());
        assert!(choose(&list, "missing", "Spotifast").is_err());
        mock.replies
            .extend([Ok(devices("pc", true)), Ok(Value::Null)]);
        mock.replies.extend((0..5).map(|_| Ok(Value::Null)));
        assert!(play(&mut mock, &song(), "", "").is_err());
        assert!(mock.replies.is_empty());
    }
    #[test]
    fn device_must_become_active_before_play() {
        let mut mock = Mock::default();
        mock.replies
            .extend([Ok(devices("pc", false)), Ok(Value::Null)]);
        mock.replies
            .extend((0..4).map(|_| Ok(devices("pc", false))));
        assert!(play(&mut mock, &song(), "pc", "Spotifast").is_err());
        assert!(!mock.log.iter().any(|x| x.1.path().ends_with("/play")));
    }
    #[test]
    fn pending_song_runs_only_after_link_and_before_queue() {
        let mut s = Sound::new();
        s.local = true;
        s.preview = Some(song());
        let p = PathBuf::from("soloist.exe");
        s.add(Cmd::Queue(song()));
        s.accept(Some(Cmd::Play(song())), Ok(Output::Pairing(p.clone())));
        assert!(!s.dialog && s.now.is_none() && s.pairing.is_some());
        s.accept(Some(Cmd::Probe), Ok(Output::Linked(p.clone())));
        assert!(matches!(s.pending.pop_front(), Some(Cmd::Play(_))));
        assert!(matches!(s.pending.front(), Some(Cmd::Queue(_))));
        s.accept(Some(Cmd::Play(song())), Err("offline".into()));
        assert!(!s.dialog && s.now.is_none() && s.preview.is_some() && s.pending.is_empty());
        s.mode(false);
        s.mode(true);
        assert_eq!(s.path, p);
    }
    #[test]
    fn late_probe_cannot_restart_cancelled_wait() {
        let mut s = Sound::new();
        s.preview = Some(song());
        let p = PathBuf::from("soloist.exe");
        s.accept(None, Ok(Output::Pairing(p.clone())));
        s.cancel_wait();
        s.accept(Some(Cmd::Probe), Ok(Output::Pairing(p)));
        assert!(s.pairing.is_none() && s.poll_at.is_none() && s.pending.is_empty());
    }

    fn selection() -> crate::sequence::Sequence {
        let mut a = song();
        a.by = "Linkin Park".into();
        a.name = "Somewhere I Belong".into();
        a.art = "album".into();
        a.ms = 217000;
        let mut b = a.clone();
        b.uri = "spotify:track:2222222222222222222222".into();
        b.name = "What I've Done".into();
        crate::sequence::Sequence::new(
            Hit {
                name: "Linkin Park".into(),
                ..Default::default()
            },
            vec![a, b],
            0,
        )
        .unwrap()
    }
    fn started() -> Sound {
        let mut s = Sound::default();
        let h = s.stage(selection());
        let now = Now {
            hit: h.clone(),
            running: true,
            position: h.ms - 100,
            ..Default::default()
        };
        s.accept(Some(Cmd::Play(h)), Ok(Output::State(Some(Box::new(now)))));
        s
    }
    #[test]
    fn natural_end_advances_once_and_away_never_reclaims_playback() {
        let mut s = started();
        s.accept(Some(Cmd::State), Ok(Output::State(None)));
        assert!(matches!(s.pending.pop_front(),Some(Cmd::Play(h))if h.name=="What I've Done"));
        assert!(s.pending.is_empty());
        let mut s = started();
        s.accept(Some(Cmd::State), Ok(Output::Away));
        assert!(s.now.is_none() && s.pending.is_empty() && s.list.is_none());
    }
    #[test]
    fn rejected_seek_recovers_and_missing_metadata_survives_only_same_recording() {
        let mut s = started();
        let mut snapshot = s.now.clone().unwrap();
        snapshot.position = 15000;
        snapshot.hit.by.clear();
        snapshot.hit.art.clear();
        s.accept(Some(Cmd::Seek(15000)), Err("rejected".into()));
        assert!(s.poll_at.is_some());
        s.accept(
            Some(Cmd::State),
            Ok(Output::State(Some(Box::new(snapshot.clone())))),
        );
        let n = s.now.as_ref().unwrap();
        assert_eq!(n.hit.by, "Linkin Park");
        assert_eq!(n.hit.art, "album");
        assert!(s.status.is_empty());
        snapshot.hit.uri = "spotify:track:3333333333333333333333".into();
        snapshot.hit.name = "Other".into();
        s.accept(
            Some(Cmd::State),
            Ok(Output::State(Some(Box::new(snapshot)))),
        );
        let n = s.now.as_ref().unwrap();
        assert!(n.hit.art.is_empty() && n.hit.by.is_empty() && s.list.is_none());
    }
    #[test]
    fn coalesces_bursts_and_never_confirms_mute_on_error() {
        let mut s = started();
        s.now.as_mut().unwrap().volume = Some(70);
        for i in 0..70 {
            s.add(Cmd::Seek(i as u64));
            s.add(Cmd::Volume(i))
        }
        s.add(Cmd::Volume(0));
        assert_eq!(s.pending.len(), 2);
        let c = s.pending.pop_front();
        assert!(matches!(c, Some(Cmd::Volume(0))));
        s.accept(c, Err("no confirmation".into()));
        assert!(s.requested.is_none());
        assert_eq!(s.now.as_ref().unwrap().volume, Some(70));
    }
    #[test]
    fn selected_playlist_uses_original_offset() {
        let mut l = selection();
        l.source.kind = Kind::Playlist;
        l.source.uri = "spotify:playlist:abcdefghijklmnopqrstuv".into();
        l.tracks[0].slot = Some(52);
        assert_eq!(
            context_body(&l).unwrap(),
            json!({"context_uri":l.source.uri,"offset":{"position":52}})
        );
        l.set_shuffle(true);
        assert!(context_body(&l).is_none());
    }
}
