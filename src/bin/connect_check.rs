//! Standalone Spotify Soloist diagnostic. It does not access the music library.
//! No account keys, credentials, history writes or third-party media.
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::Command;
use url::Url;

fn track_uri(link: &str) -> Option<String> {
    let s = link.trim();
    let id = if let Some(id) = s.strip_prefix("spotify:track:") {
        id.to_string()
    } else {
        let u = Url::parse(s).ok()?;
        if u.scheme() != "https" || u.host_str() != Some("open.spotify.com") {
            return None;
        }
        let mut parts = u.path_segments()?;
        let mut kind = parts.next()?;
        if kind.starts_with("intl-") {
            kind = parts.next()?;
        }
        if kind != "track" {
            return None;
        }
        let id = parts.next()?;
        if parts.any(|part| !part.is_empty()) {
            return None;
        }
        id.to_string()
    };
    (id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then(|| format!("spotify:track:{id}"))
}
fn line(prompt: &str) -> String {
    print!("{prompt} ");
    let _ = io::stdout().flush();
    let mut s = String::new();
    if io::stdin().read_line(&mut s).unwrap_or_default() == 0 {
        return "0".into();
    }
    s.trim().to_string()
}
#[cfg(windows)]
fn choose() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Выберите официальный soloist.exe")
        .add_filter("Spotify Soloist", &["exe"])
        .pick_file()
}
#[cfg(not(windows))]
fn choose() -> Option<PathBuf> {
    None
}
fn main() {
    println!("Проверка Spotify Connect\nСначала запустите официальный Soloist с --ws 127.0.0.1:0 и выберите его в Spotify.\nУтилита не запрашивает ключ. Укажите только файл официального плеера.");
    let Some(path) = choose() else { return };
    if !path.is_absolute()
        || !path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("soloist.exe"))
    {
        line("Выберите файл soloist.exe. Нажмите Enter для выхода.");
        return;
    }
    let mut choice = "1".to_string();
    loop {
        let verb = match choice.as_str() {
            "1" => "status",
            "2" => "play",
            "3" => "add-to-queue",
            "4" => "now",
            "5" => "pause",
            "6" => "play",
            "7" => "next",
            "0" => return,
            _ => "",
        };
        if !verb.is_empty() {
            let mut cmd = Command::new(&path);
            cmd.args(["ctl", verb]);
            let mut ready = true;
            if matches!(choice.as_str(), "2" | "3") {
                match track_uri(&line("Ссылка на трек Spotify или spotify:track:…"))
                {
                    Some(uri) => {
                        cmd.arg(uri);
                    }
                    None => {
                        println!("Нужна полная ссылка open.spotify.com/track/…");
                        ready = false
                    }
                }
            }
            if ready {
                match cmd.status() {
                    Ok(s) if s.success() => {
                        println!("Команда выполнена. Историю проверяйте в Spotify.")
                    }
                    Ok(_) => {
                        println!("Проверьте запуск Soloist, вход в аккаунт и выбранное устройство.")
                    }
                    Err(e) => println!("Не удалось запустить управление. {e}"),
                }
            }
        }
        choice=line("\n1 Статус   2 Играть трек   3 В очередь Spotify   4 Что играет\n5 Пауза    6 Продолжить    7 Далее               0 Выйти\n>");
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn valid_links() {
        let id = "0123456789ABCDefghijkl";
        let uri = format!("spotify:track:{id}");
        for link in [
            uri.clone(),
            format!("https://open.spotify.com/track/{id}?si=abc"),
            format!("https://open.spotify.com/intl-uk/track/{id}"),
        ] {
            assert_eq!(track_uri(&link).as_ref(), Some(&uri))
        }
    }
    #[test]
    fn rejects_invalid_input() {
        for link in [
            "https://open.spotify.com/album/0123456789ABCDefghijkl",
            "spotify:track:invalid",
            "--help",
            "https://open.spotify.com.attacker.test/track/0123456789ABCDefghijkl",
            "https://soundcloud.com/test",
        ] {
            assert!(track_uri(link).is_none())
        }
    }
}
