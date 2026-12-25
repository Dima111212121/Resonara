//! GitHub Releases is the trust boundary. Only fetch from a fixed project,
//! and check GitHub's asset digest and file length before allowing installation.
use eframe::egui;
use ring::digest::{Context, SHA256};
use semver::Version;
use serde::Deserialize;
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
pub const PROJECT: &str = "Dima111212121/Resonara";
pub const RELEASES: &str = "https://github.com/Dima111212121/Resonara/releases";
const OWNER: u64 = 61024932;
const BINARY: &str = "resonara.exe";
const ASSET: &str = "resonara-windows-x64.exe";
const PREVIOUS: &str = "resonara-previous.exe";
const STAGE: &str = ".resonara-next.exe";
const MAX: u64 = 128 * 1024 * 1024;
const REFRESH: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Deserialize)]
struct Release {
    draft: bool,
    tag_name: String,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    id: u64,
    name: String,
    size: u64,
    digest: Option<String>,
    state: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub version: Version,
    pub size: u64,
    id: u64,
    hash: String,
}
fn find(releases: Vec<Release>, current: &Version) -> Result<Option<Update>, String> {
    let Some((version, r)) = releases
        .into_iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let ver = Version::parse(r.tag_name.strip_prefix('v')?).ok()?;
            if !ver.build.is_empty()
                || ver <= *current
                || (!ver.pre.is_empty() && current.pre.is_empty())
            {
                return None;
            }
            Some((ver, r))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
    else {
        return Ok(None);
    };
    let asset = r
        .assets
        .into_iter()
        .find(|a| {
            a.name == ASSET && a.state == "uploaded" && a.id != 0 && a.size > 0 && a.size <= MAX
        })
        .ok_or("Новая версия есть, но файл x64 ещё не готов. Повторите позже.")?;
    let hash = asset
        .digest
        .as_deref()
        .and_then(|s| s.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("У файла нет контрольной суммы GitHub. Установка отменена.")?;
    Ok(Some(Update {
        version,
        size: asset.size,
        id: asset.id,
        hash: hash.to_ascii_lowercase(),
    }))
}
fn http() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .https_only(true)
        .redirects(0)
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(30))
        .user_agent(concat!("Resonara-Updates/", env!("CARGO_PKG_VERSION")))
        .build()
}
fn error(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(404, _) => "Репозиторий или файл пока недоступен на GitHub.".into(),
        ureq::Error::Status(403 | 429, _) => {
            "GitHub временно ограничил запросы. Повторите позже.".into()
        }
        ureq::Error::Status(n, _) => format!("GitHub вернул HTTP {n}."),
        _ => "Нет связи с GitHub. Повторите проверку позже.".into(),
    }
}
fn api<T: serde::de::DeserializeOwned>(http: &ureq::Agent, suffix: &str) -> Result<T, String> {
    let r = http
        .get(&format!("https://api.github.com/repos/{PROJECT}{suffix}"))
        .set("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(20))
        .call()
        .map_err(error)?;
    if r.status() != 200 {
        return Err("Неожиданный адрес репозитория. Установка отменена.".into());
    }
    serde_json::from_reader(r.into_reader().take(4 * 1024 * 1024))
        .map_err(|_| "Не удалось прочитать версию на GitHub.".into())
}
pub fn check() -> Result<Option<Update>, String> {
    let client = http();
    let meta: serde_json::Value = api(&client, "")?;
    if meta["id"].as_u64() != Some(1505190621)
        || meta["owner"]["id"].as_u64() != Some(OWNER)
        || !meta["full_name"]
            .as_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(PROJECT))
    {
        return Err("Владелец проекта изменился. Установка отменена.".into());
    }
    find(
        api(&client, "/releases?per_page=30")?,
        &Version::parse(CURRENT).unwrap(),
    )
}
fn trusted_redirect(raw: &str) -> bool {
    reqwest::Url::parse(raw).is_ok_and(|u| {
        u.scheme() == "https"
            && u.username().is_empty()
            && u.password().is_none()
            && u.port().is_none()
            && matches!(
                u.host_str(),
                Some(
                    "release-assets.githubusercontent.com"
                        | "objects.githubusercontent.com"
                        | "github.com"
                        | "github-releases.githubusercontent.com"
                )
            )
    })
}
fn fetch(u: &Update) -> Result<ureq::Response, String> {
    let client = http();
    let mut url = format!(
        "https://api.github.com/repos/{PROJECT}/releases/assets/{}",
        u.id
    );
    for _ in 0..4 {
        let r = client
            .get(&url)
            .set("Accept", "application/octet-stream")
            .timeout(Duration::from_secs(180))
            .call()
            .map_err(error)?;
        match r.status() {
            200 => return Ok(r),
            301 | 302 | 303 | 307 | 308 => {
                let target = r
                    .header("location")
                    .filter(|s| trusted_redirect(s))
                    .ok_or("Неизвестный адрес загрузки.")?;
                url = target.to_owned();
            }
            _ => return Err("Сервер не вернул обновление.".into()),
        }
    }
    Err("Слишком много перенаправлений.".into())
}

fn copy_verified(
    mut input: impl Read,
    mut output: impl Write,
    size: u64,
    hash: &str,
) -> Result<(), String> {
    if !(128..=MAX).contains(&size) {
        return Err("Неверный размер файла.".into());
    }
    let mut digest = Context::new(&SHA256);
    let mut buf = [0u8; 65536];
    let mut n = 0;
    let mut head = vec![];
    loop {
        let read = input
            .read(&mut buf)
            .map_err(|_| "Не удалось прочитать обновление.")?;
        if read == 0 {
            break;
        }
        n += read as u64;
        if n > size {
            return Err("Обновление больше заявленного размера.".into());
        }
        let take = read.min(4096 - head.len());
        head.extend_from_slice(&buf[..take]);
        digest.update(&buf[..read]);
        output
            .write_all(&buf[..read])
            .map_err(|_| "Не удалось сохранить файл обновления.")?;
    }
    let actual: String = digest
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if n != size || actual != hash {
        return Err("Размер или SHA-256 не совпал. Файл отклонён.".into());
    }
    let pe = u32::from_le_bytes(head[60..64].try_into().unwrap()) as usize;
    if !head.starts_with(b"MZ") || pe > 4088 || head.get(pe..pe + 6) != Some(b"PE\0\0\x64\x86") {
        return Err("Требуется приложение Windows x64.".into());
    }
    Ok(())
}
fn directory(expected: &str) -> Result<PathBuf, String> {
    let path = std::env::current_exe().map_err(|e| e.to_string())?;
    if !path
        .file_name()
        .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(expected))
    {
        return Err(format!("Для обновления файл должен называться {expected}."));
    }
    path.parent()
        .map(Path::to_path_buf)
        .ok_or("Нет каталога программы.".into())
}
fn stage(dir: &Path, u: &Update, reader: impl Read) -> Result<PathBuf, String> {
    let temp = dir.join(STAGE);
    if temp.exists() {
        fs::remove_file(&temp).map_err(|_| "Предыдущая установка ещё не завершена.")?
    }
    let mut out = File::create_new(&temp)
        .map_err(|_| "Нет доступа к папке. Перенесите плеер в свою папку и повторите.")?;
    let r = copy_verified(reader, &mut out, u.size, &u.hash)
        .and_then(|_| out.sync_all().map_err(|e| e.to_string()));
    drop(out);
    if let Err(e) = r {
        let _ = fs::remove_file(&temp);
        return Err(e);
    }
    Ok(temp)
}
fn download(u: &Update) -> Result<PathBuf, String> {
    let dir = directory(BINARY)?;
    if check()?.as_ref() != Some(u) {
        return Err("Релиз изменился. Проверьте обновления заново.".into());
    }
    stage(&dir, u, fetch(u)?.into_reader())
}
fn verify_on_disk(path: &Path, u: &Update) -> Result<(), String> {
    copy_verified(
        File::open(path).map_err(|e| e.to_string())?,
        std::io::sink(),
        u.size,
        &u.hash,
    )
}

fn install(
    dir: &Path,
    staged: &Path,
    u: &Update,
    start: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    verify_on_disk(staged, u)?;
    let live = dir.join(BINARY);
    let old = dir.join(PREVIOUS);
    let swap = dir.join(".resonara-swap.tmp");
    if swap.exists() {
        fs::remove_file(&swap).map_err(|e| e.to_string())?
    }
    let mut copy = File::create_new(&swap).map_err(|e| e.to_string())?;
    copy_verified(
        File::open(staged).map_err(|e| e.to_string())?,
        &mut copy,
        u.size,
        &u.hash,
    )?;
    copy.sync_all().map_err(|e| e.to_string())?;
    drop(copy);
    // Windows may release the executable a moment after releasing the instance lock.
    let deadline = Instant::now() + Duration::from_secs(5);
    while fs::rename(&live, &old).is_err() {
        if Instant::now() >= deadline || !live.exists() {
            return Err("Не удалось сохранить предыдущую версию.".into());
        }
        thread::sleep(Duration::from_millis(150));
    }
    let go = fs::rename(&swap, &live)
        .map_err(|e| e.to_string())
        .and_then(|_| verify_on_disk(&live, u))
        .and_then(|_| start(&live));
    if let Err(e) = go {
        fs::rename(&old, &live)
            .map_err(|_| "Не удалось вернуть прежнее имя. Запустите resonara-previous.exe.")?;
        return Err(format!(
            "Обновление отменено, старая версия восстановлена. {e}"
        ));
    }
    Ok(())
}

fn boot(path: &Path, version: &str) -> Result<(), String> {
    let ready = path.with_file_name(".resonara-ready");
    if ready.exists() {
        fs::remove_file(&ready).map_err(|e| e.to_string())?
    }
    let mut child = Command::new(path)
        .arg("--after-update")
        .spawn()
        .map_err(|e| e.to_string())?;
    let until = Instant::now() + Duration::from_secs(45);
    while Instant::now() < until {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            return Err("Новая версия завершилась при запуске.".into());
        }
        if fs::read_to_string(&ready).is_ok_and(|s| s == version) {
            let _ = fs::remove_file(ready);
            return Ok(());
        }
        thread::sleep(Duration::from_millis(150))
    }
    let _ = child.kill();
    let _ = child.wait();
    Err("Не дождались открытия нового окна.".into())
}
pub fn startup_ack() {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|s| s == "--after-update")
    {
        #[cfg(windows)]
        crate::resonara::shortcut::notify_exe();
        if let Ok(dir) = directory(BINARY) {
            if let Ok(mut f) = File::create_new(dir.join(".resonara-ready")) {
                let _ = f.write_all(CURRENT.as_bytes());
            }
        }
    }
}
pub fn applying() -> bool {
    std::env::args_os()
        .nth(1)
        .is_some_and(|s| s == "--apply-resonara")
}
pub fn apply() -> Result<(), String> {
    let dir = directory(STAGE)?;
    let mut args = std::env::args().skip(2);
    let update = Update {
        version: Version::parse(CURRENT).unwrap(),
        id: 0,
        size: args
            .next()
            .and_then(|a| a.parse().ok())
            .ok_or("Нет размера.")?,
        hash: args.next().ok_or("Нет SHA-256.")?,
    };
    if args.next().as_deref() != Some(CURRENT) {
        return Err("Версия файла отличается от релиза.".into());
    }
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        match instance() {
            Ok(lock) => {
                drop(lock);
                break;
            }
            Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(150)),
            Err(e) => return Err(e),
        }
    }
    let r = install(&dir, &dir.join(STAGE), &update, |path| boot(path, CURRENT));
    if r.is_err() && dir.join(BINARY).is_file() {
        let _ = Command::new(dir.join(BINARY)).spawn();
    }
    r
}
pub fn instance() -> Result<File, String> {
    let p = crate::resonara::legacy_path()
        .ok_or("Нет профиля Windows.")?
        .with_file_name("instance.lock");
    fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
    let f = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(p)
        .map_err(|e| e.to_string())?;
    f.try_lock()
        .map_err(|_| "Resonara уже открыта. Переключитесь на окно плеера.")?;
    Ok(f)
}

enum Event {
    Checked(Result<Option<Update>, String>),
    Downloaded(Update, Result<PathBuf, String>),
}

#[derive(Default)]
pub struct Manager {
    pub open: bool,
    pub offer: Option<Update>,
    message: String,
    job: Option<mpsc::Receiver<Event>>,
    last: Option<Instant>,
    acknowledged: bool,
    pub restarting: bool,
}

fn handoff(u: &Update, path: &Path) -> Result<(), String> {
    verify_on_disk(path, u)?;
    Command::new(path)
        .arg("--apply-resonara")
        .arg(u.size.to_string())
        .arg(&u.hash)
        .arg(u.version.to_string())
        .spawn()
        .map_err(|e| format!("Не удалось запустить установку. {e}"))?;
    Ok(())
}
impl Manager {
    fn run(
        &mut self,
        ctx: &egui::Context,
        title: &str,
        job: impl FnOnce() -> Event + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        self.job = Some(rx);
        self.message = title.into();
        let c = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(job());
            c.request_repaint();
        });
    }
    fn check_now(&mut self, ctx: &egui::Context) {
        self.last = Some(Instant::now());
        self.run(ctx, "Проверяю GitHub Releases…", || {
            Event::Checked(check())
        })
    }
    pub fn label(&self) -> String {
        if let Some(u) = &self.offer {
            format!("Обновить до {}", u.version)
        } else {
            "Обновления".into()
        }
    }
    pub fn display(&mut self, ctx: &egui::Context, can_restart: bool, automatic: bool) {
        if !self.acknowledged && !cfg!(test) {
            startup_ack();
            self.acknowledged = true;
        }
        if automatic && !cfg!(test) && cfg!(windows) && self.job.is_none() {
            let wait = self
                .last
                .map(|t| REFRESH.saturating_sub(t.elapsed()))
                .unwrap_or_default();
            if wait.is_zero() {
                self.check_now(ctx)
            } else {
                ctx.request_repaint_after(wait)
            }
        }
        if let Some(rx) = &self.job {
            match rx.try_recv() {
                Ok(event) => {
                    self.job = None;
                    match event {
                        Event::Checked(Ok(update)) => {
                            if update.is_some() && update != self.offer {
                                self.open = true
                            }
                            self.offer = update;
                            self.message = if self.offer.is_some() {
                                "Доступна новая версия."
                            } else {
                                "Установлена последняя доступная версия."
                            }
                            .into();
                        }
                        Event::Checked(Err(e)) => {
                            self.offer = None;
                            self.message = e;
                        }
                        Event::Downloaded(u, result) => {
                            self.open = true;
                            let r = result.and_then(|path| {
                                if can_restart {
                                    handoff(&u, &path)
                                } else {
                                    Err("Закончите текущую операцию и повторите обновление.".into())
                                }
                            });
                            match r {
                                Ok(()) => {
                                    self.restarting = true;
                                    self.message = "Перезапуск…".into()
                                }
                                Err(e) => self.message = e,
                            }
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_secs(1));
                }
                Err(_) => {
                    self.job = None;
                    self.message = "Сбой проверки. Повторите попытку.".into()
                }
            }
        }
        if !self.open {
            return;
        }
        egui::Window::new("Обновления Resonara").collapsible(false).resizable(false).show(ctx,|ui|{
       ui.set_width(430.);
       ui.label(format!("Установлена версия {CURRENT}"));
       if self.job.is_some(){ui.spinner();}
       ui.label(&self.message);
       if let Some(u)=self.offer.clone(){
          ui.heading(format!("{}   ·   {:.1} МБ",u.version,u.size as f64/1048576.));
          ui.hyperlink_to("Что изменилось ↗",format!("{RELEASES}/tag/v{}",u.version));
          ui.label("Плеер остановит музыку и перезапустится.");
          if !can_restart{ui.label("Для установки завершите текущую операцию и проверьте сохранение медиатеки.");}
          if ui.add_enabled(can_restart&&self.job.is_none(),egui::Button::new("Обновить и перезапустить")).clicked(){
              self.run(ctx,"Загружаю и проверяю файл…",move||{let r=download(&u);Event::Downloaded(u,r)});
          }
       }else{ui.hyperlink_to("Релизы на GitHub ↗",RELEASES);}
       ui.horizontal(|ui|{
          if ui.add_enabled(self.job.is_none(),egui::Button::new("Проверить сейчас")).clicked(){self.check_now(ctx)}
          if ui.button(if self.job.is_some(){"Свернуть"}else{"Позже"}).clicked(){self.open=false;}
       });
    });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn release(tag: &str) -> Release {
        Release {
            draft: false,
            tag_name: tag.into(),
            assets: vec![Asset {
                id: 1,
                name: ASSET.into(),
                size: 512,
                state: "uploaded".into(),
                digest: Some(format!("sha256:{}", "d".repeat(64))),
            }],
        }
    }
    #[test]
    fn picks_latest_and_respects_channel() {
        let mut draft = release("v8.0.0");
        draft.draft = true;
        let c = Version::parse("0.1.0-alpha.2").unwrap();
        let u = find(
            vec![
                release("v0.1.0-alpha.10"),
                release("v0.1.0-alpha.3"),
                draft,
                release("v0.1.0-alpha.1"),
                release("other"),
            ],
            &c,
        )
        .unwrap()
        .unwrap();
        assert_eq!(u.version.to_string(), "0.1.0-alpha.10");
        assert!(find(vec![release("v0.1.0-alpha.2")], &c).unwrap().is_none());
        assert!(
            find(vec![release("v1.0.0-alpha.3")], &Version::new(0, 1, 0))
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn rejects_unsafe_metadata_and_redirects() {
        let mut r = release("v1.2.3");
        r.assets[0].digest = None;
        assert!(find(vec![r], &Version::new(0, 1, 0)).is_err());
        assert!(trusted_redirect(
            "https://release-assets.githubusercontent.com/file"
        ));
        for s in [
            "http://github.com/",
            "https://github.com.example.org/",
            "https://user@github.com/",
            "https://github.com:456/file",
            "file:///file",
        ] {
            assert!(!trusted_redirect(s));
        }
    }
    fn fixture() -> (Update, Vec<u8>) {
        let mut bytes = vec![0; 512];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60] = 128;
        bytes[128..134].copy_from_slice(b"PE\0\0\x64\x86");
        let hash = ring::digest::digest(&SHA256, &bytes)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        (
            Update {
                version: Version::new(1, 2, 3),
                id: 1,
                size: bytes.len() as u64,
                hash,
            },
            bytes,
        )
    }
    #[test]
    fn rejects_corruption_and_wrong_platform() {
        let (u, mut data) = fixture();
        for n in [1, 510, 513] {
            assert!(copy_verified(&data[..], std::io::sink(), n, &u.hash).is_err())
        }
        data[0] = 0;
        assert!(copy_verified(&data[..], std::io::sink(), u.size, &u.hash).is_err());
        let digest: String = ring::digest::digest(&SHA256, &data)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert!(copy_verified(&data[..], std::io::sink(), u.size, &digest).is_err());
    }
    #[test]
    fn rolls_back_on_failure_and_preserves_library() {
        let dir = std::env::temp_dir().join(format!(
            "resonara-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let (u, b) = fixture();
        let live = dir.join(BINARY);
        fs::write(&live, b"previous").unwrap();
        fs::write(dir.join("library.json"), b"library").unwrap();
        assert!(stage(&dir, &u, &b[..145]).is_err());
        assert!(!dir.join(STAGE).exists());
        let candidate = stage(&dir, &u, &b[..]).unwrap();
        let err = install(&dir, &candidate, &u, |_| Err("startup failed".into())).unwrap_err();
        assert!(err.contains("startup failed"));
        assert_eq!(fs::read(&live).unwrap(), b"previous");
        install(&dir, &candidate, &u, |_| Ok(())).unwrap();
        assert_eq!(fs::read(&live).unwrap(), b);
        assert_eq!(fs::read(dir.join(PREVIOUS)).unwrap(), b"previous");
        assert_eq!(fs::read(dir.join("library.json")).unwrap(), b"library");
        fs::remove_dir_all(dir).unwrap();
    }
}
