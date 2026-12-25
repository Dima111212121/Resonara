//! Native personal library, public submissions and playback.
use crate::{
    app::App,
    model::Action,
    resonara_update::Manager,
    settings::{Settings, ThemeChoice},
};
use std::{cell::RefCell, io::Read, path::PathBuf};

pub fn configure(settings: &mut Settings, first: bool) {
    settings.update_automatically = false; // Install only after confirmation.
    if first {
        settings.theme = ThemeChoice::Dark;
        settings.accent_from_art = false;
    }
    if settings.web_client_id.is_none() {
        settings.web_client_id = std::env::current_exe()
            .ok()
            .and_then(|p| std::fs::File::open(p.with_file_name("spotify-client-id.txt")).ok())
            .and_then(|file| {
                let mut id = String::new();
                file.take(129).read_to_string(&mut id).ok()?;
                (id.len() <= 128 && crate::auth::looks_like_client_id(&id))
                    .then(|| id.trim().to_owned())
            });
    }
}

pub(crate) fn legacy_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|p| p.join("Resonara").join("library.json"))
}

pub fn open_updates() {
    UPDATES.with_borrow_mut(|m| m.open = true);
}

fn read_legacy(data: &[u8]) -> Vec<(String, String)> {
    let Ok(root) = serde_json::from_slice::<serde_json::Value>(data) else {
        return vec![];
    };
    let mut links = vec![];
    for list in
        std::iter::once(&root["collection"]).chain(root["lists"].as_array().into_iter().flatten())
    {
        let group = list["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("Медиатека");
        for item in list["items"].as_array().into_iter().flatten() {
            let Some(raw) = item["src"]["Page"].as_str() else {
                continue;
            };
            let Some(path) = raw.strip_prefix("https://open.spotify.com/") else {
                continue;
            };
            let path = path.split(['?', '#']).next().unwrap_or_default();
            let Some((kind, id)) = path.split_once('/') else {
                continue;
            };
            if matches!(kind, "track" | "album" | "playlist" | "artist")
                && id.len() == 22
                && id.bytes().all(|c| c.is_ascii_alphanumeric())
            {
                let name = item["title"].as_str().unwrap_or(id);
                let artist = item["artist"].as_str().unwrap_or_default();
                links.push((
                    format!("{group}  /  {name}  {artist}"),
                    format!("spotify:{kind}:{id}"),
                ));
            }
        }
    }
    links
}

use crate::{
    model::{Page, SearchFilter},
    theme::{self, Icon},
    ui::widgets,
    util::format_duration_ms as time,
};
use egui::{Align, Color32, Frame, Layout, Rect, Sense, vec2};
use std::{
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};
#[path = "personal_audio.rs"]
mod audio;
#[path = "community.rs"]
mod community;
#[path = "smart.rs"]
mod smart;
use audio::{Command, Session};
pub use smart::{playlist_info, playlist_stats};
#[cfg(windows)]
#[path = "shortcut.rs"]
pub mod shortcut;

#[derive(Default, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Song {
    title: String,
    artist: String,
    #[serde(default)]
    file: Option<PathBuf>,
    #[serde(default)]
    featured: bool,
    #[serde(default)]
    duration: u32,
    #[serde(skip)]
    remote: Option<String>,
    #[serde(skip)]
    issue: Option<u64>,
}
impl Song {
    fn pinned() -> Self {
        Self {
            title: "Libera Me From Hell".into(),
            artist: "Taku Iwasaki".into(),
            featured: true,
            duration: 284000,
            ..Default::default()
        }
    }
    fn matches(&self, q: &str) -> bool {
        let more = if self.featured {
            "gurren lagann liberame from hell ивасаки гуррен лаганн"
        } else {
            ""
        };
        let s = format!("{} {} {}", self.title, self.artist, more).to_lowercase();
        q.to_lowercase().split_whitespace().all(|w| s.contains(w))
    }
    fn art(&self) -> Option<String> {
        self.file.as_deref().map(crate::local_tags::art_url)
    }
    fn from_file(path: PathBuf) -> Self {
        use symphonia::core::{io::MediaSourceStream, meta::StandardTagKey, probe::Hint};
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let (artist, title) = stem
            .split_once(" - ")
            .unwrap_or(("С этого компьютера", &stem));
        let mut song = Song {
            artist: artist.trim().into(),
            title: title.trim().into(),
            file: Some(path.clone()),
            ..Default::default()
        };
        if let Ok(file) = std::fs::File::open(&path) {
            let source = MediaSourceStream::new(Box::new(file), Default::default());
            if let Ok(mut probe) = symphonia::default::get_probe().format(
                &Hint::new(),
                source,
                &Default::default(),
                &Default::default(),
            ) {
                let mut read = |mut m: symphonia::core::meta::Metadata<'_>| {
                    if let Some(r) = m.skip_to_latest() {
                        for t in r.tags() {
                            let s = t.value.to_string();
                            if s.trim().is_empty() {
                                continue;
                            }
                            match t.std_key {
                                Some(StandardTagKey::Artist) => song.artist = s,
                                Some(StandardTagKey::TrackTitle) => song.title = s,
                                _ => {}
                            }
                        }
                    }
                };
                if let Some(tags) = probe.metadata.get() {
                    read(tags);
                }
                read(probe.format.metadata());
                if let Some(t) = probe.format.default_track() {
                    let c = &t.codec_params;
                    if let (Some(n), Some(rate)) = (c.n_frames, c.sample_rate) {
                        song.duration = (n.saturating_mul(1000) / u64::from(rate.max(1)))
                            .min(u32::MAX as u64) as u32;
                    }
                }
            }
        }
        song
    }
}
#[derive(Default)]
struct Shelf {
    visible: bool,
    loaded: Option<PathBuf>,
    files: Vec<Song>,
    shared: Vec<Song>,
    legacy: Vec<(String, String)>,
    filter: String,
    show_shared: bool,
    draft: Option<community::Post>,
    message: String,
    sync_msg: String,
    sync: Option<Receiver<Result<Vec<Song>, String>>>,
    last: Option<Instant>,
    importing: Option<Receiver<(Option<usize>, Vec<Song>)>>,
    session: Option<Session>,
    repeat: bool,
    volume: u8,
    unmute: u8,
}
thread_local! {
    static SHELF:RefCell<Shelf>=RefCell::new(Shelf{volume:70,..Default::default()});
    static UPDATES:RefCell<Manager>=RefCell::new(Manager::default());
}
pub fn window_title() -> Option<String> {
    SHELF.with_borrow(|s| {
        let session = s.session.as_ref()?;
        let state = session.state();
        if state.done || !state.ready || state.paused {
            return Some("Resonara".into());
        }
        Some(format!("{} - {}", session.song.artist, session.song.title))
    })
}
pub fn is_open() -> bool {
    SHELF.with_borrow(|s| s.visible)
}
pub fn open() {
    SHELF.with_borrow_mut(|s| s.visible = true);
}
pub fn close() {
    SHELF.with_borrow_mut(|s| {
        s.session = None;
        s.visible = false;
    });
}

impl Shelf {
    fn load(&mut self, app: &App) {
        let path = app.dirs.config.join("personal-library.json");
        if self.loaded.as_ref() == Some(&path) {
            return;
        }
        self.legacy = legacy_path()
            .and_then(|p| std::fs::read(p).ok())
            .map(|b| read_legacy(&b))
            .unwrap_or_default();
        match std::fs::read(&path) {
            Ok(data) => {
                if let Ok(files) = serde_json::from_slice::<Vec<Song>>(&data) {
                    self.files = files;
                } else {
                    self.message = "Файл подборки повреждён. Сохранение отключено.".into();
                    return;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.files = vec![Song::pinned()];
                if let Ok(data) = std::fs::read(app.dirs.config.join("resonara-videos.json"))
                    && let Ok(items) = serde_json::from_slice::<Vec<serde_json::Value>>(&data)
                {
                    for item in items {
                        if item["id"] == "Fj6Ru7q99us" {
                            continue;
                        }
                        if let Some(name) = item["name"].as_str() {
                            self.files.push(Song {
                                title: name.to_owned(),
                                artist: "Из старой подборки".into(),
                                ..Default::default()
                            });
                        }
                    }
                }
            }
            _ => {
                self.message = "Не удалось открыть подборку.".into();
                return;
            }
        }
        self.loaded = Some(path);
    }
    fn save(&mut self) {
        let Some(path) = &self.loaded else {
            return;
        };
        let temp = path.with_extension("tmp");
        let Ok(data) = serde_json::to_vec_pretty(&self.files) else {
            self.message = "Не удалось записать список.".into();
            return;
        };
        if std::fs::create_dir_all(path.parent().unwrap())
            .and_then(|_| std::fs::write(&temp, data))
            .and_then(|_| std::fs::rename(&temp, path))
            .is_err()
        {
            self.message = "Не удалось сохранить изменения на диск.".into();
        }
    }
    fn refresh(&mut self, app: &App, ctx: &egui::Context, force: bool) {
        if let Some(rx) = &self.sync
            && let Ok(items) = rx.try_recv()
        {
            self.sync = None;
            match items {
                Ok(v) => {
                    self.shared = v;
                    self.sync_msg =
                        format!("Записей в каталоге участников  ·  {}", self.shared.len());
                }
                Err(e) => self.sync_msg = e,
            }
        }
        if cfg!(test) || app.offline || self.sync.is_some() {
            return;
        }
        if !force
            && self
                .last
                .is_some_and(|t| t.elapsed() < Duration::from_secs(300))
        {
            return;
        }
        self.last = Some(Instant::now());
        let (tx, rx) = mpsc::channel();
        self.sync = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(community::index());
            ctx.request_repaint();
        });
    }
    fn pick(&mut self, bind: Option<usize>, ctx: &egui::Context) {
        if self.importing.is_some() {
            return;
        }
        let dialog =
            rfd::FileDialog::new().add_filter("Музыка", &["mp3", "flac", "wav", "ogg", "m4a"]);
        let paths = if bind.is_some() {
            dialog.pick_file().map(|f| vec![f])
        } else {
            dialog.pick_files()
        };
        if let Some(paths) = paths {
            let (tx, rx) = mpsc::channel();
            self.importing = Some(rx);
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send((bind, paths.into_iter().map(Song::from_file).collect()));
                ctx.request_repaint();
            });
        }
    }
    fn import(&mut self, bind: Option<usize>, songs: Vec<Song>) {
        self.message.clear();
        for song in songs {
            let matched = bind.or_else(|| {
                self.files.iter().position(|s| {
                    s.file.is_none()
                        && s.title.to_lowercase() == song.title.to_lowercase()
                        && (!s.featured
                            || song.artist.to_lowercase().contains("iwasaki")
                            || song.artist == "С этого компьютера")
                })
            });
            if let Some(i) = matched
                && let Some(s) = self.files.get_mut(i)
            {
                // A repaired path replaces the audio source as well as the row.
                if self.session.as_ref().is_some_and(|now| now.song == *s) {
                    self.session = None;
                }
                s.file = song.file;
                s.duration = song.duration;
            } else if !self.files.iter().any(|s| s.file == song.file) {
                self.files.push(song);
            }
        }
        self.save();
    }
    fn start(&mut self, app: &mut App, ctx: &egui::Context, song: Song) {
        if song.file.is_none() && song.remote.is_none() {
            return;
        }
        if song.remote.is_some() && app.offline {
            self.message = "Для общего трека нужен интернет.".into();
            return;
        }
        self.message.clear();
        if self.session.is_none() {
            app.pause_for_personal();
        }
        self.session = None;
        self.session = Some(Session::start(song, self.volume, self.repeat, ctx));
    }
    fn step(&mut self, ctx: &egui::Context, next: bool) {
        let Some(current) = self.session.take() else {
            return;
        };
        // Taking the session also releases a completed community track or an
        // unlinked file. Those tracks have no automatic successor.
        let successor = self.neighbour(&current.song, next).cloned();
        drop(current);
        self.session = successor.map(|song| Session::start(song, self.volume, self.repeat, ctx));
    }
    fn neighbour(&self, current: &Song, next: bool) -> Option<&Song> {
        current.file.as_ref()?;
        let index = self.files.iter().position(|s| s == current)?;
        if next {
            self.files[index + 1..].iter().find(|s| s.file.is_some())
        } else {
            self.files[..index]
                .iter()
                .rev()
                .find(|s| s.file.is_some())
                .or_else(|| self.files.get(index))
        }
    }
    fn act(&mut self, action: &Action, ctx: &egui::Context) -> bool {
        let Some(session) = &self.session else {
            return false;
        };
        match action {
            Action::TogglePlay => session.send(Command::Toggle),
            Action::Next | Action::Previous if session.song.file.is_some() => {
                self.step(ctx, matches!(action, Action::Next))
            }
            Action::Next | Action::Previous => return true,
            Action::Seek(ms) => session.send(Command::Seek(*ms)),
            Action::SeekBy(d) => {
                let s = session.state();
                session.send(Command::Seek(
                    (i64::from(s.position) + d).clamp(0, i64::from(s.length)) as u32,
                ));
            }
            Action::SetVolume(_)
            | Action::PreviewVolume(_)
            | Action::VolumeBy(_)
            | Action::ToggleMute => {
                if self.volume > 0 {
                    self.unmute = self.volume;
                }
                self.volume = match action {
                    Action::SetVolume(v) | Action::PreviewVolume(v) => (*v).min(100),
                    Action::VolumeBy(d) => self.volume.saturating_add_signed(*d).min(100),
                    _ if self.volume == 0 => self.unmute.max(1),
                    _ => 0,
                };
                session.send(Command::Volume(self.volume));
            }
            Action::CycleRepeat => {
                self.repeat = !self.repeat;
                session.send(Command::Repeat(self.repeat));
            }
            Action::PlayContext { .. }
            | Action::PlayUris { .. }
            | Action::PlayFromRow { .. }
            | Action::PlayEpisode { .. }
            | Action::ShufflePlay(_)
            | Action::PlaySearch { .. }
            | Action::PlaySearchMatch { .. } => {
                self.session = None;
                return false;
            }
            _ => return false,
        }
        ctx.request_repaint();
        true
    }
}
pub fn control(action: &Action, ctx: &egui::Context) -> bool {
    SHELF.with_borrow_mut(|s| s.act(action, ctx))
}
pub fn overlay(app: &mut App, ctx: &egui::Context) {
    SHELF.with_borrow_mut(|s| {
        if let Some(rx) = &s.importing
            && let Ok((bind, songs)) = rx.try_recv()
        {
            s.importing = None;
            s.import(bind, songs);
            s.show_shared = false;
            s.filter.clear();
            ctx.request_repaint();
        }
        if let Some(session) = s.session.as_ref() {
            let state = session.state();
            if state.done && state.error.is_none() {
                s.step(ctx, true);
                ctx.request_repaint();
            }
        }
    });
    UPDATES.with_borrow_mut(|m| {
        m.display(ctx, true, app.settings.check_for_updates && !app.offline);
        if std::mem::take(&mut m.restarting) {
            app.actions.push(Action::Quit);
            ctx.request_repaint();
        }
    });
}

fn cell(ui: &mut egui::Ui, r: Rect, text: &str, size: f32, color: Color32, strong: bool) {
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(r)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            ui.set_clip_rect(r.intersect(ui.clip_rect()));
            theme::text(
                ui,
                text,
                if strong {
                    theme::bold(size)
                } else {
                    theme::regular(size)
                },
                color,
            );
        },
    );
}
pub fn shortcuts(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette;
    let choices = [
        (
            Page::LikedSongs,
            Icon::HeartFilled,
            "Любимые",
            Color32::from_rgb(143, 116, 233),
        ),
        (Page::Personal, Icon::AudioLines, "Моя подборка", p.accent),
        (
            Page::NewReleases,
            Icon::Disc,
            "Новинки",
            Color32::from_rgb(67, 160, 143),
        ),
        (
            Page::Queue,
            Icon::ListMusic,
            "Очередь",
            Color32::from_rgb(79, 134, 211),
        ),
    ];
    let cols = if ui.available_width() < 710. { 2 } else { 4 };
    let w = (ui.available_width() - (cols as f32 - 1.) * 10.) / cols as f32;
    for line in choices.chunks(cols) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.;
            for (page, icon, label, tint) in line {
                let (r, resp) = ui.allocate_exact_size(vec2(w, 54.), Sense::click());
                ui.painter().rect_filled(
                    r,
                    8.,
                    crate::ui::blend(p.surface, *tint, if resp.hovered() { 0.29 } else { 0.115 }),
                );
                let badge = Rect::from_min_size(r.min + vec2(7., 7.), vec2(40., 40.));
                ui.painter()
                    .rect_filled(badge, 6., crate::ui::blend(p.surface, *tint, 0.55));
                theme::paint_icon(ui, *icon, badge, 21., Color32::WHITE);
                ui.painter().text(
                    r.left_center() + vec2(56., 0.),
                    egui::Align2::LEFT_CENTER,
                    label,
                    theme::bold(14.),
                    p.text,
                );
                if resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    app.actions.push(Action::Open(page.clone()));
                }
            }
        });
    }
    ui.add_space(14.);
}
pub fn guest(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette;
    player_bar(app, ui);
    egui::CentralPanel::default()
        .frame(Frame::new().fill(p.window).inner_margin(22))
        .show(ui, |ui| {
            if theme::soft_button(ui, &p, Some(Icon::ArrowLeft), "Ко входу", false).clicked()
            {
                close();
            }
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| page(app, ui));
        });
}
pub fn suggest(app: &mut App, ui: &mut egui::Ui) {
    let q = app.search.query.trim().to_owned();
    if q.is_empty() || !matches!(app.search.filter, SearchFilter::All | SearchFilter::Songs) {
        return;
    }
    SHELF.with_borrow_mut(|s| {
        s.load(app);
        s.refresh(app, ui.ctx(), false);
        let list: Vec<_> = s
            .files
            .iter()
            .chain(&s.shared)
            .enumerate()
            .filter(|(_, song)| song.matches(&q))
            .collect();
        if list.is_empty() {
            return;
        }
        let count = list.len();
        let id = egui::Id::unique("community-expanded").with(&q);
        let full = ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false));
        let rows: Vec<_> = list
            .into_iter()
            .take(if full { count } else { 4 })
            .map(|(i, t)| (i, t.clone()))
            .collect();
        ui.add_space(6.);
        ui.horizontal(|ui| {
            theme::section_title(ui, &app.palette, "Из подборок");
            if count > 4
                && theme::soft_button(
                    ui,
                    &app.palette,
                    None,
                    &if full {
                        "Свернуть".into()
                    } else {
                        format!("Все {count}")
                    },
                    false,
                )
                .clicked()
            {
                ui.data_mut(|d| d.insert_temp(id, !full));
            }
        });
        for (index, song) in rows {
            s.row(app, ui, index, &song, true);
        }
        if !s.message.is_empty() {
            theme::subtle(ui, &app.palette, &s.message);
        }
        ui.add_space(10.);
    });
}

pub fn page(app: &mut App, ui: &mut egui::Ui) {
    SHELF.with_borrow_mut(|s| {
        s.load(app);
        s.refresh(app, ui.ctx(), false);
        let p = app.palette;
        ui.add_space(12.);
        let compact = ui.available_width() < 640.;
        let h = if compact { 134. } else { 172. };
        let (header, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
        let bg = crate::ui::blend(p.panel, p.accent, if p.dark { 0.095 } else { 0.16 });
        ui.painter().rect_filled(header, 12., bg);
        let edge = h - 36.;
        let art = Rect::from_min_size(header.min + vec2(18., 18.), vec2(edge, edge));
        ui.painter()
            .rect_filled(art, 9., Color32::from_rgb(20, 18, 23));
        theme::logo(ui, art.center(), edge * 0.70);
        let x = art.right() + if compact { 15. } else { 24. };
        let text = |y, height| {
            Rect::from_min_size(
                egui::pos2(x, header.top() + y),
                vec2((header.right() - x - 12.).max(5.), height),
            )
        };
        let selected = if s.show_shared { &s.shared } else { &s.files };
        let first = selected
            .iter()
            .find(|f| (f.file.is_some() || f.remote.is_some()) && f.matches(&s.filter))
            .cloned();
        let total = s.files.iter().filter(|t| t.file.is_some()).count();
        let duration = s
            .files
            .iter()
            .filter(|t| t.file.is_some())
            .map(|t| u64::from(t.duration))
            .sum::<u64>();
        cell(
            ui,
            text(h * 0.16, 20.),
            "МЕДИАТЕКА",
            11.5,
            p.secondary,
            true,
        );
        cell(
            ui,
            text(h * 0.30, h * 0.36),
            "Моя подборка",
            if compact { 28. } else { 42. },
            p.text,
            true,
        );
        cell(
            ui,
            text(h * 0.69, 22.),
            &if s.show_shared {
                format!("От участников  ·  {}", s.shared.len())
            } else {
                format!(
                    "На компьютере  ·  {total}  ·  {}",
                    crate::util::format_total_ms(app.locale, duration)
                )
            },
            13.,
            p.secondary,
            false,
        );
        ui.add_space(32.);
        ui.horizontal_wrapped(|ui| {
            if let Some(first) = first
                && theme::circle_button(
                    ui,
                    Icon::PlayFilled,
                    44.,
                    p.accent,
                    p.accent_hover,
                    p.on_accent,
                    "Слушать подборку",
                )
                .clicked()
            {
                s.start(app, ui.ctx(), first);
            }
            if theme::pill_button(ui, &p, "Добавить файлы", total == 0).clicked() {
                s.pick(None, ui.ctx());
            }
            if theme::soft_button(
                ui,
                &p,
                Some(Icon::Globe),
                "Опубликовать для всех",
                s.draft.is_some(),
            )
            .clicked()
            {
                if s.draft.is_some() {
                    s.draft = None;
                } else {
                    s.draft = Some(Default::default());
                }
            }
        });
        if s.draft.is_some() {
            s.form(app, ui);
        }
        ui.add_space(9.);
        ui.horizontal_wrapped(|ui| {
            for (shared, name) in [(false, "Мои треки"), (true, "От участников")]
            {
                if theme::soft_button(ui, &p, None, name, s.show_shared == shared).clicked() {
                    s.show_shared = shared;
                }
            }
            let width = if compact { 180. } else { 240. };
            widgets::search_field(
                ui,
                &p,
                app.locale,
                egui::Id::unique("my-filter"),
                &mut s.filter,
                "Найти в подборке",
                width,
            );
            if s.show_shared
                && theme::icon_button(
                    ui,
                    Icon::Refresh,
                    17.,
                    p.secondary,
                    p.text,
                    "Обновить каталог",
                )
                .clicked()
            {
                s.refresh(app, ui.ctx(), true);
            }
        });
        if s.importing.is_some() {
            theme::subtle(ui, &p, "Читаю файлы…");
        }
        if !s.message.is_empty() {
            theme::subtle(ui, &p, &s.message);
        }
        if s.show_shared {
            theme::subtle(
                ui,
                &p,
                if app.offline {
                    "Нет подключения к интернету"
                } else if s.sync.is_some() {
                    "Обновляю каталог…"
                } else {
                    &s.sync_msg
                },
            );
        }
        ui.add_space(9.);
        let (sep, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.), Sense::hover());
        ui.painter().text(
            sep.left_center() + vec2(14., 0.),
            egui::Align2::LEFT_CENTER,
            "#        НАЗВАНИЕ",
            theme::medium(11.),
            p.secondary,
        );
        ui.painter().hline(
            sep.x_range(),
            sep.bottom(),
            egui::Stroke::new(1., p.outline),
        );
        let rows = if s.show_shared { &s.shared } else { &s.files };
        let ids: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter(|(_, song)| song.matches(&s.filter))
            .map(|(i, _)| i)
            .collect();
        if ids.is_empty() {
            ui.add_space(18.);
            theme::subtle(
                ui,
                &p,
                if !s.filter.is_empty() {
                    "По этому запросу ничего не найдено"
                } else if s.show_shared {
                    "Здесь появятся опубликованные записи участников"
                } else {
                    "Добавьте MP3, FLAC, WAV, OGG или M4A"
                },
            );
        }
        let before = s.files.len();
        for i in ids {
            let song = if s.show_shared {
                s.shared[i].clone()
            } else {
                s.files[i].clone()
            };
            s.row(app, ui, i, &song, false);
            if before != s.files.len() {
                break;
            }
        }
        if !s.show_shared && !s.legacy.is_empty() && app.user.is_some() {
            ui.add_space(16.);
            theme::section_title(ui, &p, "Сохранено ранее");
            for (title, uri) in &s.legacy {
                if title.to_lowercase().contains(&s.filter.to_lowercase())
                    && theme::soft_button(ui, &p, Some(Icon::Music), title, false).clicked()
                {
                    app.actions.push(Action::OpenUri(uri.clone()));
                }
            }
        }
    });
}

impl Shelf {
    fn form(&mut self, app: &mut App, ui: &mut egui::Ui) {
        let p = app.palette;
        ui.add_space(10.);
        let mut close = false;
        Frame::new().corner_radius(10.).fill(p.panel).inner_margin(16).show(ui,|ui|{
            let post=self.draft.as_mut().unwrap();
            ui.set_width(ui.available_width());
            theme::section_title(ui,&p,"Публикация в общем поиске");
            ui.label(egui::RichText::new("В открытой заявке GitHub будут видны ваш профиль, исполнитель, название и ссылка. Файлы с ПК остаются на компьютере.").size(13.).color(p.secondary));
            ui.add_space(6.);
            for (field,hint,limit) in [(&mut post.artist,"Исполнитель",100),(&mut post.title,"Название трека",100),(&mut post.url,"https://raw.githubusercontent.com/автор/проект/main/track.mp3",480)]{
                let edit=egui::TextEdit::singleline(field).desired_width(ui.available_width()).hint_text(hint).char_limit(limit).margin(egui::Margin::symmetric(10,7));
                widgets::text_edit(ui,app.locale,edit);
            }
            ui.add_space(5.);
            ui.checkbox(&mut post.permission,"У меня есть право публиковать эту запись");
            if !post.url.is_empty() && !community::supported(&post.url){
                theme::subtle(ui,&p,"Нужна прямая ссылка GitHub Raw. Путь латиницей без пробелов, файл до 64 МБ.");
            }
            ui.horizontal_wrapped(|ui|{
                let link=post.draft();
                if ui.add_enabled_ui(link.is_some(),|ui|theme::pill_button(ui,&p,"Подтвердить на GitHub",true)).inner.clicked() && let Some(url)=link{
                    app.actions.push(Action::OpenUrl(url));
                    self.message="Нажмите Create в GitHub, затем обновите вкладку «От участников».".into();close=true;
                }
                if theme::soft_button(ui,&p,None,"Отмена",false).clicked(){close=true;}
            });
        });
        if close {
            self.draft = None;
        }
    }
    fn row(&mut self, app: &mut App, ui: &mut egui::Ui, i: usize, song: &Song, search: bool) {
        let p = app.palette;
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.), Sense::hover());
        if !ui.is_rect_visible(r) {
            return;
        }
        let shared = song.remote.is_some();
        let empty = song.file.is_none() && !shared;
        let active = self.session.as_ref().is_some_and(|x| x.song == *song);
        let playing = active
            && self.session.as_ref().is_some_and(|x| {
                let a = x.state();
                !a.paused && !a.done
            });
        let id = egui::Id::unique(("song-entry", search, shared, i));
        let hover = ui.rect_contains_pointer(r);
        if active || hover {
            ui.painter().rect_filled(
                r,
                6.,
                if active {
                    p.surface_active
                } else {
                    p.surface_hover
                },
            );
        }
        let c = r.center().y;
        let col = |x: f32, w: f32| Rect::from_center_size(egui::pos2(x, c), vec2(w, 32.));
        let action_width = if empty {
            132.
        } else if search {
            0.
        } else if shared {
            38.
        } else if r.width() > 510. {
            110.
        } else {
            38.
        };
        let right = r.right() - action_width;
        let title_area = Rect::from_min_max(r.min, egui::pos2(right, r.bottom()));
        let hit = ui
            .interact(title_area, id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if hover || active || search {
            theme::paint_icon(
                ui,
                if empty {
                    Icon::Plus
                } else if playing {
                    Icon::PauseFilled
                } else {
                    Icon::PlayFilled
                },
                col(r.left() + 18., 30.),
                16.,
                if active { p.accent } else { p.text },
            );
        } else {
            ui.painter().text(
                egui::pos2(r.left() + 18., c),
                egui::Align2::CENTER_CENTER,
                (i + 1).to_string(),
                theme::regular(13.),
                p.secondary,
            );
        }
        let art = Rect::from_min_size(r.min + vec2(38., 7.), vec2(42., 42.));
        if let Some(url) = song.art() {
            widgets::paint_cover(
                ui,
                &p,
                Some(&url),
                art,
                5.,
                Icon::Music,
                Some(app.backend.art()),
            );
        } else {
            ui.painter()
                .rect_filled(art, 6., crate::ui::blend(p.panel, p.accent, 0.18));
            theme::paint_icon(
                ui,
                if shared {
                    Icon::Globe
                } else {
                    Icon::AudioLines
                },
                art,
                20.,
                p.accent,
            );
        }
        let show_time = right - r.left() > 340. && song.duration > 0;
        let w = (right - r.left() - 100. - if show_time { 55. } else { 0. }).max(1.);
        let line = |dy| Rect::from_min_size(egui::pos2(r.left() + 92., c + dy), vec2(w, 20.));
        cell(
            ui,
            line(-20.),
            &song.title,
            14.5,
            if active { p.accent } else { p.text },
            true,
        );
        let src = if shared {
            "От участника"
        } else if empty {
            "Нет файла"
        } else {
            "С компьютера"
        };
        cell(
            ui,
            line(0.),
            &format!("{}  ·  {src}", song.artist),
            12.5,
            p.secondary,
            false,
        );
        if show_time {
            ui.painter().text(
                egui::pos2(right - 10., c),
                egui::Align2::RIGHT_CENTER,
                time(song.duration),
                theme::regular(13.),
                p.secondary,
            );
        }
        let mut choose = false;
        if empty {
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(col(right + 66., 130.))
                    .layout(Layout::left_to_right(Align::Center)),
                |ui| {
                    choose = theme::soft_button(ui, &p, None, "Выбрать файл", false).clicked();
                },
            );
        } else if !search {
            let button = |slot, icon, tip: &str| {
                theme::icon_button_at(
                    ui,
                    id.with(slot),
                    col(r.right() - 19. - 36. * slot as f32, 32.),
                    icon,
                    16.,
                    p.secondary,
                    p.text,
                    false,
                    tip,
                )
                .clicked()
            };
            if let Some(n) = song.issue {
                if button(0, Icon::Info, "Открыть сведения о публикации")
                {
                    app.actions.push(Action::OpenUrl(format!(
                        "https://github.com/Dima111212121/Resonara/issues/{n}"
                    )));
                }
            } else {
                if r.width() > 510. {
                    if button(2, Icon::Globe, "Опубликовать для всех") {
                        self.draft = Some(community::Post {
                            title: song.title.clone(),
                            artist: song.artist.clone(),
                            ..Default::default()
                        });
                        ui.scroll_to_cursor(Some(Align::BOTTOM));
                    }
                    choose = button(1, Icon::Pencil, "Выбрать другой файл");
                }
                if button(
                    0,
                    Icon::Minus,
                    "Убрать из подборки и оставить файл на компьютере",
                ) && self.importing.is_none()
                {
                    if active {
                        self.session = None;
                    }
                    if song.featured {
                        self.files[i] = Song::pinned();
                    } else {
                        self.files.remove(i);
                    }
                    self.save();
                    return;
                }
            }
        }
        if choose || (empty && hit.clicked()) {
            self.pick(Some(i), ui.ctx());
        } else if hit.clicked() {
            if active && self.session.as_ref().is_some_and(|x| !x.state().done) {
                self.act(&Action::TogglePlay, ui.ctx());
            } else {
                self.start(app, ui.ctx(), song.clone());
            }
        }
    }
}

pub fn player_bar(app: &mut App, ui: &mut egui::Ui) -> bool {
    SHELF.with_borrow_mut(|s| {
        let Some(session) = &s.session else {
            return false;
        };
        let status = session.state();
        let song = session.song.clone();
        let p = app.palette;
        let mut action = None;
        let mut dismiss = false;
        let mut retry = false;
        egui::Panel::bottom("player-bar")
            .exact_size(theme::PLAYER_BAR_HEIGHT)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(p.panel)
                    .inner_margin(egui::Margin::symmetric(14, 0)),
            )
            .show(ui, |ui| {
                let r = ui.max_rect();
                let c = r.center();
                let id = egui::Id::unique("personal-bar");
                let rect = |x, y, w, h| Rect::from_center_size(egui::pos2(x, y), vec2(w, h));
                let icon = |ui: &egui::Ui, key: &str, x, icon, tint, tip| {
                    theme::icon_button_at(
                        ui,
                        id.with(key),
                        rect(x, c.y, 32., 34.),
                        icon,
                        17.,
                        tint,
                        p.text,
                        false,
                        tip,
                    )
                    .clicked()
                };
                if icon(
                    ui,
                    "close",
                    r.right() - 14.,
                    Icon::X,
                    p.secondary,
                    "Остановить и закрыть",
                ) {
                    dismiss = true;
                }
                let left = r.left();
                let compact = r.width() < 770.;
                let cover = rect(left + 24., c.y, 48., 48.);
                widgets::paint_cover(
                    ui,
                    &p,
                    song.art().as_deref(),
                    cover,
                    6.,
                    Icon::Music,
                    Some(app.backend.art()),
                );
                let middle = if compact { c.x + 12. } else { c.x };
                let width = (r.width() * 0.39).clamp(214., 550.);
                let textw = (middle - width / 2. - left - 67.).max(35.);
                let text =
                    |y| Rect::from_min_size(egui::pos2(left + 60., c.y + y), vec2(textw, 21.));
                cell(ui, text(-21.), &song.title, 14., p.text, true);
                cell(ui, text(0.), &song.artist, 12.5, p.secondary, false);
                if let Some(message) = &status.error {
                    let x = middle - width / 2.;
                    let w = (r.right() - x - 96.).max(90.);
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(Rect::from_center_size(
                                egui::pos2(x + w / 2., c.y),
                                vec2(w, 62.),
                            ))
                            .layout(Layout::left_to_right(Align::Center)),
                        |ui| {
                            ui.label(egui::RichText::new(message).size(13.).color(p.warning));
                        },
                    );
                    if icon(
                        ui,
                        "retry",
                        r.right() - 54.,
                        Icon::Refresh,
                        p.text,
                        "Повторить",
                    ) {
                        retry = true;
                    }
                    return;
                }
                if !status.ready {
                    ui.painter().text(
                        c,
                        egui::Align2::CENTER_CENTER,
                        "Открываю запись…",
                        theme::regular(13.),
                        p.secondary,
                    );
                    return;
                }
                let controls = |dx| rect(middle + dx, c.y - 11., 36., 36.);
                if theme::circle_button_in_cell(
                    ui,
                    id.with("play"),
                    controls(0.),
                    if status.paused {
                        Icon::PlayFilled
                    } else {
                        Icon::PauseFilled
                    },
                    36.,
                    p.accent,
                    p.accent_hover,
                    p.on_accent,
                    if status.paused {
                        "Играть"
                    } else {
                        "Пауза"
                    },
                )
                .clicked()
                {
                    action = Some(Action::TogglePlay);
                }
                if song.file.is_some() {
                    for (offset, glyph, tip, a) in [
                        (-46., Icon::SkipBackFilled, "Предыдущий", Action::Previous),
                        (46., Icon::SkipForwardFilled, "Следующий", Action::Next),
                    ] {
                        if theme::icon_button_at(
                            ui,
                            id.with(tip),
                            controls(offset),
                            glyph,
                            17.,
                            p.secondary,
                            p.text,
                            false,
                            tip,
                        )
                        .clicked()
                        {
                            action = Some(a);
                        }
                    }
                }
                if theme::icon_button_at(
                    ui,
                    id.with("loop"),
                    controls(87.),
                    if s.repeat {
                        Icon::Repeat1
                    } else {
                        Icon::Repeat
                    },
                    17.,
                    if s.repeat { p.accent } else { p.secondary },
                    p.text,
                    false,
                    "Повторять запись",
                )
                .clicked()
                {
                    action = Some(Action::CycleRepeat);
                }
                let y = c.y + 22.;
                for (x, ms) in [
                    (middle - width / 2. + 20., status.position),
                    (middle + width / 2. - 20., status.length),
                ] {
                    ui.painter().text(
                        egui::pos2(x, y),
                        egui::Align2::CENTER_CENTER,
                        time(ms),
                        theme::regular(11.5),
                        p.secondary,
                    );
                }
                if status.length > 0
                    && let widgets::SliderEvent::Committed(x) = widgets::thin_slider_at(
                        ui,
                        &p,
                        id.with("seek"),
                        "Позиция",
                        status.position as f32 / status.length as f32,
                        rect(middle, y, width - 88., 18.),
                        None,
                    )
                {
                    action = Some(Action::Seek((status.length as f32 * x) as u32));
                }
                let volume = if compact { 62. } else { 100. };
                if icon(
                    ui,
                    "mute",
                    r.right() - volume - 62.,
                    if s.volume == 0 {
                        Icon::VolumeX
                    } else {
                        Icon::Volume2
                    },
                    p.secondary,
                    "Включить или выключить звук",
                ) {
                    action = Some(Action::ToggleMute);
                }
                let x = widgets::thin_slider_at(
                    ui,
                    &p,
                    id.with("volume"),
                    "Громкость",
                    s.volume as f32 / 100.,
                    rect(r.right() - 43. - volume / 2., c.y, volume, 22.),
                    Some(0.05),
                );
                if let widgets::SliderEvent::Dragging(v) | widgets::SliderEvent::Committed(v) = x {
                    action = Some(Action::SetVolume((v * 100.).round() as u8));
                }
            });
        if let Some(a) = action {
            s.act(&a, ui.ctx());
        }
        if dismiss {
            s.session = None;
        }
        if retry {
            s.start(app, ui.ctx(), song);
        }
        true
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_order_skips_placeholders_and_ends_after_the_last_file() {
        let a = Song {
            file: Some("a.wav".into()),
            ..Default::default()
        };
        let b = Song {
            file: Some("b.wav".into()),
            ..Default::default()
        };
        let shared = Song {
            remote: Some("shared".into()),
            ..Default::default()
        };
        let shelf = Shelf {
            files: vec![a.clone(), Song::pinned(), b.clone()],
            ..Default::default()
        };
        assert_eq!(shelf.neighbour(&a, true), Some(&b));
        assert_eq!(shelf.neighbour(&b, false), Some(&a));
        assert_eq!(shelf.neighbour(&b, true), None);
        assert_eq!(shelf.neighbour(&shared, true), None);
    }
    #[test]
    fn searchable_without_spotify_or_remote_video() {
        let pin = Song::pinned();
        assert!(!pin.matches("unrelated"));
        for q in ["lib", "liberame", "Iwasaki", "Taku Hell", "Gurren Lagann"] {
            assert!(pin.matches(q));
        }
        assert!(pin.file.is_none() && pin.remote.is_none());
        let mut shelf = Shelf {
            files: vec![pin.clone()],
            ..Default::default()
        };
        let mut song = pin;
        song.file = Some("user.flac".into());
        shelf.import(None, vec![song.clone(), song]);
        assert_eq!(shelf.files.len(), 1);
        assert_eq!(
            shelf.files[0].file.as_deref(),
            Some(std::path::Path::new("user.flac"))
        );
    }
    #[test]
    fn old_library_only_opens_valid_spotify_uris() {
        let json = br#"{"lists":[{"name":"Saved","items":[{"src":{"Page":"https://open.spotify.com/track/1iMNzuvcBw8B2BlKHgnenP?si=s"}},{"src":{"Page":"https://example.org/file"}}]}]}"#;
        let links = read_legacy(json);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].1, "spotify:track:1iMNzuvcBw8B2BlKHgnenP");
    }

    #[test]
    fn existing_account_selection_survives_restart() {
        let id = "a".repeat(32);
        let mut settings = Settings {
            web_client_id: Some(id.clone()),
            ..Default::default()
        };
        configure(&mut settings, false);
        assert_eq!(settings.web_client_id.as_deref(), Some(id.as_str()));
        assert!(!settings.update_automatically);
    }
}

#[cfg(test)]
mod player_ui_verification {
    use super::*;
    use crate::{
        app::AppOptions,
        backend::{AuthStatus, Waker},
        paths::AppDirs,
    };

    fn click(ctx: &egui::Context, app: &mut App, size: [f32; 2], label: &str) {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0], size[1]));
        let mut frame = |events| {
            let mut result = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.frame_ui(ui);
                    overlay(app, ui.ctx());
                },
            );
            result.textures_delta.clear();
            result.platform_output.accesskit_update.unwrap()
        };
        for _ in 0..4 {
            frame(vec![]);
        }
        let snapshot = frame(vec![]);
        let rect = snapshot
            .nodes
            .iter()
            .find(|(_, node)| node.label().is_some_and(|l| l.contains(label)))
            .unwrap_or_else(|| {
                panic!(
                    "missing {label} {:?}",
                    snapshot
                        .nodes
                        .iter()
                        .filter_map(|(_, node)| node.label())
                        .collect::<Vec<_>>()
                )
            })
            .1
            .bounds()
            .unwrap();
        let pos = egui::pos2(
            (rect.x0 + rect.x1) as f32 / 2.,
            (rect.y0 + rect.y1) as f32 / 2.,
        );
        assert!(screen.contains(pos), "{label} outside window");
        for pressed in [true, false] {
            frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
        for _ in 0..5 {
            frame(vec![]);
        }
    }
    #[test]
    fn round_trip_shelf() {
        let root = std::env::temp_dir().join(format!("resonara-spot-ui-{}", std::process::id()));
        let mut s = Settings::default();
        configure(&mut s, true);
        s.web_client_id = Some("0".repeat(32));
        let mut app = App::new(
            &Waker::default(),
            AppDirs {
                config: root.join("config"),
                state: root.join("state"),
                cache: root.join("cache"),
            },
            s,
            AppOptions {
                media_controls: false,
                restore_sign_in: false,
                tray: false,
                autostart: false,
            },
        );
        app.auth = AuthStatus::SignedOut;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        theme::install(&ctx);
        for size in [[1080., 710.], [760., 520.]] {
            click(&ctx, &mut app, size, "Моя подборка");
            assert!(is_open());
            click(&ctx, &mut app, size, "Опубликовать для всех");
            SHELF.with_borrow(|s| assert!(s.draft.is_some()));
            click(&ctx, &mut app, size, "Опубликовать для всех");
            click(&ctx, &mut app, size, "От участников");
            SHELF.with_borrow(|s| assert!(s.show_shared));
            click(&ctx, &mut app, size, "Мои треки");
            SHELF.with_borrow(|s| assert!(!s.show_shared));
            click(&ctx, &mut app, size, "Ко входу");
            assert!(!is_open());
        }
    }
}
#[cfg(test)]
mod playlist_counts {
    use super::*;
    use crate::{
        api::models::{PlayableItem, PlaylistItem, SavedTrack, Track},
        app::AppOptions,
        backend::Waker,
        paths::AppDirs,
    };
    #[test]
    fn large_playlist_and_liked_count() {
        let root = std::env::temp_dir().join(format!("resonara-stats-{}", std::process::id()));
        let mut settings = Settings::default();
        configure(&mut settings, true);
        settings.language = crate::settings::LanguageChoice::Locale(crate::i18n::Locale::Russian);
        let mut app = App::new(
            &Waker::default(),
            AppDirs {
                config: root.join("config"),
                state: root.join("state"),
                cache: root.join("cache"),
            },
            settings,
            AppOptions {
                media_controls: false,
                restore_sign_in: false,
                tray: false,
                autostart: false,
            },
        );
        crate::demo::populate(&mut app);
        let ctx = egui::Context::default();
        theme::install(&ctx);
        ctx.enable_accesskit();
        app.apply(Action::Open(Page::Playlist("pl1".into())), &ctx);
        let page = app.playlist_pages.get_mut("pl1").unwrap();
        page.items.items.clear();
        page.items.revision += 1;
        page.items.total = Some(3859);
        page.items.next_offset = None;
        page.items.loaded_once = true;
        app.library.liked.items.clear();
        app.library.liked.revision += 1;
        app.library.liked.total = Some(12);
        app.library.liked.next_offset = None;
        app.library.liked.loaded_once = true;
        for i in 0..3859 {
            let song = Track {
                name: format!("Test {i}"),
                uri: format!("spotify:track:test{i}"),
                duration_ms: 596100000 / 3859 + u32::from(i < (596100000 % 3859)),
                ..Default::default()
            };
            if i < 12 {
                app.library.liked.items.push(SavedTrack {
                    added_at: None,
                    track: song.clone(),
                });
            }
            page.items.items.push(PlaylistItem {
                added_by: None,
                added_at: None,
                is_local: false,
                item: Some(PlayableItem::Track(song)),
                track: None,
            });
        }
        let rendered = |app: &mut App| {
            let mut labels = String::new();
            for _ in 0..3 {
                let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(1080., 710.));
                let mut result = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| app.frame_ui(ui),
                );
                result.textures_delta.clear();
                labels.clear();
                for (_, n) in result.platform_output.accesskit_update.unwrap().nodes {
                    for text in [n.label(), n.value()].into_iter().flatten() {
                        labels.push_str(text);
                        labels.push('|');
                    }
                }
            }
            labels
        };
        let labels = rendered(&mut app);
        assert!(
            labels.contains("3 859 треков")
                && labels.contains("165 ч 35 мин")
                && labels.contains("12 в любимых")
        );
        app.library.liked.items.pop();
        app.library.liked.revision += 1;
        let labels = rendered(&mut app);
        assert!(labels.contains("11 в любимых"));
        let page = app.playlist_pages.get_mut("pl1").unwrap();
        page.items.items.truncate(100);
        page.items.revision += 1;
        page.items.next_offset = Some(100);
        page.items.loading = true;
        let labels = rendered(&mut app);
        assert!(
            labels.contains("≥ 11 в любимых")
                && labels.contains("за 100 из 3859")
                && !labels.contains("165 ч 35 мин")
        );
    }
}
