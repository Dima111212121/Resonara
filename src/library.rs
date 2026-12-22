use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};
use url::Url;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    File(PathBuf),
    Audius(String),
    Direct(String),
    Page(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub src: Source,
    #[serde(default)]
    pub ms: u64,
    #[serde(default)]
    pub art: String,
    #[serde(default)]
    pub blocked: bool,
}

pub const SERVICES: &[(&str, &str)] = &[
    ("Spotify", "spotify.com"),
    ("SoundCloud", "soundcloud.com"),
    ("Deezer", "deezer.com"),
    ("YouTube Music", "music.youtube.com"),
    ("YouTube", "youtube.com"),
    ("YouTube", "youtu.be"),
    ("Apple Music", "music.apple.com"),
    ("Amazon Music", "music.amazon.com"),
    ("QQ Music", "y.qq.com"),
    ("KuGou", "kugou.com"),
    ("Kuwo", "kuwo.cn"),
    ("NetEase", "music.163.com"),
    ("Яндекс Музыка", "music.yandex.ru"),
    ("TIDAL", "tidal.com"),
    ("Qobuz", "qobuz.com"),
    ("Bandcamp", "bandcamp.com"),
    ("Mixcloud", "mixcloud.com"),
    ("Audius", "audius.co"),
    ("Spotify", "spotify.link"),
    ("Deezer", "deezer.page.link"),
    ("Apple Music", "itunes.apple.com"),
];

pub fn https(raw: &str) -> Result<Url, String> {
    let u = Url::parse(raw.trim()).map_err(|_| "Проверьте ссылку".to_string())?;
    if u.scheme() != "https"
        || u.host_str().is_none()
        || !u.username().is_empty()
        || u.password().is_some()
    {
        return Err("Нужна HTTPS-ссылка без логина и пароля".into());
    }
    Ok(u)
}
pub fn service(u: &Url) -> Option<&'static str> {
    let host = u.host_str()?;
    SERVICES
        .iter()
        .find(|(_, domain)| host == *domain || host.ends_with(&format!(".{domain}")))
        .map(|s| s.0)
}
impl Track {
    pub fn file(p: PathBuf) -> Self {
        let title = p
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        Self {
            title,
            artist: "".into(),
            src: Source::File(p),
            ms: 0,
            art: String::new(),
            blocked: false,
        }
    }
    pub fn link(raw: &str, name: &str) -> Result<Self, String> {
        let u = https(raw)?;
        let file_name = u
            .path_segments()
            .and_then(|mut s| s.next_back())
            .filter(|s| !s.is_empty())
            .unwrap_or("Запись");
        let title = if name.trim().is_empty() {
            file_name.replace(['-', '_'], " ")
        } else {
            name.trim().to_string()
        };
        let is_audio = [".mp3", ".ogg", ".flac", ".wav", ".aac"]
            .iter()
            .any(|ext| u.path().to_lowercase().ends_with(ext));
        let src = if service(&u).is_none() && is_audio {
            Source::Direct(u.to_string())
        } else {
            Source::Page(u.to_string())
        };
        Ok(Self {
            title,
            artist: u.host_str().unwrap_or_default().to_string(),
            src,
            ms: 0,
            art: String::new(),
            blocked: false,
        })
    }
    pub fn label(&self) -> &'static str {
        match &self.src {
            Source::File(_) => "На ПК",
            Source::Direct(_) => "HTTPS",
            Source::Audius(_) => "Audius",
            Source::Page(url) => https(url)
                .ok()
                .as_ref()
                .and_then(service)
                .unwrap_or("Ссылка"),
        }
    }
    pub fn playable(&self) -> bool {
        !matches!(self.src, Source::Page(_))
    }
    pub fn matches(&self, q: &str) -> bool {
        let parts = format!("{} {} {}", self.title, self.artist, self.label()).to_lowercase();
        q.split_whitespace()
            .all(|w| parts.contains(&w.to_lowercase()))
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Playlist {
    pub name: String,
    pub items: Vec<Track>,
}
impl Playlist {
    pub fn add(&mut self, t: Track) {
        if !self.items.iter().any(|i| i.src == t.src) {
            self.items.push(t)
        }
    }
}
#[derive(Default, Serialize, Deserialize)]
pub struct Library {
    pub collection: Playlist,
    pub lists: Vec<Playlist>,
    pub queue: Vec<Track>,
    #[serde(default)]
    pub paused_at: Option<Track>,
    #[serde(default)]
    pub recent: Vec<Track>,
    #[serde(default)]
    pub recent_outputs: Vec<String>,
    #[serde(default)]
    pub linear: bool,
    #[serde(default)]
    pub prefer_connect: bool,
    #[serde(default)]
    pub level: Option<u8>,
}
impl Library {
    pub fn remember(&mut self, t: Track) {
        self.recent.retain(|prev| prev.src != t.src);
        self.recent.insert(0, t);
        self.recent.truncate(40);
    }
    pub fn start_idle(&mut self) {
        if let Some(t) = self.paused_at.take() {
            if self.recent.is_empty() && t.playable() {
                self.remember(t)
            }
        }
    }
    pub fn create(&mut self, s: &str) -> Result<usize, String> {
        let name = s.trim();
        if name.is_empty()
            || self
                .lists
                .iter()
                .any(|p| p.name.to_lowercase() == name.to_lowercase())
        {
            return Err("Нужно уникальное название плейлиста".into());
        }
        self.lists.push(Playlist {
            name: name.into(),
            items: vec![],
        });
        Ok(self.lists.len() - 1)
    }
    pub fn take_next(&mut self) -> Option<Track> {
        if self.queue.is_empty() {
            return None;
        }
        Some(self.queue.remove(0))
    }
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let save = || -> std::io::Result<()> {
            let tmp = path.with_extension("tmp");
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir)?;
            }
            let mut f = fs::File::create(&tmp)?;
            serde_json::to_writer(&mut f, self)?;
            f.sync_all()?;
            drop(f);
            fs::rename(tmp, path)
        };
        save().map_err(|e| format!("Не удалось сохранить коллекцию. {e}"))
    }
    pub fn load(path: &Path) -> Result<Self, String> {
        match fs::read(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.to_string()),
            Ok(data) => serde_json::from_slice(&data).map_err(|e| e.to_string()),
        }
    }
}
pub fn move_item(v: &mut [Track], i: usize, offset: isize) {
    let Some(to) = i.checked_add_signed(offset) else {
        return;
    };
    if i < v.len() && to < v.len() {
        v.swap(i, to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn t(s: &str) -> Track {
        Track::file(s.into())
    }
    #[test]
    fn manual_order_and_repeats() {
        let mut l = Library {
            queue: vec![t("a"), t("b"), t("a")],
            ..Default::default()
        };
        move_item(&mut l.queue, 0, -1);
        move_item(&mut l.queue, 1, 1);
        assert_eq!(l.take_next(), Some(t("a")));
        assert_eq!(l.take_next(), Some(t("a")));
        assert_eq!(l.take_next(), Some(t("b")));
        assert!(l.take_next().is_none())
    }
    #[test]
    fn links_and_audio_are_different() {
        for site in [
            "open.spotify.com",
            "soundcloud.com",
            "deezer.com",
            "music.youtube.com",
            "music.163.com",
        ] {
            assert!(!Track::link(&format!("https://{site}/song.mp3"), "test")
                .unwrap()
                .playable())
        }
        assert!(Track::link("https://example.org/path/test.mp3", "")
            .unwrap()
            .playable());
        assert!(Track::link("file:///test.mp3", "").is_err());
        assert!(Track::link("https://user:password@evil.example/test.mp3", "").is_err());
        assert_eq!(
            Track::link("https://evilspotify.com/x", "")
                .unwrap()
                .label(),
            "Ссылка"
        )
    }
    #[test]
    fn playlist_and_queue_survive_restart() {
        let mut l = Library::default();
        let i = l.create(" Вечер ").unwrap();
        assert!(l.create("вечер").is_err());
        assert!(l.create(" ").is_err());
        l.lists[i].add(t("Ремикс.wav"));
        l.lists[i].add(t("Ремикс.wav"));
        assert!(l.lists[i].items[0].matches("микс"));
        assert_eq!(l.lists[i].items.len(), 1);
        l.queue = l.lists[i].items.clone();
        let path = std::env::temp_dir().join(format!("resonara-{}.json", std::process::id()));
        l.save(&path).unwrap();
        l.save(&path).unwrap();
        let b = Library::load(&path).unwrap();
        assert_eq!(b.queue, l.lists[0].items);
        assert_eq!(b.lists[0].name, "Вечер");
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn old_paused_item_is_history_not_now_playing() {
        let mut l = Library {
            paused_at: Some(Track::file("recording.mp3".into())),
            ..Default::default()
        };
        l.start_idle();
        assert!(l.paused_at.is_none());
        assert_eq!(l.recent.len(), 1);
        let mut l: Library = serde_json::from_slice(&serde_json::to_vec(&l).unwrap()).unwrap();
        l.start_idle();
        assert!(l.paused_at.is_none() && l.recent.len() == 1 && !l.prefer_connect);
    }
}
