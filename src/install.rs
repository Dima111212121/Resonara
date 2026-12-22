//! Install directly from Spotify on explicit request. No audio binaries are redistributed.
use ring::digest::{digest, SHA256};
use std::{
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const URL: &str = "https://soloist-builds.spotifycdn.com/soloist_release_windows_x86_64.zip";
const OLD: &str = "0b4995d489d4c4af4995829e91505b0460fe34f2ac57010ad6ee01bd7dfc21c4";
const EXE: &str = "6ec7a571d3e08c9787cfae369a42cfea311d71692379cbe70b1aa4fc1acfac81";
const MAX: u64 = 48 * 1024 * 1024;
const CHANGED:&str="Spotify обновил файл. Скачайте архив с сайта Spotify, распакуйте и выберите soloist.exe вручную.";
pub(super) fn hash(data: &[u8]) -> String {
    digest(&SHA256, data)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn verified(data: &[u8]) -> bool {
    data.starts_with(b"MZ") && matches!(hash(data).as_str(), EXE | OLD)
}
fn trusted(path: &Path) -> bool {
    if !path.metadata().is_ok_and(|m| m.is_file() && m.len() <= MAX) {
        return false;
    }
    if fs::read(path).is_ok_and(|b| verified(&b)) {
        return true;
    }
    #[cfg(windows)]
    {
        crate::publisher::spotify(path)
    }
    #[cfg(not(windows))]
    {
        false
    }
}
fn unpack(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    let mut zip =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| "Не удалось открыть архив Spotify")?;
    let f = zip.by_name("soloist.exe").map_err(|_| CHANGED)?;
    if !f.is_file() || f.size() > MAX {
        return Err(CHANGED.into());
    }
    let mut out = Vec::new();
    f.take(MAX + 1)
        .read_to_end(&mut out)
        .map_err(|_| "Архив Spotify повреждён")?;
    if out.len() as u64 > MAX || out.len() < 1024 || !out.starts_with(b"MZ") {
        return Err(CHANGED.into());
    }
    Ok(out)
}
fn target() -> Result<PathBuf, String> {
    Ok(crate::db_path()
        .ok_or("Профиль Windows недоступен")?
        .with_file_name("engine")
        .join("soloist-x64")
        .join("soloist.exe"))
}
fn legacy() -> Result<PathBuf, String> {
    Ok(target()?
        .parent()
        .unwrap()
        .with_file_name(&OLD[..16])
        .join("soloist.exe"))
}
pub fn installed() -> Option<PathBuf> {
    [target().ok()?, legacy().ok()?]
        .into_iter()
        .find(|p| p.is_file())
}
pub fn check(p: &Path) -> Result<(), String> {
    if (p == target()? || p == legacy()?) && !trusted(p) {
        return Err(CHANGED.into());
    }
    Ok(())
}
pub fn download() -> Result<PathBuf, String> {
    let p = target()?;
    if check(&p).is_ok() {
        return Ok(p);
    }
    let response = ureq::AgentBuilder::new()
        .https_only(true)
        .redirects(0)
        .timeout(Duration::from_secs(90))
        .build()
        .get(URL)
        .call()
        .map_err(|_| {
            "Нет связи с сервером загрузок Spotify. Повторите или выберите файл вручную."
        })?;
    if response.status() != 200 {
        return Err(CHANGED.into());
    }
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Загрузка Soloist прервалась")?;
    if bytes.len() > MAX as usize {
        return Err(CHANGED.into());
    }
    let exe = unpack(bytes)?;
    let stage = p.with_file_name(format!("download-{}.exe", std::process::id()));
    let save = || -> std::io::Result<()> {
        fs::create_dir_all(p.parent().unwrap())?;
        let mut f = fs::File::create_new(&stage)?;
        f.write_all(&exe)?;
        f.sync_all()?;
        drop(f);
        Ok(())
    };
    if save().is_err() {
        let _ = fs::remove_file(stage);
        return Err("Не удалось установить Soloist в профиль Windows.".into());
    }
    if !trusted(&stage) {
        let _ = fs::remove_file(stage);
        return Err(CHANGED.into());
    }
    fs::rename(&stage, &p)
        .map_err(|_| "Не удалось заменить файл Soloist. Закройте его и повторите.")?;
    check(&p)?;
    Ok(p)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_untrusted_bytes_and_missing_executable() {
        for name in ["soloist.exe", "../soloist.exe", "another.exe"] {
            let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
            z.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(b"MZ-not-the-official-exe").unwrap();
            assert!(unpack(z.finish().unwrap().into_inner()).is_err());
        }
    }
    #[test]
    #[ignore = "Fetches the official Windows archive in memory only"]
    fn official_windows_download() {
        let mut data = Vec::new();
        ureq::get(URL)
            .call()
            .unwrap()
            .into_reader()
            .take(MAX + 1)
            .read_to_end(&mut data)
            .unwrap();
        assert!(verified(&unpack(data).unwrap()));
    }
}
