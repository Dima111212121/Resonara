use crate::library::{https, service, Source, Track};
use serde_json::Value;
use std::{io::Read, time::Duration};

pub fn client() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .https_only(true)
        .timeout_connect(Duration::from_secs(8))
        .timeout_read(Duration::from_secs(18))
        .redirects(7)
        .user_agent("Resonara/0.1 (Windows desktop player)")
        .build()
}

pub fn request(req: ureq::Request) -> Result<ureq::Response, String> {
    req.call().map_err(|e| match e {
        ureq::Error::Status(429, _) => "Слишком много запросов. Повторите позже.".into(),
        ureq::Error::Status(code, _) => format!("Источник недоступен (HTTP {code})"),
        ureq::Error::Transport(err) => format!("Ошибка подключения ({:?})", err.kind()),
    })
}
fn json(req: ureq::Request) -> Result<Value, String> {
    let r = request(req.timeout(Duration::from_secs(23)))?;
    serde_json::from_reader(r.into_reader().take(3 * 1024 * 1024))
        .map_err(|_| "Неверный ответ каталога".into())
}
fn clean(v: &Value) -> Option<String> {
    let text = v.as_str()?.trim();
    if text.is_empty() {
        return None;
    }
    Some(text.chars().filter(|c| !c.is_control()).take(240).collect())
}
fn audius_track(r: &Value) -> Option<Track> {
    if r["is_streamable"] != true
        || r["is_stream_gated"] == true
        || r["access"]["stream"] == false
        || r["is_unlisted"] == true
    {
        return None;
    }
    let id = clean(&r["id"])?;
    if !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    Some(Track {
        title: clean(&r["title"])?,
        artist: clean(&r["user"]["name"]).unwrap_or_default(),
        src: Source::Audius(id),
        ms: r["duration"].as_u64().unwrap_or(0).saturating_mul(1000),
        art: String::new(),
        blocked: false,
    })
}
fn apple_track(r: &Value) -> Option<Track> {
    let url = https(r["trackViewUrl"].as_str()?).ok()?;
    if service(&url) != Some("Apple Music") {
        return None;
    }
    Some(Track {
        title: clean(&r["trackName"])?,
        artist: clean(&r["artistName"])?,
        src: Source::Page(url.to_string()),
        ms: r["trackTimeMillis"].as_u64().unwrap_or(0),
        art: String::new(),
        blocked: false,
    })
}
pub fn search(q: &str, apple: bool) -> Result<Vec<Track>, String> {
    let http = client();
    let tracks: Vec<_> = if apple {
        let v = json(
            http.get("https://itunes.apple.com/search")
                .query("term", q)
                .query("entity", "song")
                .query("limit", "25")
                .query("country", "ua"),
        )?;
        v["results"]
            .as_array()
            .ok_or("Нет данных iTunes")?
            .iter()
            .filter_map(apple_track)
            .collect()
    } else {
        let v = json(
            http.get("https://api.audius.co/v1/tracks/search")
                .query("query", q)
                .query("limit", "25"),
        )?;
        v["data"]
            .as_array()
            .ok_or("Нет данных Audius")?
            .iter()
            .filter_map(audius_track)
            .collect()
    };
    Ok(tracks)
}
pub fn resolve(link: &str) -> Result<Track, String> {
    let url = https(link)?;
    if service(&url) != Some("Audius") {
        return Err("Ожидалась ссылка Audius".into());
    }
    let v = json(
        client()
            .get("https://api.audius.co/v1/resolve")
            .query("url", url.as_str()),
    )?;
    audius_track(&v["data"]).ok_or("Нужна ссылка на открытый трек Audius".into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_gated_streams() {
        let mut v = serde_json::json!({"id":"Az7","title":"Live","is_streamable":true,"is_stream_gated":true});
        assert!(audius_track(&v).is_none());
        v["is_stream_gated"] = false.into();
        assert!(audius_track(&v).is_some());
        v["access"] = serde_json::json!({"stream":false});
        assert!(audius_track(&v).is_none());
    }
    #[test]
    fn catalog_entry_is_not_audio() {
        let v = serde_json::json!({"trackName":"One","artistName":"Group","trackViewUrl":"https://music.apple.com/ua/test","previewUrl":"https://test.example/preview.mp3"});
        assert!(!apple_track(&v).unwrap().playable())
    }
    #[test]
    #[ignore = "Calls the live iTunes Search API"]
    fn apple_live() {
        let t = search("Daft Punk", true).unwrap();
        assert!(!t.is_empty());
        println!("{} results: {}", t.len(), t[0].title)
    }
}
