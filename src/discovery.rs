//! Spotify results, delayed autocomplete and explicit transport selection.
use super::ui::{clipped, hint, panel, primary, ACC, DIM, GREY, RAISED, SIDE};
use super::*;
use egui::{vec2, Align, Button, Layout, RichText as Text, ScrollArea, TextEdit, Ui};
use zeroize::{Zeroize, Zeroizing};
fn clock(ms: u64) -> String {
    format!("{}:{:02}", ms / 60000, (ms / 1000) % 60)
}
fn suggestions(page: &spotify::Page) -> Vec<Hit> {
    let mut v = vec![];
    for h in page
        .top()
        .into_iter()
        .chain(page.hits.iter().filter(|h| h.kind == Kind::Artist).take(3))
        .chain(page.hits.iter().filter(|h| h.kind == Kind::Track).take(3))
    {
        if !v.iter().any(|x: &Hit| x.uri == h.uri) {
            v.push(h.clone())
        }
    }
    v.truncate(5);
    v
}
impl Player {
    pub(super) fn reset_audio(&mut self) {
        if let Ok(mut e) = self.sound.engine.lock() {
            e.stop()
        }
        soloist::forget();
        self.sound = sound::Sound::default();
    }
    pub(super) fn start_spotify_list(&mut self, mut hits: Vec<Hit>) {
        if hits.is_empty() {
            return;
        }
        self.spotify_cmd(Cmd::Play(hits.remove(0)));
        if !self.sound.dialog {
            let n = hits.len();
            for h in hits.into_iter().take(49) {
                self.sound.add(Cmd::Queue(h))
            }
            if n > 49 {
                self.msg = "Отправляю первые 50 треков Spotify.".into()
            }
        }
    }
    pub(super) fn spotify_cmd(&mut self, cmd: Cmd) {
        self.finder.suggest = false;
        if let Cmd::Play(h) = &cmd {
            if h.blocked {
                self.msg = "Эта версия недоступна в Spotify".into();
                return;
            }
            self.sound.preview = Some(h.clone());
        }
        if self.sound.local {
            if !self.sound.path.is_file() {
                self.sound.dialog = true;
                self.sound.status = "Укажите официальный soloist.exe.".into();
                return;
            }
        } else if !self.finder.session.as_ref().is_some_and(|s| s.controls) {
            self.sound.dialog = true;
            self.sound.status = "Разрешите управление Spotify или подключите Soloist.".into();
            return;
        }
        self.sound.add(cmd);
    }
    fn start_engine(&mut self, ctx: &egui::Context) {
        let e = self.sound.engine.clone();
        let path = self.sound.path.clone();
        let key = Zeroizing::new(std::mem::take(&mut self.sound.key));
        self.sound.status = "Запуск Soloist…".into();
        self.load(ctx, move || {
            let result = e
                .lock()
                .map_err(|_| "Перезапустите плеер".to_string())
                .and_then(|mut e| e.launch(&path, key));
            Ok(Reply::Transport(Box::new(sound::Report {
                session: None,
                cmd: None,
                result,
            })))
        })
    }
    pub(super) fn tick_spotify(&mut self, ctx: &egui::Context) {
        if self.busy {
            return;
        }
        if let Some(cmd) = self.sound.pending.pop_front() {
            if matches!(cmd, Cmd::Play(_) | Cmd::Resume) {
                self.playing = None;
                self.sound.status = "Запускаю Spotify…".into();
            }
            let path = self.sound.path.clone();
            let e = self.sound.engine.clone();
            let local = self.sound.local;
            let mut session = if local {
                None
            } else {
                self.finder.session.clone()
            };
            let device = self.sound.device.clone();
            self.load(ctx, move || {
                let result = if local {
                    e.lock()
                        .map_err(|_| "Перезапустите плеер".to_string())
                        .and_then(|mut e| e.send(&path, &cmd))
                } else if let Some(s) = session.as_mut() {
                    sound::connect(s, &cmd, &device)
                } else {
                    Err("Войдите в Spotify".into())
                };
                Ok(Reply::Transport(Box::new(sound::Report {
                    cmd: Some(cmd),
                    result,
                    session,
                })))
            });
            return;
        }
        if let Some(when) = self.finder.deadline {
            let wait = when.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                self.finder.deadline = None;
                if self.view == View::Search
                    && self.finder.source == Catalog::Spotify
                    && self.finder.session.is_some()
                    && !self.query.trim().is_empty()
                {
                    self.search(ctx);
                    return;
                }
            } else {
                ctx.request_repaint_after(wait)
            }
        }
        if let Some(when) = self.sound.poll_at {
            let wait = when.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                self.sound.poll_at = None;
                self.sound.add(Cmd::State);
                ctx.request_repaint()
            } else {
                ctx.request_repaint_after(wait)
            }
        }
    }
    fn edited(&mut self, ctx: &egui::Context) {
        self.finder.page = Default::default();
        self.finder.cursor = None;
        self.finder.submitted.clear();
        self.finder.more = false;
        self.results.clear();
        self.msg.clear();
        let auto = self.finder.source == Catalog::Spotify
            && self.finder.session.is_some()
            && self.query.trim().chars().count() >= 2;
        self.finder.suggest = auto;
        let delay = Duration::from_millis(350);
        self.finder.deadline = auto.then(|| Instant::now() + delay);
        if auto {
            ctx.request_repaint_after(delay)
        }
    }
    fn pick(&mut self, h: Hit, ctx: &egui::Context) {
        self.finder.suggest = false;
        self.finder.cursor = None;
        if h.kind == Kind::Artist {
            self.query = h.name;
            self.finder.kind = Kind::All;
            self.finder.page = Default::default();
            self.search(ctx)
        } else {
            self.spotify_cmd(Cmd::Play(h))
        }
    }
    pub(super) fn search_header(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let linked = self.finder.session.is_some();
        let spotify = self.finder.source == Catalog::Spotify;
        let options = if self.finder.suggest {
            let mut v = suggestions(&self.finder.page);
            if ui.available_height() < 490. {
                v.truncate(3)
            }
            v
        } else {
            vec![]
        };
        ui.horizontal(|ui| {
            let id = ui.make_persistent_id("search");
            if ui.memory(|m| m.has_focus(id)) && !options.is_empty() {
                let k = |key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
                if k(egui::Key::ArrowDown) {
                    self.finder.cursor =
                        Some(self.finder.cursor.map_or(0, |v| (v + 1) % options.len()))
                }
                if k(egui::Key::ArrowUp) {
                    self.finder.cursor = Some(
                        self.finder
                            .cursor
                            .unwrap_or(0)
                            .checked_sub(1)
                            .unwrap_or(options.len() - 1),
                    )
                }
                if k(egui::Key::Escape) {
                    self.finder.suggest = false;
                    self.finder.cursor = None
                }
            }
            let r = ui.add_sized(
                [ui.available_width() - 145., 38.],
                TextEdit::singleline(&mut self.query)
                    .id(id)
                    .char_limit(200)
                    .margin(egui::Margin::same(9))
                    .hint_text("Песня, исполнитель, альбом или плейлист"),
            );
            if r.changed() {
                self.edited(ctx)
            }
            if r.clicked() && spotify && linked {
                self.finder.suggest = true
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                || ui
                    .add_enabled(!self.query.trim().is_empty(), primary("Найти"))
                    .clicked()
            {
                self.finder.suggest = false;
                if let Some(h) = self.finder.cursor.take().and_then(|i| options.get(i)) {
                    self.pick(h.clone(), ctx)
                } else if self.finder.submitted != self.query.trim()
                    || self.finder.page.hits.is_empty()
                {
                    self.search(ctx)
                }
            }
            if ui.button("×").on_hover_text("Очистить").clicked() {
                self.query.clear();
                self.edited(ctx);
                r.request_focus()
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(!self.busy, |ui| {
                if ui.selectable_label(spotify, "Spotify").clicked() && !spotify {
                    self.choose(Catalog::Spotify);
                    self.edited(ctx)
                }
                ui.menu_button(
                    if spotify {
                        "Другие каталоги"
                    } else {
                        match self.finder.source {
                            Catalog::Local => "Медиатека",
                            Catalog::Apple => "iTunes",
                            _ => "Audius",
                        }
                    },
                    |ui| {
                        for (source, name) in [
                            (Catalog::Local, "Моя медиатека"),
                            (Catalog::Audius, "Audius"),
                            (Catalog::Apple, "iTunes · каталог"),
                        ] {
                            if ui.button(name).clicked() {
                                self.choose(source);
                                self.search(ctx);
                                ui.close_menu()
                            }
                        }
                    },
                );
            });
            if ui
                .button(if linked {
                    "Аккаунт"
                } else {
                    "Подключить Spotify"
                })
                .clicked()
            {
                self.finder.settings = true;
            }
            if ui
                .button(if self.sound.local {
                    "Звук · Soloist"
                } else {
                    "Звук · Connect"
                })
                .clicked()
            {
                self.sound.dialog = true
            }
            if self.busy {
                ui.spinner();
            }
            if self.finder.source == Catalog::Local {
                ui.checkbox(&mut self.only_playable, "Только доступные");
            }
        });
    }
    fn category_row(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        ui.horizontal_wrapped(|ui| {
            for k in [
                Kind::All,
                Kind::Artist,
                Kind::Track,
                Kind::Playlist,
                Kind::Album,
            ] {
                if ui
                    .selectable_label(self.finder.kind == k, k.label())
                    .clicked()
                {
                    self.finder.kind = k;
                    self.finder.suggest = false;
                    self.finder.cursor = None;
                }
            }
            if self.finder.more
                && !self.busy
                && matches!(self.finder.kind, Kind::All | Kind::Track)
                && ui.button("Ещё 10 треков").clicked()
            {
                self.finder.suggest = false;
                self.spotify_page(ctx, self.finder.offset + 10)
            }
        });
    }
    pub(super) fn discover(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        if self.finder.session.is_none() {
            ui.add_space(18.);
            ui.heading("Искать и слушать в Resonara");
            hint(
                ui,
                "Войдите один раз. Для Spotify Connect понадобится Premium.",
            );
            if ui.add(primary("Войти через Spotify")).clicked() {
                self.finder.settings = true
            }
            return;
        }
        self.category_row(ui, ctx);
        ui.separator();
        if self.query.trim().is_empty() {
            ui.add_space(17.);
            ui.heading("Что послушаем?");
            hint(
                ui,
                "Начните вводить название. Стрелками выберите подсказку, Enter подтвердит выбор.",
            );
            ui.horizontal_wrapped(|ui| {
                for s in ["Linkin Park", "In the End", "Daft Punk"] {
                    if ui.button(s).clicked() {
                        self.query = s.into();
                        self.search(ctx)
                    }
                }
            });
            return;
        }
        if self.finder.suggest && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.finder.suggest = false
        }
        if self.finder.suggest && !self.finder.page.hits.is_empty() {
            let mut suggestions = suggestions(&self.finder.page);
            if ui.available_height() < 385. {
                suggestions.truncate(3);
            }
            let selected = self.finder.cursor;
            let mut picked = None;
            panel(SIDE, 6).corner_radius(8.).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                for (i, h) in suggestions.iter().enumerate() {
                    let label = format!(
                        "{}     ·     {}",
                        h.name,
                        if h.by.is_empty() {
                            h.kind.label()
                        } else {
                            &h.by
                        }
                    );
                    if ui
                        .add_sized(
                            [ui.available_width(), 25.],
                            egui::SelectableLabel::new(
                                Some(i) == selected,
                                Text::new(label).size(14.),
                            ),
                        )
                        .clicked()
                    {
                        picked = Some(h.clone())
                    }
                }
            });
            if let Some(h) = picked {
                self.pick(h, ctx);
                return;
            }
        }
        let filter = self.finder.kind;
        let page = &self.finder.page;
        let top = page.top().cloned();
        if top.is_none() {
            if !self.busy && self.finder.deadline.is_none() {
                hint(
                    ui,
                    if self.query.trim().chars().count() < 2 {
                        "Введите ещё один символ или нажмите Enter."
                    } else if self.msg.is_empty() {
                        "Нажмите Enter для поиска."
                    } else {
                        &self.msg
                    },
                )
            }
            return;
        }
        let hits = page.hits.clone();
        ScrollArea::vertical()
            .id_salt(("spotify", self.finder.submitted.clone(), filter as u8))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if filter == Kind::All {
                    let h = top.unwrap();
                    panel(RAISED, 12).corner_radius(9.).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            self.art.show(ui, &h, 76.);
                            ui.allocate_ui_with_layout(
                                vec2((ui.available_width() - 120.).max(100.), 76.),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.spacing_mut().item_spacing.y = 3.;
                                    hint(ui, "Лучшее совпадение  ·  Spotify");
                                    if ui
                                        .add(
                                            egui::Label::new(Text::new(&h.name).size(20.).strong())
                                                .truncate()
                                                .sense(egui::Sense::click()),
                                        )
                                        .clicked()
                                    {
                                        self.pick(h.clone(), ctx)
                                    }
                                    clipped(ui, &subtitle(&h), DIM);
                                },
                            );
                            if ui.add_enabled(!h.blocked, primary("▶ Играть")).clicked() {
                                self.spotify_cmd(Cmd::Play(h.clone()))
                            }
                        });
                    });
                }
                let mut any = false;
                for k in [Kind::Track, Kind::Artist, Kind::Playlist, Kind::Album] {
                    if filter != Kind::All && filter != k {
                        continue;
                    }
                    let count = hits.iter().filter(|h| h.kind == k).count();
                    if count == 0 {
                        continue;
                    }
                    any = true;
                    ui.add_space(6.);
                    ui.horizontal(|ui| {
                        ui.strong(k.label());
                        if filter == Kind::All && count > 4 && ui.small_button("Все →").clicked()
                        {
                            self.finder.kind = k;
                            self.finder.suggest = false;
                        }
                    });
                    for h in hits.iter().filter(|h| h.kind == k).take(
                        if filter == Kind::All && k != Kind::Track {
                            4
                        } else {
                            usize::MAX
                        },
                    ) {
                        ui.push_id(&h.uri, |ui| self.hit_row(ui, h, ctx));
                    }
                }
                if !any && filter != Kind::All {
                    hint(ui, "В этой категории пока нет совпадений.")
                }
            });
    }
    fn hit_row(&mut self, ui: &mut Ui, h: &Hit, ctx: &egui::Context) {
        let current = self.sound.now.as_ref().is_some_and(|n| n.hit.uri == h.uri);
        let color = if h.blocked {
            GREY
        } else if current {
            ACC
        } else {
            C::WHITE
        };
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!h.blocked, Button::new(Text::new("▶").color(color)))
                .on_hover_text(if h.blocked {
                    "Недоступно для этого аккаунта"
                } else {
                    "Слушать через Spotify"
                })
                .clicked()
            {
                self.spotify_cmd(Cmd::Play(h.clone()))
            }
            self.art.show(ui, h, 42.);
            let space = if h.kind == Kind::Track { 238. } else { 95. };
            ui.allocate_ui_with_layout(
                vec2((ui.available_width() - space).max(80.), 44.),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.spacing_mut().item_spacing.y = 2.;
                    if ui
                        .add(
                            egui::Label::new(Text::new(&h.name).strong().color(color))
                                .truncate()
                                .sense(egui::Sense::click()),
                        )
                        .on_hover_text(&h.name)
                        .clicked()
                        && !h.blocked
                    {
                        self.pick(h.clone(), ctx)
                    }
                    clipped(ui, &subtitle(h), DIM);
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.menu_button("•••", |ui| {
                    if h.kind == Kind::Track {
                        let t = h.track();
                        if ui.button("Сохранить в медиатеку").clicked() {
                            self.db.collection.add(t.clone());
                            self.save();
                            self.msg = "Сохранено".into();
                            ui.close_menu()
                        }
                        if ui.button("Новый плейлист").clicked() {
                            self.new_playlist(Some(t.clone()));
                            ui.close_menu()
                        }
                        for p in &mut self.db.lists {
                            if ui.button(format!("В «{}»", p.name)).clicked() {
                                p.add(t.clone());
                                self.save();
                                ui.close_menu();
                                break;
                            }
                        }
                    }
                    ui.hyperlink_to("Оригинал в Spotify ↗", spotify::web(&h.uri));
                });
                if h.blocked {
                    hint(ui, "Недоступно")
                } else if h.kind == Kind::Track {
                    if ui.button("+ В очередь").clicked() {
                        self.spotify_cmd(Cmd::Queue(h.clone()))
                    }
                    if h.ms > 0 {
                        hint(ui, &clock(h.ms))
                    }
                }
            });
        });
    }
}
fn subtitle(h: &Hit) -> String {
    let label = if h.by.is_empty() {
        match h.kind {
            Kind::Playlist => "Плейлист",
            Kind::Album => "Альбом",
            Kind::Track => "Трек",
            _ => "Исполнитель",
        }
    } else {
        &h.by
    };
    format!("{}{}", if h.explicit { "[E]  " } else { "" }, label)
}

impl Player {
    pub(super) fn spotify_bar(&mut self, ctx: &egui::Context, ui: &mut Ui) {
        let Some(n) = self.sound.now.clone() else {
            return;
        };
        if n.running {
            ctx.request_repaint_after(Duration::from_millis(450));
        }
        ui.horizontal(|ui| {
            self.art.show(ui, &n.hit, 48.);
            ui.allocate_ui_with_layout(
                vec2((ui.available_width() - 475.).max(92.), 48.),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.spacing_mut().item_spacing.y = 3.;
                    clipped(ui, &n.hit.name, C::WHITE);
                    clipped(ui, &format!("Spotify  ·  {}", subtitle(&n.hit)), ACC);
                },
            );
            if ui.button("Назад").clicked() {
                self.spotify_cmd(Cmd::Prev)
            }
            if ui
                .add(primary(if n.running {
                    "Пауза"
                } else {
                    "Играть"
                }))
                .clicked()
            {
                self.toggle(ctx)
            }
            if ui.button("Далее").clicked() {
                self.spotify_cmd(Cmd::Next)
            }
            if ui.button("Звук").on_hover_text(&n.device).clicked() {
                self.sound.dialog = true
            }
            if ui
                .button("Скрыть")
                .on_hover_text("Поставить на паузу и вернуться к локальным файлам")
                .clicked()
            {
                if n.running {
                    self.spotify_cmd(Cmd::Pause)
                }
                self.sound.now = None;
                self.sound.poll_at = None;
            }
            if let Some(gain) = n.volume {
                let mut v = self.sound.gain.unwrap_or(gain);
                ui.spacing_mut().slider_width = 76.;
                let r = ui
                    .add(egui::Slider::new(&mut v, 0..=100).show_value(false))
                    .on_hover_text(format!("Громкость  {gain} %"));
                if r.changed() {
                    self.sound.gain = Some(v)
                }
                if r.drag_stopped() || r.changed() && !r.dragged() {
                    self.sound.gain = None;
                    self.spotify_cmd(Cmd::Volume(v))
                }
            }
        });
        if n.hit.ms > 0 {
            ui.horizontal(|ui| {
                let mut v = self.sound.seek.unwrap_or_else(|| self.sound.pos());
                hint(ui, &clock(v));
                ui.spacing_mut().slider_width = (ui.available_width() - 65.).max(100.);
                let r = ui.add(egui::Slider::new(&mut v, 0..=n.hit.ms).show_value(false));
                if r.changed() {
                    self.sound.seek = Some(v)
                }
                if r.drag_stopped() || r.changed() && !r.dragged() {
                    self.sound.seek = None;
                    self.spotify_cmd(Cmd::Seek(v))
                }
                hint(ui, &clock(n.hit.ms))
            });
        }
    }
    pub(super) fn audio_dialog(&mut self, ctx: &egui::Context) {
        if !self.sound.dialog {
            return;
        }
        egui::Window::new("Звук Spotify").collapsible(false).resizable(false).show(ctx,|ui|{
     ui.set_width(460.);
     ui.add_enabled_ui(!self.busy&&self.sound.pending.is_empty(),|ui|{
       ui.horizontal(|ui|{
          if ui.selectable_label(!self.sound.local,"Spotify Connect").clicked()&&self.sound.local{
              self.reset_audio();self.sound.dialog=true
          }
          if ui.selectable_label(self.sound.local,"На этом ПК · Soloist").clicked()&&!self.sound.local{
              self.sound.local=true;self.sound.devices.clear();self.sound.now=None;self.sound.poll_at=None;self.sound.status.clear();
          }
       });
       ui.separator();
       if self.sound.local{
         ui.label("1. Скачайте Windows x86_64 с сайта Spotify и распакуйте архив.");
         ui.horizontal(|ui|{
           ui.hyperlink_to("Скачать Soloist ↗","https://developer.spotify.com/personal/documentation/soloist/reference/downloads-and-updates");
           #[cfg(windows)]
           if ui.button("Выбрать soloist.exe").clicked(){
              if let Some(path)=rfd::FileDialog::new().add_filter("Soloist",&["exe"]).pick_file(){self.sound.path=path}
           }
         });
         if !self.sound.path.as_os_str().is_empty(){clipped(ui,&self.sound.path.to_string_lossy(),DIM)}
         ui.label("2. При первом запуске вставьте личный ключ Soloist.");
         ui.hyperlink_to("Получить ключ Spotify Soloist ↗","https://developer.spotify.com/dashboard/soloist");
         ui.add(TextEdit::singleline(&mut self.sound.key).password(true).hint_text("Soloist API key").desired_width(436.));
         hint(ui,"Ключ получает выбранный файл. Используйте только официальный soloist.exe. Ключ сохраняет сам Soloist в профиле Windows.");
         if ui.add_enabled(self.sound.path.is_file(),primary("Запустить Soloist")).clicked(){self.start_engine(ctx)}
         ui.label("3. Один раз выберите Resonara в меню устройств Spotify на том же Wi-Fi. Затем запускайте песни здесь.");
       }else{
         ui.label("Для Premium. Откройте Spotify на ПК или другом устройстве, войдите в тот же аккаунт и выберите, где должен звучать трек.");
         if self.finder.session.as_ref().is_some_and(|s|s.controls){
           if ui.button("Обновить устройства").clicked(){self.spotify_cmd(Cmd::Devices)}
           if ui.selectable_label(self.sound.device.is_empty(),"Активное устройство Spotify").clicked(){self.sound.device.clear();self.sound.name.clear();}
           ScrollArea::vertical().max_height(146.).show(ui,|ui|{
             for d in &self.sound.devices{
               if ui.selectable_label(self.sound.device==d.id,format!("{}{}",d.name,if d.active{"  ·  активно"}else{""})).clicked(){
                 self.sound.name=d.name.clone();self.sound.device=d.id.clone()
               }
             }
           });
         }else{
           hint(ui,"Для управления звуком разрешите доступ к устройствам Spotify при входе. Для Alpha 2 понадобится повторный вход.");
           if ui.add(primary("Разрешить управление Spotify")).clicked(){
             self.sound.dialog=false;self.finder.settings=true;
             if let Some(s)=&self.finder.session{self.finder.id=s.id.clone();self.login(ctx)}
           }
         }
       }
       if let Some(h)=self.sound.preview.clone(){
         if ui.add(primary("▶ Запустить выбранную запись")).on_hover_text(&h.name).clicked(){self.spotify_cmd(Cmd::Play(h))}
       }
     });
     if self.busy{ui.spinner();}
     if !self.sound.status.is_empty(){ui.label(&self.sound.status);}
     if ui.button("Закрыть").clicked(){self.sound.key.zeroize();self.sound.dialog=false}
   });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> spotify::Page {
        let artist = serde_json::json!({"type":"artist","id":"0123456789012345678901","name":"Linkin Park","images":[{"url":"https://i.scdn.co/image/test","width":300}]});
        let track = serde_json::json!({"id":"ABCDEFGHIJKLMNOPQRSTUV","name":"In the End","type":"track","duration_ms":217000,"artists":[{"name":"Linkin Park"}]});
        let mut restricted = track.clone();
        restricted["id"] = "1234567890123456789012".into();
        restricted["is_playable"] = false.into();
        let v = serde_json::json!({"best_match":{"items":[artist]},"artists":{"items":[artist]},"tracks":{"items":[track,restricted]},"albums":{"items":[{"name":"Hybrid Theory","id":"ZZZZZZZZZZZZZZZZZZZZZZ"}]},"playlists":{"items":[null,{"id":"aaaaaaaaaaaaaaaaaaaaaa","name":"Rock"}]}});
        spotify::read_page(&v, 0).unwrap()
    }
    fn session() -> spotify::Session {
        let mut s = spotify::Session::new("1".repeat(32), String::new());
        s.controls = true;
        s
    }
    #[test]
    fn artist_best_match_categories_and_restricted_versions() {
        let page = sample();
        assert_eq!(page.hits.len(), 5);
        assert_eq!(page.top().unwrap().name, "Linkin Park");
        assert_eq!(
            suggestions(&page)
                .iter()
                .filter(|h| h.kind == Kind::Artist)
                .count(),
            1
        );
        assert_eq!(page.items[0].title, "In the End");
        assert!(page.hits[2].blocked);
        assert_eq!(page.hits[4].kind, Kind::Playlist);
    }
    #[test]
    fn typing_debounces_discards_stale_results_and_clears() {
        let ctx = egui::Context::default();
        let mut p = Player::new(None);
        p.finder.session = Some(session());
        p.query = "L".into();
        p.edited(&ctx);
        assert!(p.finder.deadline.is_none());
        p.query = "Lin".into();
        p.edited(&ctx);
        assert!(p.finder.deadline.is_some());
        p.tx.send(Ok(Reply::Spotify(
            session(),
            Ok(Box::new(sample())),
            0,
            "Li".into(),
        )))
        .unwrap();
        p.poll(&ctx);
        assert!(p.finder.page.hits.is_empty());
        p.tx.send(Ok(Reply::Spotify(
            session(),
            Ok(Box::new(sample())),
            0,
            "Lin".into(),
        )))
        .unwrap();
        p.poll(&ctx);
        assert_eq!(p.finder.page.hits.len(), 5);
        p.query.clear();
        p.edited(&ctx);
        assert!(p.finder.page.hits.is_empty() && p.finder.deadline.is_none());
    }
    #[test]
    fn saved_spotify_track_sends_play_without_browser_or_local_queue() {
        let ctx = egui::Context::default();
        let mut p = Player::new(None);
        p.finder.session = Some(session());
        p.db.collection.items = sample().items;
        p.view = View::Collection;
        let result = ctx.run(Default::default(), |c| p.do_action(Action::Play, 0, c));
        assert!(!result
            .platform_output
            .commands
            .iter()
            .any(|x| matches!(x, egui::OutputCommand::OpenUrl(_))));
        assert!(matches!(p.sound.pending.front(),Some(Cmd::Play(h)) if h.name=="In the End"));
        p.do_action(Action::Enqueue, 0, &ctx);
        assert!(p.db.queue.is_empty());
        assert!(matches!(p.sound.pending.back(), Some(Cmd::Queue(_))));
    }
    #[test]
    fn old_login_requires_upgrade_and_no_browser_auto_open() {
        let mut p = Player::new(None);
        p.finder.session = Some(spotify::Session::new("1".repeat(32), String::new()));
        p.spotify_cmd(Cmd::Play(sample().hits[1].clone()));
        assert!(p.sound.dialog && p.sound.pending.is_empty());
        p.finder.session = None;
        p.query = "Lin".into();
        let ctx = egui::Context::default();
        let out = ctx.run(Default::default(), |c| p.search(c));
        assert!(p.finder.settings);
        assert!(!out
            .platform_output
            .commands
            .iter()
            .any(|x| matches!(x, egui::OutputCommand::OpenUrl(_))));
    }
    #[test]
    fn connected_search_and_playback_render_at_minimum_size() {
        let mut p = Player::new(None);
        p.query = "Lin".into();
        p.finder.session = Some(session());
        p.finder.page = sample();
        p.finder.suggest = true;
        p.sound.accept(
            Some(Cmd::Play(p.finder.page.hits[1].clone())),
            Ok(sound::Output::Sent),
        );
        let c = egui::Context::default();
        style(&c);
        for k in [
            Kind::All,
            Kind::Track,
            Kind::Album,
            Kind::Artist,
            Kind::Playlist,
        ] {
            p.finder.kind = k;
            let out = c.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(910., 540.),
                    )),
                    ..Default::default()
                },
                |c| p.show(c),
            );
            assert!(out.shapes.len() > 20);
            p.finder.suggest = false;
        }
    }
}
