//! Spotify results, delayed autocomplete and explicit transport selection.
use super::ui::{clipped, hint, panel, primary, ACC, DIM, GREY, RAISED, SIDE};
use super::*;
use egui::{vec2, Align, Button, Layout, RichText as Text, ScrollArea, TextEdit, Ui};
use zeroize::Zeroizing;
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
        self.sound = sound::Sound::new();
    }
    pub(super) fn start_spotify_list(&mut self, hits: Vec<Hit>) {
        self.play_selection(hits, 0)
    }
    pub(super) fn play_selection(&mut self, hits: Vec<Hit>, index: usize) {
        let name = match self.view {
            View::List(i) => self.db.lists[i].name.clone(),
            View::Collection => "Медиатека".into(),
            View::Queue => "Очередь".into(),
            _ => "Недавно слушали".into(),
        };
        self.run_list(
            Hit {
                name,
                by: if matches!(self.view, View::List(_)) {
                    "Плейлист Resonara".into()
                } else {
                    String::new()
                },
                ..Default::default()
            },
            hits,
            index,
        )
    }
    pub(super) fn spotify_cmd(&mut self, cmd: Cmd) {
        if self.sound.list.is_some() || self.sound.staged.is_some() {
            match &cmd {
                Cmd::Prev | Cmd::Next => {
                    if let Some(h) = self.sound.step(matches!(cmd, Cmd::Prev), false) {
                        self.spotify_cmd(Cmd::Play(h))
                    } else if matches!(cmd, Cmd::Prev) {
                        self.spotify_cmd(Cmd::Seek(0))
                    } else {
                        self.sound.status = "Это последний трек списка.".into()
                    }
                    return;
                }
                Cmd::Shuffle(on) => {
                    for l in [&mut self.sound.list, &mut self.sound.staged]
                        .into_iter()
                        .flatten()
                    {
                        l.set_shuffle(*on)
                    }
                    return;
                }
                Cmd::Repeat(mode) => {
                    for l in [&mut self.sound.list, &mut self.sound.staged]
                        .into_iter()
                        .flatten()
                    {
                        l.repeat = mode
                    }
                    return;
                }
                Cmd::Queue(h) => {
                    for l in [&mut self.sound.list, &mut self.sound.staged]
                        .into_iter()
                        .flatten()
                    {
                        l.enqueue(h.clone())
                    }
                    self.msg = format!("В очереди  ·  {}", h.name);
                    return;
                }
                _ => {}
            }
        }
        self.finder.suggest = false;
        if let Cmd::Play(h) = &cmd {
            if h.blocked {
                self.msg = "Эта версия недоступна в Spotify".into();
                return;
            }
            self.msg.clear();
            self.sound.preview = Some(h.clone());
            if self.sound.pairing.is_some() {
                self.sound.pending.retain(|c| matches!(c, Cmd::Probe));
                self.sound.resume_after_pair = true;
                return;
            }
        }
        if self.sound.local {
            if !self.sound.path.is_file() {
                self.sound.status =
                    "Подключите Soloist один раз в настройках воспроизведения.".into();
                return;
            }
        } else if !self.finder.session.as_ref().is_some_and(|s| s.controls) {
            self.sound.status =
                "В настройках звука разрешите управление Spotify или подключите Soloist.".into();
            return;
        }
        self.sound.add(cmd);
    }
    pub(super) fn start_engine(&mut self, ctx: &egui::Context) {
        let initial = self.db.level;
        let e = self.sound.engine.clone();
        let path = self.sound.path.clone();
        let install = !path.is_file();
        let key = Zeroizing::new(std::mem::take(&mut self.sound.key));
        self.sound.cancel_wait();
        self.sound.status = if install {
            "Загружаю Soloist с сервера Spotify…"
        } else {
            "Проверяю вход в Soloist…"
        }
        .into();
        self.transport(ctx, false, move || {
            let result = (if install {
                crate::install::download()
            } else {
                Ok(path)
            })
            .and_then(|path| {
                let mut engine = e.lock().map_err(|_| "Перезапустите плеер".to_string())?;
                engine.initial = initial;
                engine.launch(&path, key)
            });
            Ok(Reply::Transport(Box::new(sound::Report {
                session: None,
                cmd: None,
                result,
            })))
        })
    }
    fn transport(
        &mut self,
        ctx: &egui::Context,
        quiet: bool,
        job: impl FnOnce() -> Result<Reply, String> + Send + 'static,
    ) {
        self.sound.working = true;
        self.sound.quiet = quiet;
        // Connect and search share refresh tokens. Local audio is independent.
        if !self.sound.local {
            self.busy = true;
        }
        let tx = self.tx.clone();
        let c = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(job());
            c.request_repaint()
        });
    }
    pub(super) fn tick_spotify(&mut self, ctx: &egui::Context) {
        if !self.busy {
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
                    }
                } else {
                    ctx.request_repaint_after(wait)
                }
            }
        }
        if self.sound.working
            || self.busy
                && (!self.sound.local || matches!(self.sound.pending.front(), Some(Cmd::Devices)))
        {
            return;
        }
        if self.sound.pairing.is_some() {
            if let Some(at) = self.sound.poll_at {
                if at <= Instant::now() {
                    self.sound.poll_at = None;
                    self.sound.pending.push_front(Cmd::Probe);
                } else {
                    ctx.request_repaint_after(at.saturating_duration_since(Instant::now()))
                }
            }
        }
        let dispatch =
            self.sound.pairing.is_none() || matches!(self.sound.pending.front(), Some(Cmd::Probe));
        if let Some(cmd) = dispatch.then(|| self.sound.pending.pop_front()).flatten() {
            if matches!(cmd, Cmd::Play(_) | Cmd::Resume) {
                self.playing = None;
                self.sound.status.clear();
            }
            let path = self.sound.path.clone();
            let e = self.sound.engine.clone();
            let local = self.sound.local && !matches!(cmd, Cmd::Devices);
            let initial = self.db.level;
            let context = if matches!(cmd, Cmd::Play(_)) && !self.busy && self.can_control() {
                self.sound.staged.as_ref().and_then(sound::context_body)
            } else {
                None
            };
            let mut session = if local && context.is_none() {
                None
            } else {
                self.finder.session.clone()
            };
            let mut device = self.sound.device.clone();
            let mut name = self.sound.name.clone();
            if !matches!(cmd, Cmd::Play(_) | Cmd::Devices) {
                if let Some(n) = &self.sound.now {
                    device.clone_from(&n.id);
                    name.clone_from(&n.device)
                }
            }
            if !local || context.is_some() {
                self.busy = true;
            }
            self.transport(
                ctx,
                matches!(cmd, Cmd::State | Cmd::Volume(_) | Cmd::Probe),
                move || {
                    let result = if local {
                        e.lock()
                            .map_err(|_| "Перезапустите плеер".to_string())
                            .and_then(|mut e| {
                                e.initial = initial;
                                e.send(&path, &cmd, || match (session.as_mut(), context.as_ref()) {
                                    (Some(s), Some(body)) => sound::local_context(s, body),
                                    _ => false,
                                })
                            })
                    } else if let Some(s) = session.as_mut() {
                        sound::connect(s, &cmd, &device, &name, context.as_ref())
                    } else {
                        Err("Войдите в Spotify".into())
                    };
                    Ok(Reply::Transport(Box::new(sound::Report {
                        cmd: Some(cmd),
                        result,
                        session,
                    })))
                },
            );
            return;
        }
        if self.sound.pairing.is_some() {
            return;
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
        self.artist_play = None;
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
        } else if matches!(h.kind, Kind::Playlist | Kind::Album) {
            self.open_shelf(h, false)
        } else {
            self.play_search_hit(h, None)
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
            if std::mem::take(&mut self.finder.focus) {
                ui.memory_mut(|m| m.request_focus(id))
            }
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
            ui.add_enabled_ui(!self.busy || self.sound.working, |ui| {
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
                && matches!(self.finder.kind, Kind::All | Kind::Track)
                && ui.button("Ещё 10 треков").clicked()
                && !self.busy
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
                                self.play_search_hit(h.clone(), None)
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
                        ui.push_id(&h.uri, |ui| self.hit_row(ui, h, ctx, None));
                    }
                }
                if !any && filter != Kind::All {
                    hint(ui, "В этой категории пока нет совпадений.")
                }
            });
    }
    pub(super) fn hit_row(
        &mut self,
        ui: &mut Ui,
        h: &Hit,
        ctx: &egui::Context,
        index: Option<usize>,
    ) {
        let source = self
            .sound
            .active_source()
            .is_some_and(|s| !s.uri.is_empty() && s.uri == h.uri);
        let current = source
            || self.sound.now.as_ref().is_some_and(|n| {
                n.hit.uri == h.uri
                    && index.is_none_or(|i| {
                        self.sound
                            .list
                            .as_ref()
                            .is_none_or(|l| l.source.uri != self.shelf.owner.uri || l.index() == i)
                    })
            });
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
                self.play_search_hit(h.clone(), index)
            }
            let start = ui.next_widget_position();
            self.art.show(ui, h, 42.);
            if matches!(h.kind, Kind::Album | Kind::Playlist)
                && ui
                    .interact(
                        egui::Rect::from_min_size(start, vec2(42., 42.)),
                        ui.make_persistent_id("open"),
                        egui::Sense::click(),
                    )
                    .clicked()
            {
                self.open_shelf(h.clone(), false)
            }
            if source {
                controls::speaker(ui);
            }
            let space = if h.kind == Kind::Track { 238. } else { 150. };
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
                        if let Some(i) = index {
                            self.play_search_hit(h.clone(), Some(i))
                        } else {
                            self.pick(h.clone(), ctx)
                        }
                    }
                    if source {
                        clipped(ui, "Сейчас играет", ACC)
                    } else {
                        clipped(ui, &subtitle(h), DIM)
                    }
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
                if matches!(h.kind, Kind::Playlist | Kind::Album) {
                    if ui.small_button("Открыть").clicked() {
                        self.open_shelf(h.clone(), false)
                    }
                } else if h.blocked {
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
        assert_eq!(p.sound.staged.as_ref().unwrap().upcoming().count(), 1);
    }
    #[test]
    fn old_login_requires_upgrade_and_no_browser_auto_open() {
        let mut p = Player::new(None);
        p.finder.session = Some(spotify::Session::new("1".repeat(32), String::new()));
        p.spotify_cmd(Cmd::Play(sample().hits[1].clone()));
        assert!(!p.sound.dialog && p.sound.pending.is_empty() && !p.sound.status.is_empty());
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
        p.view = View::Search;
        p.query = "Lin".into();
        p.finder.session = Some(session());
        p.finder.page = sample();
        p.finder.suggest = true;
        p.sound.accept(
            Some(Cmd::Play(p.finder.page.hits[1].clone())),
            Ok(sound::Output::State(Some(sound::Now {
                hit: p.finder.page.hits[1].clone(),
                running: true,
                volume: Some(46),
                device: "PC".into(),
                ..Default::default()
            }))),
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
