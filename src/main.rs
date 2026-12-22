#![cfg_attr(windows, windows_subsystem = "windows")]
mod audio;
mod browse;
mod catalog;
mod controls;
mod covers;
mod discovery;
mod home;
mod install;
mod library;
mod link;
#[cfg(windows)]
mod publisher;
mod remote;
mod sequence;
mod settings;
mod soloist;
mod sound;
mod spotify;
mod ui;
mod updates;

use audio::Playback;
use eframe::egui::{self, Color32 as C};
use library::{move_item, Library, Source, Track};
use remote::{Command, Remote};
use sound::Cmd;
use spotify::{Hit, Kind};
use std::time::Instant;
use std::{path::PathBuf, sync::mpsc, time::Duration};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum View {
    Home,
    Settings,
    Shelf,
    Search,
    Collection,
    Queue,
    List(usize),
    Remote,
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
enum Catalog {
    #[default]
    Spotify,
    Local,
    Audius,
    Apple,
}
#[derive(Default)]
struct Search {
    focus: bool,
    source: Catalog,
    session: Option<spotify::Session>,
    id: String,
    settings: bool,
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    submitted: String,
    page: spotify::Page,
    kind: Kind,
    deadline: Option<Instant>,
    cursor: Option<usize>,
    suggest: bool,
    more: bool,
    offset: usize,
}
enum Reply {
    Batch(Box<browse::Batch>),
    Login(spotify::Session),
    Spotify(
        spotify::Session,
        Result<Box<spotify::Page>, String>,
        usize,
        String,
    ),
    Transport(Box<sound::Report>),
    Search(Vec<Track>, String),
    Resolved(Track),
}
enum Action {
    Play,
    Enqueue,
    Library,
    Add(usize),
    Up,
    Down,
    Remove,
    Find,
    Open,
}

struct Player {
    shelf: browse::Shelf,
    artist_play: Option<Hit>,
    db: Library,
    path: Option<PathBuf>,
    view: View,
    msg: String,
    error: String,
    query: String,
    finder: Search,
    sound: sound::Sound,
    art: covers::Covers,
    updater: updates::Manager,
    only_playable: bool,
    failed: Vec<(Source, String)>,
    results: Vec<Track>,
    filter: String,
    busy: bool,
    tx: mpsc::Sender<Result<Reply, String>>,
    rx: mpsc::Receiver<Result<Reply, String>>,
    playing: Option<Playback>,
    history: Vec<Track>,
    volume: f32,
    remote: Remote,
    add_name: String,
    add_link: String,
    show_link: bool,
    new_name: String,
    show_new: bool,
    add_to_new: Option<Track>,
    delete_list: bool,
}
fn db_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("XDG_DATA_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(base.join("Resonara").join("library.json"))
}
impl Player {
    fn new(mut path: Option<PathBuf>) -> Self {
        let loaded = path
            .as_ref()
            .ok_or("Папка профиля недоступна".to_string())
            .and_then(|p| Library::load(p));
        let mut error = String::new();
        let mut db = loaded.unwrap_or_else(|e| {
            error = format!("Запись отключена, файл коллекции сохранён без изменений. {e}");
            path = None;
            Library::default()
        });
        db.start_idle();
        let mut sound = sound::Sound::new();
        if db.prefer_connect {
            sound.local = false;
        }
        sound.linear = db.linear;
        let (tx, rx) = mpsc::channel();
        Self {
            db,
            path,
            view: View::Home,
            shelf: Default::default(),
            artist_play: None,
            msg: String::new(),
            error,
            query: String::new(),
            updater: updates::Manager::default(),
            sound,
            art: Default::default(),
            finder: Search {
                id: spotify::configured_id(),
                session: if cfg!(test) {
                    None
                } else {
                    spotify::Session::restore()
                },
                ..Default::default()
            },
            only_playable: false,
            failed: vec![],
            results: vec![],
            filter: String::new(),
            busy: false,
            tx,
            rx,
            playing: None,
            history: vec![],
            volume: 0.65,
            remote: Remote::default(),
            add_name: String::new(),
            add_link: String::new(),
            show_link: false,
            new_name: String::new(),
            show_new: false,
            add_to_new: None,
            delete_list: false,
        }
    }
    fn save(&mut self) {
        if let Some(path) = &self.path {
            self.error = self.db.save(path).err().unwrap_or_default()
        }
    }
    fn switch(&mut self, v: View) {
        self.finder.suggest = false;
        self.finder.deadline = None;
        self.artist_play = None;
        self.shelf.autoplay = false;
        if self.view == View::Settings && v != View::Settings {
            zeroize::Zeroize::zeroize(&mut self.sound.key)
        }
        self.sound.dialog = false;
        self.view = v;
        self.finder.focus = v == View::Search;
        if v == View::Settings && self.can_control() && !self.sound.working {
            self.sound.add(Cmd::Devices)
        }
        self.filter.clear();
        self.msg.clear()
    }
    fn items(&self) -> &[Track] {
        match self.view {
            View::Home => &self.db.recent,
            View::Search => &self.results,
            View::Collection => &self.db.collection.items,
            View::Queue => &self.db.queue,
            View::List(i) => &self.db.lists[i].items,
            View::Settings | View::Remote | View::Shelf => &[],
        }
    }
    fn load(
        &mut self,
        ctx: &egui::Context,
        job: impl FnOnce() -> Result<Reply, String> + Send + 'static,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.msg.clear();
        let tx = self.tx.clone();
        let c = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(job());
            c.request_repaint();
        });
    }
    fn choose(&mut self, source: Catalog) {
        if self.busy {
            return;
        }
        self.finder.source = source;
        self.finder.kind = Kind::All;
        self.finder.page = Default::default();
        self.finder.deadline = None;
        self.finder.suggest = false;
        self.results.clear();
        self.finder.more = false;
        self.finder.submitted.clear();
        self.only_playable = false;
        self.msg.clear()
    }
    fn login(&mut self, ctx: &egui::Context) {
        self.sign_in(ctx, false)
    }
    fn login_lists(&mut self, ctx: &egui::Context) {
        self.finder.settings = true;
        self.sign_in(ctx, true)
    }
    fn sign_in(&mut self, ctx: &egui::Context, lists: bool) {
        let id = self.finder.id.trim().to_string();
        if !spotify::valid_id(&id) {
            self.msg = "Проверьте Client ID. Нужно 32 символа.".into();
            return;
        }
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.finder.cancel = Some(cancel.clone());
        self.load(ctx, move || {
            spotify::login(id, cancel, lists).map(Reply::Login)
        })
    }
    fn search(&mut self, ctx: &egui::Context) {
        let q = self.query.trim().to_string();
        if self.busy && self.finder.source == Catalog::Spotify {
            self.finder.deadline = Some(Instant::now());
            return;
        }
        self.finder.deadline = None;
        if self.busy || q.is_empty() {
            return;
        }
        self.results.clear();
        self.finder.more = false;
        self.msg.clear();
        self.finder.submitted = q.clone();
        match self.finder.source {
            Catalog::Spotify => self.spotify_page(ctx, 0),
            Catalog::Local => {
                for t in self
                    .db
                    .collection
                    .items
                    .iter()
                    .chain(self.db.lists.iter().flat_map(|l| l.items.iter()))
                {
                    if t.matches(&q) && !self.results.iter().any(|r| r.src == t.src) {
                        self.results.push(t.clone())
                    }
                }
                if self.results.is_empty() {
                    self.msg = "В медиатеке совпадений нет.".into()
                }
            }
            source => self.load(ctx, move || {
                catalog::search(&q, source == Catalog::Apple)
                    .map(|v| Reply::Search(v, String::new()))
            }),
        }
    }
    fn spotify_page(&mut self, ctx: &egui::Context, offset: usize) {
        let q = self.finder.submitted.clone();
        if let Some(mut session) = self.finder.session.clone() {
            self.load(ctx, move || {
                let result = session.search(&q, offset).map(Box::new);
                Ok(Reply::Spotify(session, result, offset, q))
            })
        } else {
            self.finder.settings = true;
            self.msg = "Подключите Spotify для поиска в Resonara.".into()
        }
    }
    fn add_file(&mut self, path: PathBuf) {
        if path.is_file() {
            self.db.collection.add(Track::file(path));
            self.switch(View::Collection)
        }
    }
    fn add_link(&mut self, ctx: &egui::Context) {
        match Track::link(&self.add_link, &self.add_name) {
            Err(s) => {
                self.msg = s;
                return;
            }
            Ok(t) if t.label() == "Audius" => {
                let link = self.add_link.trim().to_string();
                self.load(ctx, move || catalog::resolve(&link).map(Reply::Resolved))
            }
            Ok(t) => {
                self.db.collection.add(t);
                self.switch(View::Collection);
                self.save()
            }
        }
        self.show_link = false;
        self.add_link.clear();
        self.add_name.clear()
    }
    fn available(&self, t: &Track) -> bool {
        t.playable() && !self.failed.iter().any(|(s, _)| s == &t.src)
    }
    fn select(&self) -> Vec<Track> {
        self.items()
            .iter()
            .filter(|t| self.available(t) && t.matches(&self.filter))
            .cloned()
            .collect()
    }
    fn play(&mut self, t: Track, ctx: &egui::Context) {
        if let Some(hit) = Hit::from_track(&t) {
            let hits: Vec<_> = self
                .items()
                .iter()
                .filter(|t| t.matches(&self.filter))
                .filter_map(Hit::from_track)
                .collect();
            if let Some(i) = hits.iter().position(|h| h.uri == hit.uri) {
                self.play_selection(hits, i)
            } else {
                self.play_selection(vec![hit], 0)
            }
            return;
        }
        if self.sound.now.as_ref().is_some_and(|n| n.running) {
            self.msg = "Сначала поставьте Spotify на паузу.".into();
            return;
        }
        self.sound.now = None;
        self.sound.list = None;
        self.sound.staged = None;
        self.sound.native = None;
        self.sound.cancel_wait();
        self.sound.preview = None;
        self.playing = None;
        if let Some(old) = self.db.paused_at.replace(t.clone()) {
            if old.src != t.src {
                self.history.push(old)
            }
        }
        self.msg.clear();
        if t.playable() {
            match Playback::start(t, self.volume, ctx.clone()) {
                Ok(s) => self.playing = Some(s),
                Err(e) => self.msg = e,
            }
        } else {
            self.msg = format!(
                "{} открывается отдельно. Можно найти версию для плеера или перейти дальше.",
                t.label()
            );
        }
        self.save();
    }
    fn next(&mut self, ctx: &egui::Context) {
        if self.sound.now.as_ref().is_some_and(|n| n.running) {
            self.msg = "Сначала поставьте Spotify на паузу.".into();
            return;
        }
        while self.db.queue.first().is_some_and(|t| !self.available(t)) {
            self.db.queue.remove(0);
        }
        if let Some(t) = self.db.take_next() {
            self.play(t, ctx)
        } else {
            self.playing = None;
            if let Some(t) = self.db.paused_at.take() {
                self.history.push(t)
            }
            self.msg = "Очередь закончилась".into();
            self.save();
        }
    }
    fn back(&mut self, ctx: &egui::Context) {
        if let Some(t) = self.history.pop() {
            if let Some(c) = self.db.paused_at.take() {
                self.db.queue.insert(0, c)
            }
            self.play(t, ctx)
        }
    }
    fn toggle(&mut self, ctx: &egui::Context) {
        if self.sound.pairing.is_some() {
            self.sound.cancel_wait();
            return;
        }
        if let Some(n) = &self.sound.now {
            self.spotify_cmd(if n.running { Cmd::Pause } else { Cmd::Resume });
            return;
        }
        if let Some(h) = self.sound.preview.clone() {
            self.spotify_cmd(Cmd::Play(h));
            return;
        }
        if let Some(p) = &self.playing {
            if p.sink.is_paused() {
                p.sink.play()
            } else {
                p.sink.pause()
            }
        } else if let Some(t) = self.db.paused_at.clone() {
            if let Some(h) = Hit::from_track(&t) {
                self.spotify_cmd(Cmd::Play(h))
            } else if let Source::Page(url) = &t.src {
                self.open(url, ctx)
            } else {
                self.failed.retain(|(s, _)| s != &t.src);
                self.play(t, ctx)
            }
        } else if !self.db.queue.is_empty() {
            self.next(ctx)
        }
    }
    fn open(&mut self, url: &str, ctx: &egui::Context) {
        if let Ok(link) = library::https(url) {
            if let Some(p) = &self.playing {
                p.sink.pause()
            }
            ctx.open_url(egui::OpenUrl::new_tab(link.to_string()));
            self.msg =
                "Внешний сервис открыт отдельно. Управление доступно во вкладке «Пульт Windows»."
                    .into()
        }
    }
    fn do_action(&mut self, a: Action, i: usize, ctx: &egui::Context) {
        let Some(t) = self.items().get(i).cloned() else {
            return;
        };
        match a {
            Action::Play => {
                self.failed.retain(|(s, _)| s != &t.src);
                if self.view == View::Queue {
                    self.db.queue.remove(i);
                }
                self.play(t, ctx)
            }
            Action::Open => {
                if let Source::Page(url) = t.src {
                    self.open(&url, ctx)
                }
            }
            Action::Enqueue if spotify::track_uri(&t).is_some() => {
                self.spotify_cmd(Cmd::Queue(Hit::from_track(&t).unwrap()));
                return;
            }
            Action::Enqueue if !self.available(&t) => return,
            Action::Enqueue => {
                self.db.queue.push(t);
                self.msg = format!("Добавлено в очередь   ·   Всего {}", self.db.queue.len())
            }
            Action::Library => {
                self.db.collection.add(t);
                self.msg = "Сохранено в медиатеке".into()
            }
            Action::Add(n) => {
                self.db.lists[n].add(t);
                self.msg = format!("В плейлисте «{}»", self.db.lists[n].name)
            }
            Action::Find => {
                if !self.busy {
                    self.query = if t.artist.contains('.') {
                        t.title
                    } else {
                        format!("{} {}", t.artist, t.title)
                    };
                    self.switch(View::Search);

                    self.search(ctx)
                }
            }
            Action::Up | Action::Down | Action::Remove => {
                let v = match self.view {
                    View::List(n) => &mut self.db.lists[n].items,
                    View::Queue => &mut self.db.queue,
                    View::Collection => &mut self.db.collection.items,
                    _ => return,
                };
                match a {
                    Action::Remove => {
                        v.remove(i);
                    }
                    Action::Up => move_item(v, i, -1),
                    _ => move_item(v, i, 1),
                }
            }
        }
        self.save()
    }
    fn poll(&mut self, ctx: &egui::Context) {
        self.remote.poll();
        while let Ok(r) = self.rx.try_recv() {
            let transport = matches!(r, Ok(Reply::Transport(_)));
            if !transport || !self.sound.local {
                self.busy = false;
            }
            let cancelled = !transport
                && self
                    .finder
                    .cancel
                    .take()
                    .is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed));
            match r {
                _ if cancelled => self.msg = "Вход отменён.".to_owned(),
                Ok(Reply::Batch(b)) => self.accept_batch(*b),
                Ok(Reply::Login(session)) => {
                    let saved = session.remember();
                    self.finder.id = session.id.clone();
                    self.finder.session = Some(session);
                    self.finder.settings = false;
                    self.sound.status.clear();
                    if self.view == View::Shelf {
                        self.shelf.ask = true;
                        continue;
                    }
                    self.choose(Catalog::Spotify);
                    if self.sound.preview.is_some() && !self.sound.local {
                        self.sound.status = "Нажмите ▶ для запуска выбранной записи.".into();
                    }
                    self.msg = if saved {
                        "Spotify подключён.".into()
                    } else {
                        "Spotify подключён до закрытия окна.".into()
                    };
                    if !self.query.trim().is_empty() {
                        self.search(ctx)
                    }
                }
                Ok(Reply::Transport(report)) => {
                    self.sound.working = false;
                    self.sound.quiet = false;
                    let sound::Report {
                        session,
                        cmd,
                        result,
                    } = *report;
                    if let Some(session) = session {
                        self.busy = false;
                        let _ = session.remember();
                        self.finder.session = Some(session);
                    }
                    let old = self.sound.now.as_ref().map(|n| n.hit.uri.clone());
                    let play = matches!(cmd, Some(Cmd::Play(_)));
                    let heard = matches!(&result,Ok(sound::Output::State(Some(n))) if n.running&&(play||Some(&n.hit.uri)!=old.as_ref()));
                    let level = match &result {
                        Ok(sound::Output::Level(v)) if self.sound.local => Some(*v),
                        _ => None,
                    };
                    self.sound.accept(cmd, result);
                    if heard && self.sound.preview.is_none() {
                        if let Some(n) = self
                            .sound
                            .now
                            .as_ref()
                            .filter(|n| n.running && !n.hit.name.is_empty())
                        {
                            self.db.remember(n.hit.track());
                            self.save();
                        }
                    }
                    if let Some(level) = level {
                        if self.sound.requested.is_none() && self.sound.gain.is_none() {
                            self.db.level = Some(level);
                            self.save()
                        }
                    }
                }
                Ok(Reply::Spotify(session, result, offset, q)) => {
                    let _ = session.remember();
                    self.finder.session = Some(session);
                    if self.finder.source == Catalog::Spotify && self.query.trim() == q {
                        match result {
                            Ok(page) => {
                                self.finder.more = page.more;
                                self.finder.offset = offset;
                                if offset == 0 {
                                    self.finder.page = *page
                                } else {
                                    self.finder.page.append(*page)
                                }
                                self.results = self.finder.page.items.clone();
                                if let Some(h) = self.artist_play.take() {
                                    if h.name == q && self.view == View::Search {
                                        self.play_search_hit(h, None)
                                    }
                                }
                                if self.finder.page.hits.is_empty()
                                    && self.finder.page.best.is_none()
                                {
                                    self.msg = "В Spotify нет результатов. Измените запрос.".into()
                                }
                            }
                            Err(e) => {
                                self.finder.suggest = false;
                                self.msg = e
                            }
                        }
                    }
                }
                Err(e) => self.msg = e,
                Ok(Reply::Resolved(t)) => {
                    self.db.collection.add(t);
                    self.switch(View::Collection);
                    self.save()
                }
                Ok(Reply::Search(v, warning)) => {
                    self.msg = warning;
                    for t in v {
                        if !self.results.iter().any(|r| r.src == t.src) {
                            self.results.push(t)
                        }
                    }

                    if self.results.is_empty() && self.msg.is_empty() {
                        self.msg = "Ничего не найдено. Попробуйте другое название.".into()
                    }
                }
            }
        }
        if let Some(p) = &mut self.playing {
            let (pos, total) = p.timing();
            if !p.recorded && pos > 0 {
                p.recorded = true;
                if let Some(t) = &mut self.db.paused_at {
                    t.ms = total;
                    let t = t.clone();
                    self.db.remember(t);
                    self.save()
                }
            }
        }
        if let Some(p) = &mut self.playing {
            match p.poll() {
                Ok(true) => self.next(ctx),
                Err(e) => {
                    self.playing = None;
                    if let Some(t) = &self.db.paused_at {
                        self.failed.retain(|(s, _)| s != &t.src);
                        self.failed.push((t.src.clone(), e.clone()));
                    }
                    if !self.db.queue.is_empty() {
                        self.next(ctx)
                    }
                    self.msg = format!("Не удалось воспроизвести. {e}")
                }
                Ok(false) if !p.sink.is_paused() => {
                    ctx.request_repaint_after(Duration::from_millis(150))
                }
                _ => {}
            }
        }
    }
    fn show(&mut self, ctx: &egui::Context) {
        self.poll(ctx);
        self.art.poll(ctx);
        self.shelf_tick(ctx);
        self.tick_spotify(ctx);
        if !ctx.wants_keyboard_input()
            && !self.updater.open
            && !self.sound.dialog
            && !self.finder.settings
            && !self.show_new
            && !self.show_link
            && ctx.input(|i| i.key_pressed(egui::Key::Space))
        {
            self.toggle(ctx)
        }
        let files = ctx.input(|i| i.raw.dropped_files.clone());
        if !files.is_empty() {
            for f in files {
                if let Some(p) = f.path {
                    self.add_file(p)
                }
            }
            self.save()
        }
        self.bottom(ctx);
        self.sidebar(ctx);
        self.content(ctx);
        self.audio_dialog(ctx);
        self.dialogs(ctx);
        if !self.sound.pending.is_empty()
            && self.sound.pairing.is_none()
            && !self.sound.working
            && (!self.busy || self.sound.local)
        {
            ctx.request_repaint()
        }
        self.updater.display(
            ctx,
            !self.busy
                && !self.sound.working
                && self.path.is_some()
                && self.error.is_empty()
                && !self.show_link
                && !self.show_new,
        );
    }
}
impl eframe::App for Player {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.show(ctx)
    }
}
fn style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(C::from_rgb(235, 236, 243));
    visuals.panel_fill = ui::BASE;
    visuals.window_fill = ui::SIDE;
    visuals.extreme_bg_color = C::from_rgb(9, 9, 10);
    visuals.selection.bg_fill = C::from_rgb(102, 53, 39);
    visuals.widgets.inactive.bg_fill = ui::RAISED;
    visuals.widgets.inactive.weak_bg_fill = ui::RAISED;
    visuals.widgets.hovered.weak_bg_fill = C::from_rgb(57, 57, 60);
    visuals.widgets.active.weak_bg_fill = C::from_rgb(88, 55, 45);
    ctx.set_visuals(visuals);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8., 7.);
        s.spacing.button_padding = egui::vec2(11., 6.);
        s.spacing.interact_size.y = 30.;
        s.animation_time = 0.07;
        for id in [egui::TextStyle::Button, egui::TextStyle::Body] {
            s.text_styles.insert(id, egui::FontId::proportional(15.));
        }
    });
}
fn notify(message: &str) {
    #[cfg(windows)]
    rfd::MessageDialog::new()
        .set_title("Resonara")
        .set_description(message)
        .show();
    #[cfg(not(windows))]
    eprintln!("{message}");
}
fn main() -> eframe::Result<()> {
    if updates::applying() {
        if let Err(e) = updates::apply() {
            notify(&e)
        }
        return Ok(());
    }
    let _guard = match updates::instance() {
        Ok(file) => file,
        Err(e) => {
            notify(&e);
            return Ok(());
        }
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1090., 690.])
            .with_min_inner_size([910., 540.]),
        ..Default::default()
    };
    eframe::run_native(
        "Resonara",
        options,
        Box::new(|cc| {
            style(&cc.egui_ctx);
            Ok(Box::new(Player::new(db_path())))
        }),
    )
}

#[cfg(test)]
mod integration {
    use super::*;
    #[test]
    #[ignore = "Requires two local test files and an audio device (can be a null sink)"]
    fn queue_really_advances() {
        let test = std::env::var_os("RESONARA_TEST_DIR").unwrap();
        let ctx = egui::Context::default();
        let mut p = Player::new(None);
        p.db.queue = vec![
            Track::file(PathBuf::from(&test).join("first.wav")),
            Track::link("https://open.spotify.com/track/test", "external").unwrap(),
            Track::file(PathBuf::from(test).join("second.mp3")),
        ];
        p.next(&ctx);
        let start = std::time::Instant::now();
        while p.playing.is_some() && start.elapsed() < Duration::from_secs(10) {
            p.poll(&ctx);
            std::thread::sleep(Duration::from_millis(30));
        }
        assert!(p.failed.is_empty(), "{:?}", p.failed);
        assert_eq!(
            p.history.iter().map(|t| &*t.title).collect::<Vec<_>>(),
            vec!["first", "second"],
            "{}",
            p.msg
        );
        assert!(p.db.queue.is_empty());
        assert!(p.playing.is_none());
    }
}
