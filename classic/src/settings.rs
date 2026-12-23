//! Persistent preferences live here. The bar only switches the current output.
use super::{
    ui::{clipped, hint, panel, primary, ACC, DIM, RAISED, SIDE},
    *,
};
use egui::{vec2, Align2, FontId, Rect, RichText, ScrollArea, Sense, Stroke, Ui};
use zeroize::Zeroize;

// Adapted from Spotifast's device picker and DeviceHistory. No keys or IPs are stored.
fn category(kind: &str) -> &'static str {
    match kind.to_ascii_lowercase().as_str() {
        "computer" => "Компьютер",
        "smartphone" => "Телефон",
        "tablet" => "Планшет",
        "tv" | "cast_video" | "castvideo" => "Телевизор",
        "game_console" => "Консоль",
        "smartwatch" => "Часы",
        "automobile" => "Автомобиль",
        _ => "Аудиоустройство",
    }
}
fn output_row(ui: &mut Ui, name: &str, caption: &str, kind: &str, selected: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 54.), Sense::click());
    let p = ui.painter();
    if response.hovered() || selected {
        p.rect_filled(rect, 8., RAISED);
    }
    let center = rect.left_center() + vec2(24., 0.);
    let ink = if selected { ACC } else { DIM };
    let phone = matches!(kind, "Телефон" | "Планшет");
    let s = if phone {
        vec2(12., 20.)
    } else {
        vec2(21., 14.)
    };
    p.rect_stroke(
        Rect::from_center_size(center, s),
        2.,
        Stroke::new(1.6, ink),
        egui::StrokeKind::Inside,
    );
    if phone {
        p.circle_filled(center + vec2(0., 6.), 1.2, ink);
    } else {
        p.line_segment(
            [center + vec2(-8., 10.), center + vec2(8., 10.)],
            Stroke::new(1.6, ink),
        );
    }
    let clipped = p.with_clip_rect(rect.shrink2(vec2(35., 0.)));
    for (text, dy, sz, col) in [
        (name, -10., 15., if selected { ACC } else { C::WHITE }),
        (caption, 10., 13., DIM),
    ] {
        clipped.text(
            center + vec2(24., dy),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(sz),
            col,
        );
    }
    if selected {
        p.circle_filled(rect.right_center() - vec2(17., 0.), 4., ACC);
    }
    response.clicked()
}
impl Player {
    fn refresh_devices(&mut self) {
        if self.can_control() && !self.sound.pending.iter().any(|c| matches!(c, Cmd::Devices)) {
            self.sound.add(Cmd::Devices)
        }
    }
    pub(super) fn toggle_devices(&mut self) {
        self.sound.dialog = !self.sound.dialog;
        if self.sound.dialog {
            self.refresh_devices()
        }
    }
    fn select_output(&mut self, local: bool, id: &str, name: &str) {
        let playing = self.sound.now.as_ref().is_some_and(|n| n.running);
        self.sound.resume_position = self
            .sound
            .now
            .as_ref()
            .filter(|_| self.sound.preview.is_none())
            .map(|n| (n.hit.uri.clone(), self.sound.pos()));
        let h = self
            .sound
            .preview
            .clone()
            .or_else(|| self.sound.now.as_ref().map(|n| n.hit.clone()));
        let plan = self
            .sound
            .staged
            .clone()
            .or_else(|| self.sound.list.clone());
        let retry = self.sound.preview.is_some();
        if !local {
            self.sound.key.zeroize()
        }
        self.sound.mode(local);
        self.sound.now = None;
        self.sound.list = None;
        self.sound.native = None;
        self.sound.cancel_wait();
        self.sound.name = name.into();
        self.sound.device = id.into();
        self.sound.staged = plan;
        self.sound.preview = h.clone();
        self.sound.dialog = false;
        if !id.is_empty() {
            self.db
                .recent_outputs
                .insert(0, install::hash(id.as_bytes()));
            self.db.recent_outputs.truncate(32);
            self.save();
        }
        if local && !self.sound.path.is_file() {
            self.switch(View::Settings);
            return;
        }
        if let Some(h) = h.filter(|_| playing || retry) {
            self.spotify_cmd(Cmd::Play(h))
        }
    }
    fn outputs(&mut self, ui: &mut Ui) {
        let idle = !self.sound.working;
        let local = self.sound.local;
        let ready = self.sound.path.is_file();
        let here = if local && self.sound.now.is_some() {
            "Воспроизведение здесь"
        } else if ready {
            "Этот компьютер · Soloist"
        } else {
            "Настроить на этом компьютере"
        };
        if output_row(ui, "Resonara", here, "Компьютер", local) && idle {
            if !local || !ready {
                self.select_output(true, "", "")
            } else {
                self.sound.dialog = false
            }
        }
        if !self.can_control() {
            hint(ui, "Для списка устройств разрешите управление Spotify.");
            return;
        }
        let recent = &self.db.recent_outputs;
        let mut devices: Vec<_> = self
            .sound
            .devices
            .iter()
            .filter(|d| !(d.name == "Resonara" && ready))
            .collect();
        devices.sort_by_cached_key(|d| {
            let id = install::hash(d.id.as_bytes());
            (
                !d.active,
                std::cmp::Reverse(recent.iter().filter(|k| **k == id).count()),
                recent.iter().position(|k| k == &id).unwrap_or(usize::MAX),
            )
        });
        let mut choice = None;
        for d in devices {
            let selected =
                !local && (self.sound.device == d.id || self.sound.device.is_empty() && d.active);
            let kind = category(&d.kind);
            let text = if d.active {
                format!("{kind}  ·  активно")
            } else {
                kind.into()
            };
            if output_row(ui, &d.name, &text, kind, selected) && idle {
                if selected && d.active && self.sound.now.is_some() {
                    self.sound.dialog = false
                } else {
                    choice = Some((d.id.clone(), d.name.clone()))
                }
            }
        }
        if let Some((id, name)) = choice {
            self.select_output(false, &id, &name)
        }
    }
    pub(super) fn audio_dialog(&mut self, ctx: &egui::Context) {
        if !self.sound.dialog {
            return;
        }
        let bounds = ctx.screen_rect();
        let pop = egui::Area::new("device_picker".into())
            .order(egui::Order::Foreground)
            .movable(false)
            .pivot(Align2::RIGHT_BOTTOM)
            .fixed_pos(bounds.right_bottom() - vec2(15., 84.))
            .show(ctx, |ui| {
                panel(SIDE, 14)
                    .stroke(Stroke::new(1., C::from_gray(66)))
                    .corner_radius(14.)
                    .show(ui, |ui| {
                        ui.set_width(310.);
                        ui.horizontal(|ui| {
                            ui.strong("Подключиться к устройству");
                            if ui.small_button("Обновить").clicked() {
                                self.refresh_devices()
                            }
                        });
                        ui.separator();
                        ScrollArea::vertical()
                            .max_height(270.)
                            .show(ui, |ui| self.outputs(ui));
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button("Настройки звука").clicked() {
                                self.switch(View::Settings)
                            }
                            if ui.button("Закрыть").clicked() {
                                self.sound.dialog = false
                            }
                        });
                    });
            });
        if pop.response.clicked_elsewhere()
            && ctx.input(|i| {
                i.pointer
                    .interact_pos()
                    .is_some_and(|pos| pos.y < bounds.bottom() - 84.)
            })
            || ctx.input(|i| i.key_pressed(egui::Key::Escape))
        {
            self.sound.dialog = false
        }
    }
    pub(super) fn settings_page(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        ScrollArea::vertical().id_salt("prefs").auto_shrink([false,false]).show(ui,|ui|{
            ui.heading(RichText::new("Настройки").size(27.).strong());ui.add_space(8.);
            ui.label(RichText::new("Воспроизведение").size(19.).strong());
            panel(SIDE,16).corner_radius(12.).show(ui,|ui|{
                ui.set_min_width(ui.available_width());
                hint(ui,"При открытии Resonara");
                ui.horizontal(|ui|{
                    for (local,label) in [(true,"Этот компьютер · Soloist"),(false,"Spotify Connect")]{
                        if ui.selectable_label(self.db.prefer_connect!=local,label).clicked()&&!self.sound.working{
                            self.db.prefer_connect = !local;
                            if self.sound.local!=local{self.select_output(local,"","")}
                            self.save();
                            if !local{self.refresh_devices()}
                        }
                    }
                });
                if self.db.prefer_connect{hint(ui,"Управление активным компьютером. Другой выход можно выбрать у динамика.")}
                else{hint(ui,"Soloist запускается при первом нажатии ▶ и использует сохранённый вход.")}
                ui.add_space(4.);
                ui.horizontal_wrapped(|ui|{
                    ui.label("Шкала громкости Soloist");
                    let mut linear=self.sound.linear;
                    ui.selectable_value(&mut linear,false,"Мягкая");
                    ui.selectable_value(&mut linear,true,"Как в Spotify");
                    if linear!=self.sound.linear{self.sound.linear=linear;self.db.linear=linear;self.save()}
                });
                hint(ui,"Мягкая шкала приподнимает тихие уровни. Максимум и отключение звука одинаковые.");
            });
            ui.add_space(6.);ui.label(RichText::new("Soloist на этом ПК").size(19.).strong());
            panel(SIDE,16).corner_radius(12.).show(ui,|ui|{
                ui.set_min_width(ui.available_width());
                let installed=self.sound.path.is_file();
                let restore = !installed && soloist::configured_before();
                if installed{
                    clipped(ui,&self.sound.path.to_string_lossy(),DIM);
                    ui.label(RichText::new("Если уже вводили ключ, оставьте поле пустым.").color(ACC));
                }else if restore {hint(ui,"Файл Soloist перемещён. Укажите новый путь или скачайте его заново. Если вход сохранён, ключ можно оставить пустым.")}
                else{hint(ui,"Вставьте личный ключ. Плеер скачает официальный файл Windows x64 с сервера Spotify.")}
                ui.horizontal_wrapped(|ui|{
                    ui.add(egui::TextEdit::singleline(&mut self.sound.key).password(true).hint_text("Ключ Soloist").desired_width(235.));
                    let idle=!self.sound.working&&!self.busy;
                    if ui.add_enabled(idle&&(installed||restore||!self.sound.key.trim().is_empty()),primary(if installed{"Запустить Soloist"}else{"Установить и запустить"})).clicked(){
                        if !self.sound.local{self.sound.mode(true)}
                        self.db.prefer_connect=false;self.save();self.start_engine(ctx)
                    }
                    ui.hyperlink_to("Получить ключ ↗","https://developer.spotify.com/dashboard/soloist");
                });
                ui.horizontal_wrapped(|ui|{
                    #[cfg(windows)]
                    if ui.button("Выбрать soloist.exe").clicked()&&!self.sound.working{
                        if let Some(p)=rfd::FileDialog::new().add_filter("Soloist",&["exe"]).pick_file(){self.sound.path=p}
                    }
                    ui.hyperlink_to("Сайт Spotify ↗","https://developer.spotify.com/personal/documentation/soloist/reference/downloads-and-updates");
                });
                hint(ui,"Ключ получает выбранный файл. Используйте только официальный Soloist. При первом входе выберите Resonara в устройствах Spotify.");
            });
            ui.add_space(6.);
            ui.horizontal(|ui|{ui.label(RichText::new("Устройства").size(19.).strong());if ui.button("Обновить список").clicked(){self.refresh_devices()}});
            self.outputs(ui);
            ui.separator();
            ui.horizontal_wrapped(|ui|{
                if ui.button(if self.finder.session.is_some(){"Аккаунт Spotify"}else{"Подключить Spotify"}).clicked(){self.finder.settings=true}
                if ui.button("Обновления").clicked(){self.updater.open=true}
                hint(ui,concat!("Resonara  ",env!("CARGO_PKG_VERSION")));
            });
        });
    }
}
