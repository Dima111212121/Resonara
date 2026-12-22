//! Playback strip and a dock opened only by the listener.
use super::ui::{clipped, hint, panel, primary, ACC, BASE, DIM, SIDE};
use super::*;
use egui::{pos2, vec2, Align2, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui};
use zeroize::Zeroize;

const FAVORITES: &str = "Любимые треки";
const INK: C = C::from_rgb(187, 198, 233);
fn timestamp(ms: u64) -> String {
    format!("{}:{:02}", ms / 60000, (ms / 1000) % 60)
}

#[derive(Clone, Copy)]
enum Icon {
    Play,
    Pause,
    Stop,
    Next,
    Prev,
    Shuffle,
    Repeat,
    One,
    Volume,
    Muted,
    Queue,
    Screen,
    Heart,
    Devices,
}
fn icon(ui: &mut Ui, c: Pos2, what: Icon, label: &str, on: bool, enabled: bool) -> bool {
    use Icon::*;
    let big = matches!(what, Play | Pause);
    let sz = if big { 37. } else { 29. };
    let res = ui
        .interact(
            Rect::from_center_size(c, vec2(sz, sz)),
            ui.make_persistent_id(label),
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        )
        .on_hover_text(label);
    let p = ui.painter();
    let hot = (res.hovered() || res.has_focus()) && enabled;
    let mut color = if !enabled {
        C::from_rgb(86, 92, 113)
    } else if on {
        ACC
    } else if hot {
        C::WHITE
    } else {
        INK
    };
    if big {
        p.circle_filled(c, 17., color);
        color = BASE;
    } else if hot {
        p.circle_filled(c, 14., C::from_rgb(53, 57, 73));
    }
    let point = |x, y| c + vec2(x, y);
    let line = |points: &[(f32, f32)]| {
        p.add(Shape::line(
            points.iter().map(|&(x, y)| point(x, y)).collect(),
            Stroke::new(1.55, color),
        ));
    };
    let solid = |points: &[(f32, f32)]| {
        p.add(Shape::convex_polygon(
            points.iter().map(|&(x, y)| point(x, y)).collect(),
            color,
            Stroke::NONE,
        ));
    };
    let block = |x, y, w, h| {
        p.rect_filled(Rect::from_center_size(point(x, y), vec2(w, h)), 1., color);
    };
    match what {
        Play => solid(&[(-4.5, -8.), (8., 0.), (-4.5, 8.)]),
        Pause => {
            block(-3.8, 0., 4., 14.);
            block(3.8, 0., 4., 14.)
        }
        Stop => block(0., 0., 11., 11.),
        Prev | Next => {
            let s = if matches!(what, Prev) { -1. } else { 1. };
            solid(&[(-6. * s, -6.5), (4. * s, 0.), (-6. * s, 6.5)]);
            block(6. * s, 0., 2., 13.)
        }
        Shuffle => {
            line(&[(-8., -5.), (-5., -5.), (-2., -2.)]);
            line(&[(2., 2.), (5., 5.), (8., 5.)]);
            line(&[(-8., 5.), (-5., 5.), (5., -5.), (8., -5.)]);
            for y in [-5., 5.] {
                line(&[(5.5, y - 2.5), (8., y), (5.5, y + 2.5)])
            }
        }
        Repeat | One => {
            for s in [-1., 1.] {
                line(&[
                    (-7. * s, 1. * s),
                    (-7. * s, -3. * s),
                    (-5. * s, -5. * s),
                    (7. * s, -5. * s),
                ]);
                line(&[(4.5 * s, -7.5 * s), (7. * s, -5. * s), (4.5 * s, -2.5 * s)])
            }
            if matches!(what, One) {
                p.text(
                    c,
                    Align2::CENTER_CENTER,
                    "1",
                    FontId::proportional(10.),
                    color,
                );
            }
        }
        Queue => {
            for y in [-5., 0., 5.] {
                line(&[(-7., y), (if y < 0. { 7. } else { 0. }, y)])
            }
            solid(&[(3., -1.), (8., 2.5), (3., 6.)]);
        }
        Screen => {
            for x in [-1., 1.] {
                for y in [-1., 1.] {
                    line(&[(3. * x, 7. * y), (7. * x, 7. * y), (7. * x, 3. * y)])
                }
            }
        }
        Heart => {
            let points = (0..=40)
                .map(|i| {
                    let t = i as f32 * std::f32::consts::TAU / 40.;
                    point(
                        8. * t.sin().powi(3),
                        -1. - 0.48
                            * (13. * t.cos()
                                - 5. * (2. * t).cos()
                                - 2. * (3. * t).cos()
                                - (4. * t).cos()),
                    )
                })
                .collect::<Vec<_>>();
            if on {
                for pts in points.windows(2) {
                    p.add(Shape::convex_polygon(
                        vec![c, pts[0], pts[1]],
                        color,
                        Stroke::new(1., color),
                    ));
                }
            }
            p.add(Shape::line(points, Stroke::new(1.5, color)));
        }
        Volume | Muted => {
            line(&[
                (-8., -3.),
                (-5., -3.),
                (-1., -7.),
                (-1., 7.),
                (-5., 3.),
                (-8., 3.),
                (-8., -3.),
            ]);
            if matches!(what, Muted) {
                line(&[(3., -2.), (8., 3.)]);
                line(&[(8., -2.), (3., 3.)])
            } else {
                line(&[(2., -3.), (3.5, 0.), (2., 3.)]);
                line(&[(5., -6.), (7., -3.), (7.5, 0.), (7., 3.), (5., 6.)])
            }
        }
        Devices => {
            line(&[(1., -6.), (-8., -6.), (-8., 4.), (0., 4.)]);
            line(&[(-5., 7.), (0., 7.)]);
            line(&[(3., -5.), (8., -5.), (8., 7.), (3., 7.), (3., -5.)]);
            p.circle_filled(point(5.5, 4.), 0.95, color);
        }
    }
    enabled && res.clicked()
}
// A gentler low end on the local slider. The endpoints map only to themselves.
fn output_level(level: u8, curved: bool) -> u8 {
    if !curved || level == 0 || level >= 100 {
        return level.min(100);
    }
    let x = u16::from(level);
    (x + (x * (100 - x) + 75) / 150).min(99) as u8
}
fn display_level(raw: u8, curved: bool) -> u8 {
    if !curved || raw == 0 || raw >= 100 {
        return raw.min(100);
    }
    (1..100u8)
        .min_by_key(|x| output_level(*x, true).abs_diff(raw))
        .unwrap_or(raw)
}
fn slider(ui: &mut Ui, rect: Rect, id: &str, label: &str, v: &mut u64, max: u64) -> (bool, bool) {
    let r = ui.interact(
        rect,
        ui.make_persistent_id(id),
        if max > 0 && id != "position" {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        },
    );
    let moving = r.dragged() || r.clicked() || r.drag_stopped();
    if moving {
        if let Some(p) = r.interact_pointer_pos() {
            *v = (((p.x - rect.left()) / rect.width()).clamp(0., 1.) * max as f32).round() as u64;
        }
    }
    let rail = Rect::from_center_size(rect.center(), vec2(rect.width(), 4.));
    let end = rail.left() + rail.width() * (*v).min(max) as f32 / max.max(1) as f32;
    let p = ui.painter();
    p.rect_filled(rail, 2., C::from_rgb(72, 76, 95));
    if max > 0 {
        p.rect_filled(
            Rect::from_min_max(rail.min, pos2(end, rail.bottom())),
            2.,
            if r.hovered() || moving { ACC } else { INK },
        );
        if moving || r.hovered() {
            p.circle_filled(pos2(end, rail.center().y), 5., C::WHITE);
        }
    }
    let commit = r.drag_stopped() || r.clicked();
    r.on_hover_text(label);
    (moving, commit)
}
impl Player {
    fn favorite(&self) -> Option<usize> {
        self.db
            .lists
            .iter()
            .position(|p| p.name.to_lowercase() == FAVORITES.to_lowercase())
    }
    fn like(&mut self, t: Track) {
        if let Some(i) = self.favorite().or_else(|| self.db.create(FAVORITES).ok()) {
            let list = &mut self.db.lists[i];
            if list.items.iter().any(|x| x.src == t.src) {
                list.items.retain(|x| x.src != t.src)
            } else {
                list.add(t)
            }
            self.save()
        }
    }
    fn volume_cmd(&mut self, v: u8, spotify: bool) {
        if spotify {
            self.spotify_cmd(Cmd::Volume(v))
        } else {
            self.volume = v as f32 / 100.;
            if let Some(p) = &self.playing {
                p.sink.set_volume(self.volume)
            }
        }
    }
    fn strip(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        use Icon::*;
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 62.), Sense::hover());
        let mid = r.center().x;
        let w = (r.width() * 0.415).clamp(320., 620.);
        let preview = self.sound.preview.clone();
        let now = self.sound.now.clone();
        let chosen = now.as_ref().map(|n| &n.hit).or(preview.as_ref());
        let spotify = chosen.is_some();
        let track = if let Some(h) = chosen {
            (h.kind == Kind::Track).then(|| h.track())
        } else {
            self.db.paused_at.clone()
        };
        let art = chosen.cloned().unwrap_or_else(|| Hit {
            name: track.as_ref().map(|t| t.title.clone()).unwrap_or_default(),
            ..Default::default()
        });
        let at = |x| pos2(x, r.center().y);
        let cover = Rect::from_center_size(at(r.left() + 24.), vec2(48., 48.));
        ui.scope_builder(egui::UiBuilder::new().max_rect(cover), |ui| {
            self.art.show(ui, &art, 48.)
        });
        let start = r.left() + 60.;
        let heart = mid - w / 2. - 28.;
        let text_rect = Rect::from_min_max(pos2(start, r.top()), pos2(heart - 17., r.bottom()));
        let title = if art.name.is_empty() {
            "Выберите трек"
        } else {
            &art.name
        };
        let sub = if let Some(h) = chosen {
            if h.by.is_empty() {
                "Spotify".to_string()
            } else {
                h.by.clone()
            }
        } else if let Some(t) = &track {
            if t.artist.is_empty() {
                t.label().to_string()
            } else {
                t.artist.clone()
            }
        } else {
            "Пробел для паузы".into()
        };
        let p = ui.painter().with_clip_rect(text_rect);
        for (label, dy, size, color) in
            [(title, -10., 15., C::WHITE), (sub.as_str(), 10., 13., DIM)]
        {
            p.text(
                at(start) + vec2(0., dy),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(size),
                color,
            );
        }
        ui.interact(text_rect, ui.id().with("playing"), Sense::hover())
            .on_hover_text(format!("{title}  ·  {sub}"));
        let track_ms = track.as_ref().map_or(0, |t| t.ms);
        if let Some(t) = track {
            let liked = self
                .favorite()
                .is_some_and(|i| self.db.lists[i].items.iter().any(|x| x.src == t.src));
            if icon(
                ui,
                at(heart),
                Heart,
                if liked {
                    "Убрать из любимых"
                } else {
                    "В любимые Resonara"
                },
                liked,
                true,
            ) {
                self.like(t)
            }
        }
        let playing = now
            .as_ref()
            .map(|n| n.running)
            .unwrap_or_else(|| self.playing.as_ref().is_some_and(|p| !p.sink.is_paused()));
        if playing {
            ctx.request_repaint_after(Duration::from_millis(460))
        }
        let paired = self.sound.pairing.is_some();
        let can = spotify || self.db.paused_at.is_some() || !self.db.queue.is_empty();
        let confirmed = now.is_some();
        let key = |x| pos2(mid + x, r.top() + 20.);
        let shuffle = self
            .sound
            .list
            .as_ref()
            .map(|l| l.shuffle)
            .unwrap_or_else(|| now.as_ref().is_some_and(|n| n.shuffle));
        if icon(ui, key(-86.), Shuffle, "Перемешать", shuffle, confirmed) {
            self.spotify_cmd(Cmd::Shuffle(!shuffle))
        }
        if icon(
            ui,
            key(-45.),
            Prev,
            "Предыдущий",
            false,
            confirmed || !spotify && !self.history.is_empty(),
        ) {
            if spotify {
                self.spotify_cmd(Cmd::Prev)
            } else {
                self.back(ctx)
            }
        }
        if icon(
            ui,
            key(0.),
            if paired {
                Stop
            } else if playing {
                Pause
            } else {
                Play
            },
            if paired {
                "Отменить ожидание"
            } else if playing {
                "Пауза"
            } else {
                "Слушать"
            },
            false,
            can || paired,
        ) {
            self.toggle(ctx)
        }
        if icon(
            ui,
            key(45.),
            Next,
            "Следующий",
            false,
            confirmed || !spotify && can,
        ) {
            if spotify {
                self.spotify_cmd(Cmd::Next)
            } else {
                self.next(ctx)
            }
        }
        let repeat = self
            .sound
            .list
            .as_ref()
            .map(|l| l.repeat)
            .or_else(|| now.as_ref().map(|n| n.repeat.as_str()))
            .unwrap_or("off");
        if spotify {
            if icon(
                ui,
                key(86.),
                if repeat == "track" { One } else { Repeat },
                match repeat {
                    "track" => "Повтор трека",
                    "context" => "Повтор списка",
                    _ => "Включить повтор списка",
                },
                matches!(repeat, "track" | "context"),
                confirmed,
            ) {
                self.spotify_cmd(Cmd::Repeat(match repeat {
                    "track" => "off",
                    "context" => "track",
                    _ => "context",
                }))
            }
        } else if icon(ui, key(86.), Stop, "Стоп", false, self.playing.is_some()) {
            self.playing = None
        }
        let y = r.bottom() - 10.;
        let (elapsed, duration) = self.playing.as_ref().map(|p| p.timing()).unwrap_or((0, 0));
        let mut value = if confirmed {
            self.sound.seek.unwrap_or_else(|| self.sound.pos())
        } else {
            elapsed
        };
        let total = chosen
            .map(|h| h.ms)
            .unwrap_or_else(|| duration.max(track_ms));
        let rail = Rect::from_center_size(pos2(mid, y), vec2(w - 90., 20.));
        let (drag, commit) = slider(
            ui,
            rail,
            if confirmed { "seek" } else { "position" },
            "Позиция",
            &mut value,
            total,
        );
        if drag && confirmed {
            self.sound.seek = Some(value)
        }
        if commit && confirmed {
            self.sound.seek = None;
            self.spotify_cmd(Cmd::Seek(value))
        }
        for (x, align, label) in [
            (rail.left() - 9., Align2::RIGHT_CENTER, timestamp(value)),
            (
                rail.right() + 9.,
                Align2::LEFT_CENTER,
                if total > 0 {
                    timestamp(total)
                } else {
                    if self.playing.is_some() {
                        "Поток"
                    } else {
                        "—"
                    }
                    .into()
                },
            ),
        ] {
            ui.painter()
                .text(pos2(x, y), align, label, FontId::proportional(12.), DIM);
        }
        let end = r.right() - 15.;
        let width = (r.width() * 0.078).clamp(68., 116.);
        let vol = end - 30. - width;
        if icon(
            ui,
            at(vol - 90.),
            Queue,
            "Очередь",
            self.view == View::Queue,
            true,
        ) {
            self.switch(View::Queue)
        }
        let device = now
            .as_ref()
            .map(|n| n.device.as_str())
            .unwrap_or(if self.sound.local {
                "Soloist"
            } else {
                "Spotify Connect"
            });
        if icon(
            ui,
            at(vol - 55.),
            Devices,
            &format!("Звук · {device}"),
            self.sound.dialog || confirmed,
            true,
        ) {
            self.toggle_devices()
        }
        let gain = if spotify {
            now.as_ref().and_then(|n| n.volume)
        } else {
            Some((self.volume * 100.).round() as u8)
        };
        let curved = spotify && self.sound.local && !self.sound.linear;
        let actual = gain.unwrap_or(0);
        let level = self.sound.requested.unwrap_or(actual);
        // Unknown level (no device) isn't a mute confirmation.
        let muted = gain == Some(0);
        let tip = if gain.is_none() {
            "Громкость доступна после подключения"
        } else if level == 0 {
            "Включить звук"
        } else {
            "Выключить звук"
        };
        if icon(
            ui,
            at(vol - 20.),
            if muted { Muted } else { Volume },
            tip,
            muted,
            gain.is_some(),
        ) {
            self.sound.gain = None;
            if level > 0 {
                self.sound.unmute = level;
                self.volume_cmd(0, spotify)
            } else {
                let v = if self.sound.unmute > 0 {
                    self.sound.unmute
                } else {
                    40
                };
                self.volume_cmd(v, spotify)
            }
        }
        let mut v = self
            .sound
            .gain
            .unwrap_or_else(|| display_level(level, curved)) as u64;
        let hint = if gain.is_none() {
            "Устройство не сообщает громкость".into()
        } else if curved {
            format!("Громкость {v} %  ·  Soloist {actual} %")
        } else {
            format!("Громкость {v} %")
        };
        let (drag, commit) = slider(
            ui,
            Rect::from_center_size(at(vol + width / 2.), vec2(width, 24.)),
            "volume",
            &hint,
            &mut v,
            if gain.is_some() { 100 } else { 0 },
        );
        if drag {
            let raw = output_level(v as u8, curved);
            self.sound.gain = (!commit).then_some(v as u8);
            let ready = self
                .sound
                .last_slide
                .is_none_or(|at| at.elapsed() >= Duration::from_millis(40));
            if (commit || !spotify || self.sound.local && ready) && (raw != level || commit) {
                self.sound.last_slide = Some(Instant::now());
                self.volume_cmd(raw, spotify)
            }
        } else if !ui.input(|i| i.pointer.primary_down()) {
            self.sound.gain = None
        }
        if icon(
            ui,
            at(end),
            Screen,
            "Полный экран",
            self.sound.fullscreen,
            true,
        ) || self.sound.fullscreen && ctx.input(|i| i.key_pressed(egui::Key::Escape))
        {
            self.sound.fullscreen = !self.sound.fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.sound.fullscreen));
        }
    }
    pub(super) fn bottom(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("bar")
            .frame(
                egui::Frame::new()
                    .fill(C::from_rgb(30, 32, 45))
                    .inner_margin(egui::Margin::symmetric(15, 7)),
            )
            .show(ctx, |ui| {
                self.strip(ui, ctx);
                if !self.sound.status.is_empty() {
                    ui.horizontal(|ui| {
                        if ui.small_button("Звук").clicked() {
                            self.toggle_devices()
                        }
                        if self.sound.pairing.is_some() {
                            if ui.small_button("Отменить").clicked() {
                                self.sound.cancel_wait()
                            }
                        } else if self.sound.preview.is_some()
                            && !self.sound.working
                            && ui.small_button("Повторить").clicked()
                        {
                            if let Some(h) = self.sound.preview.clone() {
                                self.spotify_cmd(Cmd::Play(h))
                            }
                        }
                        clipped(ui, &self.sound.status, ACC)
                    });
                }
                if !self.error.is_empty() {
                    clipped(ui, &self.error, C::LIGHT_RED)
                }
                if !self.msg.is_empty() {
                    clipped(ui, &self.msg, DIM)
                }
            });
    }
    pub(super) fn can_control(&self) -> bool {
        self.finder.session.as_ref().is_some_and(|s| s.controls)
    }
    pub(super) fn toggle_devices(&mut self) {
        self.sound.dialog = !self.sound.dialog;
        if !self.sound.dialog {
            self.sound.key.zeroize()
        } else if !self.sound.local && self.can_control() {
            self.sound.add(Cmd::Devices)
        }
    }
    fn mode(&mut self, local: bool) {
        if self.sound.local == local {
            return;
        }
        if self.sound.preview.is_none() {
            self.sound.preview = self.sound.now.as_ref().map(|n| n.hit.clone())
        }
        if !local {
            self.sound.key.zeroize()
        }
        self.sound.mode(local);
        if !local && self.can_control() {
            self.sound.add(Cmd::Devices)
        }
    }
    fn device_settings(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.strong("Вывод звука");
            if ui
                .selectable_label(self.sound.local, "На этом ПК · Soloist")
                .clicked()
            {
                self.mode(true)
            }
            if ui
                .selectable_label(!self.sound.local, "Spotify Connect")
                .clicked()
            {
                self.mode(false)
            }
            if !self.sound.local && self.can_control() && ui.button("Обновить список").clicked()
            {
                self.spotify_cmd(Cmd::Devices)
            }
        });
        if self.sound.local {
            let installed = self.sound.path.is_file();
            if installed && self.sound.now.is_some() {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.sound.linear, "Шкала Spotify 1 к 1");
                    hint(
                        ui,
                        "По умолчанию тихая часть шкалы приподнята. Переключение не меняет звук.",
                    );
                });
            }
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.sound.key)
                        .password(true)
                        .hint_text(if installed {
                            "Ключ только при первом входе"
                        } else {
                            "Вставьте личный ключ Soloist"
                        })
                        .desired_width(270.),
                );
                let valid = installed || !self.sound.key.trim().is_empty();
                if ui
                    .add_enabled(
                        valid,
                        primary(if installed {
                            "Запустить Soloist"
                        } else {
                            "Установить и запустить"
                        }),
                    )
                    .clicked()
                {
                    self.start_engine(ctx)
                }
                ui.hyperlink_to(
                    "Получить ключ ↗",
                    "https://developer.spotify.com/dashboard/soloist",
                );
                #[cfg(windows)]
                if ui.button("Выбрать soloist.exe").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Soloist", &["exe"])
                        .pick_file()
                    {
                        self.sound.path = path
                    }
                }
            });
            ui.horizontal(|ui|{
                ui.hyperlink_to("Soloist на сайте Spotify ↗","https://developer.spotify.com/personal/documentation/soloist/reference/downloads-and-updates");
                if installed{clipped(ui,&self.sound.path.to_string_lossy(),DIM)}
                else{hint(ui,"Загрузка с сервера Spotify для Windows x64. Ключ получает только Soloist.")}
            });
            hint(ui,"При первом входе откройте Spotify на этом ПК и выберите Resonara в списке устройств. Используйте только официальный файл.");
        } else if self.can_control() {
            hint(ui,"Без ключа Soloist. Для автоматического выбора оставьте активным плеер на компьютере. Можно указать другой выход вручную.");
            egui::ScrollArea::horizontal()
                .id_salt("outputs")
                .max_height(47.)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(self.sound.device.is_empty(), "Авто · компьютер")
                            .clicked()
                        {
                            self.sound.name.clear();
                            self.sound.device.clear()
                        }
                        for d in &self.sound.devices {
                            if ui
                                .selectable_label(
                                    self.sound.device == d.id,
                                    format!(
                                        "{}{}",
                                        d.name,
                                        if d.active { "  ·  активно" } else { "" }
                                    ),
                                )
                                .clicked()
                            {
                                self.sound.name.clone_from(&d.name);
                                self.sound.device.clone_from(&d.id);
                            }
                        }
                    });
                    ui.add_space(7.);
                });
        } else {
            hint(
                ui,
                "Для Spotify Connect войдите с Premium и разрешите управление воспроизведением.",
            );
            if ui.add(primary("Разрешить управление Spotify")).clicked() {
                self.toggle_devices();
                self.finder.settings = true;
                if let Some(s) = &self.finder.session {
                    self.finder.id = s.id.clone();
                    self.login(ctx)
                }
            }
        }
    }
    pub(super) fn audio_dialog(&mut self, ctx: &egui::Context) {
        if !self.sound.dialog {
            return;
        }
        egui::TopBottomPanel::bottom("devices")
            .frame(panel(SIDE, 12))
            .show(ctx, |ui| {
                let idle = !self.busy
                    && !self.sound.working
                    && (self.sound.pending.is_empty() || self.sound.pairing.is_some());
                ui.add_enabled_ui(idle, |ui| self.device_settings(ui, ctx));
                ui.horizontal(|ui| {
                    if ui.button("Свернуть").clicked() {
                        self.toggle_devices()
                    }
                    if !idle && !self.sound.quiet {
                        ui.spinner();
                    }
                    if let Some(h) = self
                        .sound
                        .preview
                        .clone()
                        .or_else(|| self.sound.now.as_ref().map(|n| n.hit.clone()))
                    {
                        if self.sound.pairing.is_none()
                            && ui
                                .add_enabled(
                                    idle && (!self.sound.local
                                        || (self.sound.path.is_file()
                                            && self.sound.key.is_empty())),
                                    primary("▶ Слушать здесь"),
                                )
                                .clicked()
                        {
                            self.spotify_cmd(Cmd::Play(h.clone()))
                        }
                        clipped(ui, &h.name, ACC)
                    }
                });
            });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn toggle_favorites_without_duplicate_playlists() {
        let mut p = Player::new(None);
        let t = Hit {
            uri: "spotify:track:abcdefghijklmnopqrstuv".into(),
            ..Default::default()
        }
        .track();
        p.like(t.clone());
        assert_eq!(p.db.lists[0].items.as_slice(), std::slice::from_ref(&t));
        p.like(t);
        assert_eq!(p.db.lists.len(), 1);
        assert!(p.db.lists[0].items.is_empty());
    }
}
