//! Spotify catalog, isolated from the local playback queue.
//! Authorization code with PKCE for a public desktop client. We need no user scopes.
use crate::library::{Source, Track};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use serde::Deserialize;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use url::Url;

pub const REDIRECT: &str = "http://127.0.0.1:43821/callback";
const HOST: &str = "127.0.0.1:43821";
const TOKEN: &str = "https://accounts.spotify.com/api/token";
const SEARCH: &str = "https://api.spotify.com/v1/search";
const MAX: usize = 10;

pub fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}
/// An optional public application ID travels alongside the portable player.
/// Do not put OAuth tokens, secrets or passwords in this file.
pub fn configured_id() -> String {
    if cfg!(test) {
        return String::new();
    }
    std::env::current_exe()
        .ok()
        .map(|p| p.with_file_name("spotify-client-id.txt"))
        .and_then(|p| std::fs::File::open(p).ok())
        .and_then(|f| {
            let mut s = String::new();
            f.take(128).read_to_string(&mut s).ok()?;
            Some(s.trim().to_owned())
        })
        .filter(|s| valid_id(s))
        .unwrap_or_default()
}
fn random() -> Result<String, String> {
    let mut buf = [0u8; 32];
    SystemRandom::new()
        .fill(&mut buf)
        .map_err(|_| "Не удалось начать авторизацию")?;
    Ok(B64.encode(buf))
}

fn authorization(id: &str, verifier: &str, state: &str) -> Result<Url, String> {
    if !valid_id(id) {
        return Err("Укажите Client ID из 32 символов в настройках Spotify.".into());
    }
    let challenge = B64.encode(digest::digest(&digest::SHA256, verifier.as_bytes()));
    let mut u = Url::parse("https://accounts.spotify.com/authorize").unwrap();
    u.query_pairs_mut().extend_pairs([
        ("client_id", id),
        ("response_type", "code"),
        ("redirect_uri", REDIRECT),
        ("code_challenge_method", "S256"),
        ("code_challenge", &challenge),
        ("state", state),
    ]);
    Ok(u)
}

fn callback(target: &str, state: &str) -> Option<Result<String, String>> {
    if !target.starts_with("/callback?") {
        return None;
    }
    let url = Url::parse(&format!("http://{HOST}{target}")).ok()?;
    let get = |k: &str| {
        url.query_pairs()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.into_owned())
    };
    if get("state").as_deref() != Some(state) {
        return None;
    }
    Some(
        get("code")
            .filter(|s| !s.is_empty() && s.len() < 4096)
            .ok_or_else(|| "Вход в Spotify отменён.".to_owned()),
    )
}
fn handle(mut socket: TcpStream, state: &str) -> Option<Result<String, String>> {
    socket.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    socket
        .set_write_timeout(Some(Duration::from_secs(2)))
        .ok()?;
    let mut request = BufReader::new((&socket).take(8192)).lines();
    let first = request.next()?.ok()?;
    let mut parts = first.split_whitespace();
    if parts.next()? != "GET" {
        return None;
    }
    let endpoint = parts.next()?;
    let mut host = false;
    for line in request {
        let line = line.ok()?;
        if line.is_empty() {
            break;
        }
        if let Some((key, val)) = line.split_once(':') {
            if key.eq_ignore_ascii_case("host") {
                host = val.trim() == HOST;
            }
        }
    }
    if !host {
        return None;
    }
    let result = callback(endpoint, state);
    let (status, body) = match &result {
        Some(Ok(_)) => (
            "200 OK",
            "Ответ получен. Вернитесь в Resonara для завершения входа.",
        ),
        Some(Err(_)) => ("400 Bad Request", "Вход отменён. Можно закрыть вкладку."),
        None => ("400 Bad Request", "Неверный запрос."),
    };
    let _=write!(socket,"HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len());
    result
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .https_only(true)
        .redirects(0)
        .timeout(Duration::from_secs(19))
        .user_agent(concat!("Resonara/", env!("CARGO_PKG_VERSION")))
        .build()
}
fn parse<T: serde::de::DeserializeOwned>(
    reply: Result<ureq::Response, ureq::Error>,
) -> Result<T, String> {
    let r = reply.map_err(|e| match e {
        ureq::Error::Status(429, _) => "Spotify ограничил частоту запросов. Попробуйте позже.",
        ureq::Error::Status(400 | 401, _) => {
            "Сессия Spotify недоступна. Проверьте Client ID и войдите снова."
        }
        ureq::Error::Status(403, _) => {
            "Spotify отклонил запрос. Проверьте доступ аккаунта в Dashboard."
        }
        _ => "Нет ответа от Spotify. Проверьте подключение.",
    })?;
    if r.status() != 200 {
        return Err("Неожиданный статус Spotify.".into());
    }
    serde_json::from_reader(r.into_reader().take(2_000_000))
        .map_err(|_| "Неожиданный ответ Spotify.".into())
}

#[derive(Deserialize)]
struct Grant {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: u64,
}
#[derive(Clone)]
pub struct Session {
    pub id: String,
    access: String,
    refresh: String,
    until: Instant,
}
impl Session {
    fn new(id: String, refresh: String) -> Self {
        Self {
            id,
            access: String::new(),
            refresh,
            until: Instant::now(),
        }
    }
    pub fn restore() -> Option<Self> {
        let (id, refresh) = vault::read()?;
        (valid_id(&id) && !refresh.is_empty()).then(|| Self::new(id, refresh))
    }
    fn accept(&mut self, g: Grant) -> Result<(), String> {
        if g.access_token.is_empty() {
            return Err("Не получен доступ к Spotify.".into());
        }
        if let Some(r) = g.refresh_token {
            self.refresh = r
        }
        self.access = g.access_token;
        self.until =
            Instant::now() + Duration::from_secs(g.expires_in.min(3600).saturating_sub(60));
        Ok(())
    }
    pub fn remember(&self) -> bool {
        !self.refresh.is_empty() && vault::save(&self.id, &self.refresh)
    }
    pub fn disconnect() -> bool {
        vault::remove()
    }
    fn refresh(&mut self) -> Result<(), String> {
        let g = parse(agent().post(TOKEN).send_form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", &self.refresh),
            ("client_id", &self.id),
        ]))?;
        self.accept(g)
    }
    pub fn search(&mut self, q: &str, offset: usize) -> Result<Page, String> {
        if Instant::now() >= self.until {
            self.refresh()?
        }
        let http = agent();
        let url = search_url(q, offset);
        let fetch = |token: &str| {
            http.get(url.as_str())
                .set("Authorization", &format!("Bearer {token}"))
                .call()
        };
        let mut r = fetch(&self.access);
        if matches!(r, Err(ureq::Error::Status(401, _))) {
            self.refresh()?;
            r = fetch(&self.access)
        }
        let root: serde_json::Value = parse(r)?;
        read_page(&root, offset)
    }
}
pub fn login(id: String, cancel: Arc<AtomicBool>) -> Result<Session, String> {
    let verifier = random()?;
    let state = random()?;
    let url = authorization(&id, &verifier, &state)?;
    let listener = TcpListener::bind(HOST)
        .map_err(|_| "Порт 43821 занят. Закройте второе окно Resonara и повторите.")?;
    listener
        .set_nonblocking(true)
        .map_err(|_| "Не удалось подготовить локальный вход.")?;
    webbrowser::open(url.as_str()).map_err(|_| "Не удалось открыть браузер для входа.")?;
    let deadline = Instant::now() + Duration::from_secs(180);
    let code = loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("Вход отменён.".into());
        }
        if Instant::now() >= deadline {
            return Err("Время входа истекло. Попробуйте ещё раз.".into());
        }
        match listener.accept() {
            Ok((s, a)) if a.ip().is_loopback() => {
                if let Some(reply) = handle(s, &state) {
                    break reply?;
                }
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(80))
            }
            Err(_) => return Err("Ошибка локального входа.".into()),
        }
    };
    drop(listener);
    let g = parse(agent().post(TOKEN).send_form(&[
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("redirect_uri", REDIRECT),
        ("client_id", &id),
        ("code_verifier", &verifier),
    ]))?;
    let mut session = Session::new(id, String::new());
    session.accept(g)?;
    Ok(session)
}

fn search_url(q: &str, offset: usize) -> Url {
    let mut url = Url::parse(SEARCH).unwrap();
    url.query_pairs_mut()
        .append_pair("q", q)
        .append_pair("type", "track")
        .append_pair("limit", &MAX.to_string())
        .append_pair("offset", &offset.to_string());
    url
}
pub struct Page {
    pub items: Vec<Track>,
    pub more: bool,
}
fn read_page(v: &serde_json::Value, offset: usize) -> Result<Page, String> {
    let data = &v["tracks"];
    let items = data["items"]
        .as_array()
        .ok_or("Нет данных каталога Spotify.")?
        .iter()
        .filter_map(|row| {
            let id = row["id"].as_str()?;
            if id.len() != 22
                || !id.bytes().all(|b| b.is_ascii_alphanumeric())
                || row["is_local"] == true
            {
                return None;
            }
            let title = row["name"]
                .as_str()?
                .trim()
                .chars()
                .take(260)
                .collect::<String>();
            if title.is_empty() {
                return None;
            }
            let artist = row["artists"]
                .as_array()?
                .iter()
                .filter_map(|a| a["name"].as_str())
                .take(10)
                .collect::<Vec<_>>()
                .join(", ");
            Some(Track {
                title,
                artist,
                src: Source::Page(format!("https://open.spotify.com/track/{id}")),
            })
        })
        .collect();
    Ok(Page {
        items,
        more: data["next"].is_string() && offset + MAX <= 1000,
    })
}
#[cfg(windows)]
mod vault {
    use windows::{
        core::{w, PWSTR},
        Win32::Security::Credentials::*,
    };
    const TARGET: windows::core::PCWSTR = w!("Resonara/Spotify/catalog/v1");
    pub fn save(id: &str, refresh: &str) -> bool {
        let mut blob = format!("{id}\n{refresh}").into_bytes();
        if blob.len() > 2560 {
            return false;
        }
        let mut name: Vec<u16> = "Resonara/Spotify/catalog/v1\0".encode_utf16().collect();
        let cred = CREDENTIALW {
            TargetName: PWSTR(name.as_mut_ptr()),
            Type: CRED_TYPE_GENERIC,
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            ..Default::default()
        };
        // Windows copies the buffers before returning. Only the refresh token needs persistence.
        let result = unsafe { CredWriteW(&cred, 0) }.is_ok();
        blob.fill(0);
        result
    }
    pub fn read() -> Option<(String, String)> {
        let mut ptr = std::ptr::null_mut();
        // CredReadW returns a single allocation valid until CredFree.
        unsafe {
            CredReadW(TARGET, CRED_TYPE_GENERIC, 0, &mut ptr).ok()?;
            let c = ptr.as_ref()?;
            let value = if c.CredentialBlob.is_null() || c.CredentialBlobSize > 2560 {
                None
            } else {
                let b = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
                std::str::from_utf8(b)
                    .ok()
                    .and_then(|s| s.split_once('\n'))
                    .map(|(id, r)| (id.to_owned(), r.to_owned()))
            };
            CredFree(ptr.cast());
            value
        }
    }
    pub fn remove() -> bool {
        // The target is a fixed name belonging to this app only.
        unsafe { CredDeleteW(TARGET, CRED_TYPE_GENERIC, 0) }.is_ok() || read().is_none()
    }
}
#[cfg(not(windows))]
mod vault {
    pub fn save(_: &str, _: &str) -> bool {
        false
    }
    pub fn read() -> Option<(String, String)> {
        None
    }
    pub fn remove() -> bool {
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_client_only() {
        let u = authorization(
            &"a".repeat(32),
            "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
            "state",
        )
        .unwrap();
        assert!(u
            .as_str()
            .contains("code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"));
        assert!(!u.as_str().contains("client_secret"));
        assert!(!u.as_str().contains("scope="));
        assert!(!u.as_str().contains("dBjft"));
        assert!(authorization("not a client id", "a", "b").is_err());
    }
    #[test]
    fn strict_return_path_and_state() {
        for bad in [
            "/callback?state=wrong&code=abc",
            "/other?state=s&code=a",
            "/callback?code=abc",
        ] {
            assert!(callback(bad, "s").is_none())
        }
        assert_eq!(
            callback("/callback?state=s&code=abc", "s")
                .unwrap()
                .unwrap(),
            "abc"
        );
        assert!(callback("/callback?error=access_denied&state=s", "s")
            .unwrap()
            .is_err())
    }
    #[test]
    fn catalog_order_and_versions() {
        let row = serde_json::json!({"id":"abcdefghijklmnopqrstuv","artists":[{"name":"A"},{"name":"B"}],"name":"Same title"});
        let mut other = row.clone();
        other["id"] = "bbbbbbbbbbbbbbbbbbbbbb".into();
        let mut bad = row.clone();
        bad["id"] = "../x".into();
        let v = serde_json::json!({"tracks":{"items":[row,null,other,bad],"next":"next"}});
        let p = read_page(&v, 0).unwrap();
        assert_eq!(p.items.len(), 2);
        assert!(p.more);
        assert_eq!(p.items[0].artist, "A, B");
        assert_eq!(p.items[0].label(), "Spotify");
        assert!(!p.items[0].playable());
        assert_eq!(
            p.items[0].src,
            Source::Page("https://open.spotify.com/track/abcdefghijklmnopqrstuv".into())
        );
        assert_ne!(p.items[0].src, p.items[1].src);
    }
    #[test]
    fn query_is_data_only() {
        let u = search_url("Музика &type=album", 10);
        assert_eq!(u.host_str(), Some("api.spotify.com"));
        assert_eq!(u.query_pairs().count(), 4);
        assert!(u.as_str().contains("offset=10"));
    }
}
