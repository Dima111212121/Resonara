//! The public wire type deliberately has no PathBuf, account or credentials.
use super::Song;
use serde::{Deserialize, Serialize};
use std::{io::Read, time::Duration};
const ROOT: &str = "Dima111212121/Resonara";
const MARK: &str = "[Resonara track] ";
const MAX_BYTES: u64 = 64 * 1024 * 1024;
#[derive(Clone, Default, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Post {
    pub artist: String,
    pub title: String,
    pub url: String,
    pub permission: bool,
}

pub fn supported(url: &str) -> bool {
    let Some(path) = url.strip_prefix("https://raw.githubusercontent.com/") else {
        return false;
    };
    let parts: Vec<_> = path.split('/').collect();
    parts.len() >= 4
        && url.len() <= 480
        && parts.iter().all(|p| {
            !p.is_empty()
                && !matches!(*p, "." | "..")
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
        && path.rsplit_once('.').is_some_and(|(_, ext)| {
            matches!(
                ext.to_lowercase().as_str(),
                "mp3" | "flac" | "wav" | "ogg" | "m4a"
            )
        })
}
fn clean(text: &str) -> bool {
    !text.trim().is_empty()
        && text.len() <= 160
        && !text.contains(['@', '/', '\\', '<', '>', '`'])
        && !text.chars().any(char::is_control)
}
impl Post {
    fn valid(&self) -> bool {
        self.permission && clean(&self.title) && clean(&self.artist) && supported(&self.url)
    }
    pub fn draft(&self) -> Option<String> {
        if !self.valid() {
            return None;
        }
        let json = serde_json::to_string(self).ok()?;
        let title = format!("{MARK}{} — {}", self.artist, self.title);
        Some(format!(
            "https://github.com/{ROOT}/issues/new?title={}&body={}",
            urlencoding::encode(&title),
            urlencoding::encode(&json)
        ))
    }
}
#[derive(Deserialize)]
struct Issue {
    title: String,
    body: Option<String>,
    pull_request: Option<serde_json::Value>,
    number: u64,
}
fn parse(issue: Issue) -> Option<Song> {
    if !issue.title.starts_with(MARK) || issue.pull_request.is_some() {
        return None;
    }
    let post: Post = serde_json::from_str(&issue.body?).ok()?;
    post.valid().then(|| Song {
        title: post.title,
        artist: post.artist,
        remote: Some(post.url),
        issue: Some(issue.number),
        ..Default::default()
    })
}
fn get(url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let response = ureq::AgentBuilder::new()
        .https_only(true)
        .redirects(0)
        .timeout(Duration::from_secs(45))
        .user_agent("Resonara-Library/1")
        .build()
        .get(url)
        .call()
        .map_err(|_| "GitHub недоступен. Повторите позже.")?;
    if response.status() != 200 {
        return Err("Нужна прямая ссылка без перенаправления.".into());
    }
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Загрузка прервалась.")?;
    if bytes.len() as u64 > limit {
        return Err("Слишком большой файл.".into());
    }
    Ok(bytes)
}
pub fn audio(url: &str) -> Result<Vec<u8>, String> {
    if !supported(url) {
        return Err("Адрес записи не поддерживается.".into());
    }
    get(url, MAX_BYTES)
}
pub fn index() -> Result<Vec<Song>, String> {
    let mut entries = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for i in 1..=10 {
        let bytes = get(
            &format!("https://api.github.com/repos/{ROOT}/issues?state=open&per_page=100&page={i}"),
            8 * 1024 * 1024,
        )?;
        let issues: Vec<Issue> =
            serde_json::from_slice(&bytes).map_err(|_| "Не удалось прочитать каталог.")?;
        let more = issues.len() == 100;
        entries.extend(
            issues
                .into_iter()
                .filter_map(parse)
                .filter(|s| seen.insert(s.remote.clone())),
        );
        if !more {
            break;
        }
    }
    Ok(entries)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn publishes_only_confirmed_links() {
        let mut p = Post {
            artist: "Автор".into(),
            title: "Запись".into(),
            url: "https://raw.githubusercontent.com/user/repo/main/track.mp3".into(),
            permission: false,
        };
        assert!(p.draft().is_none());
        p.permission = true;
        let link = p.draft().unwrap();
        let body = urlencoding::decode(link.split_once("&body=").unwrap().1)
            .unwrap()
            .into_owned();
        assert!(!body.contains("file"));
        assert!(!body.contains("token"));
        let song = parse(Issue {
            title: format!("{MARK}abc"),
            body: Some(body),
            number: 5,
            pull_request: None,
        })
        .unwrap();
        assert!(song.matches("запись автор"));
        assert_eq!(song.file, None);
        for bad in [
            "file:///a.mp3",
            "https://127.0.0.1/a.mp3",
            "https://raw.githubusercontent.com.evil/a/b/c/d.mp3",
            "https://raw.githubusercontent.com/a/b/c/../pass.mp3",
            "https://raw.githubusercontent.com/a/b/c/song.mp3?token=1",
            "https://raw.githubusercontent.com/a/b/c/file.exe",
        ] {
            assert!(!supported(bad));
        }
    }
}
