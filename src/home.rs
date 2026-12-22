//! Shortcuts and listening history backed by this profile, never demo tracks.
use super::{
    ui::{hint, primary, ACC, DIM, RAISED, SIDE},
    *,
};
use egui::{vec2, Align, Align2, FontId, Layout, Rect, RichText, ScrollArea, Sense, Stroke, Ui};
fn tile(ui: &mut Ui, i: usize, caption: &str, width: f32) -> bool {
    let color = [
        C::from_rgb(219, 85, 61),
        C::from_rgb(63, 121, 182),
        C::from_rgb(196, 134, 46),
        C::from_rgb(61, 139, 110),
    ][i];
    let height = (width * 0.53).clamp(78., 135.);
    let (box_, click) = ui.allocate_exact_size(vec2(width, height + 34.), Sense::click());
    let r = Rect::from_min_size(box_.min, vec2(width, height));
    let p = ui.painter();
    p.rect_filled(
        r,
        11.,
        if click.hovered() {
            color.gamma_multiply(1.18)
        } else {
            color
        },
    );
    let c = r.center();
    let ink = C::from_white_alpha(20);
    let fine = Stroke::new(1., ink);
    let g = p.with_clip_rect(r.shrink(2.));
    for k in 0..10 {
        let t = k as f32;
        let shift = t * height * 0.06;
        match i {
            0 | 2 => {
                let pts = (0..=64)
                    .map(|n| {
                        let x = n as f32 / 64.;
                        r.left_center()
                            + vec2(
                                x * width,
                                (x * 6.3 + 0.115 * t + i as f32).cos() * height * 0.21 + shift
                                    - height * 0.22,
                            )
                    })
                    .collect();
                g.add(egui::Shape::line(pts, fine));
            }
            _ => {
                g.circle_stroke(
                    c + vec2(0.22 * width, -0.15 * height),
                    height * 0.14 + shift,
                    fine,
                );
            }
        }
    }
    let solid = Stroke::new(3., C::WHITE);
    let bar = |x, y, w, h| {
        p.rect_filled(
            Rect::from_center_size(c + vec2(x, y), vec2(w, h)),
            2.,
            C::WHITE,
        );
    };
    match i {
        0 => {
            for sign in [-1., 1.] {
                p.circle_filled(c + vec2(8. * sign, -5.), 10.5, C::WHITE);
            }
            p.add(egui::Shape::convex_polygon(
                vec![
                    c + vec2(-16.7, 0.5),
                    c + vec2(0., -6.),
                    c + vec2(16.7, 0.5),
                    c + vec2(0., 17.),
                ],
                C::WHITE,
                Stroke::NONE,
            ));
        }
        1 => {
            p.circle_stroke(c, 17., solid);
            p.circle_stroke(c, 6., solid);
            p.circle_filled(c, 1.6, C::WHITE);
        }
        2 => {
            for y in [-11., 0., 11.] {
                bar(5., y, 26., 3.5);
                bar(-15., y, 4., 4.);
            }
        }
        _ => {
            bar(0., 0., 32., 4.);
            bar(0., 0., 4., 32.);
        }
    }
    p.with_clip_rect(box_).text(
        r.left_bottom() + vec2(0., 16.),
        Align2::LEFT_CENTER,
        caption,
        FontId::proportional(15.),
        if click.hovered() { ACC } else { C::WHITE },
    );
    click
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}
impl Player {
    pub(super) fn home(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        ScrollArea::vertical().auto_shrink([false,false]).id_salt("home").show(ui, |ui|{
            ui.horizontal(|ui|{
                ui.label(RichText::new("Главная").size(29.).strong());
                ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                    if ui.add_sized([145.,32.],primary("Найти музыку")).clicked(){self.switch(View::Search)}
                });
            });
            ui.add_space(17.);
            ui.horizontal(|ui|{
                ui.spacing_mut().item_spacing.x=14.;
                let w=(ui.available_width()-42.)*0.25;
                for (i,name) in ["Любимые треки","Медиатека","Очередь","Новый плейлист"].iter().enumerate(){
                    if tile(ui,i,name,w){
                        match i{
                            0=>if let Some(idx)=self.favorite().or_else(||self.db.create("Любимые треки").ok()){self.save();self.switch(View::List(idx))},
                            1=>self.switch(View::Collection),
                            2=>self.switch(View::Queue),
                            _=>self.new_playlist(None)
                        }
                    }
                }
            });
            ui.add_space(14.);
            ui.label(RichText::new("Недавно слушали").size(21.).strong());
            ui.add_space(6.);
            if self.db.recent.is_empty(){
                ui::panel(SIDE,20).corner_radius(12.).show(ui,|ui|{
                    ui.set_min_width(ui.available_width());
                    ui.label(RichText::new("Что включить первым?").size(18.));
                    hint(ui,"Найдите песню в Spotify или перетащите аудиофайл в окно. Здесь появится история прослушивания.");
                    ui.add_space(7.);
                    ui.horizontal(|ui|{
                        let linked=self.finder.session.is_some();
                        if ui.button(if linked{"Поиск Spotify"}else{"Подключить Spotify"}).clicked(){
                            self.choose(Catalog::Spotify);self.switch(View::Search);
                            if !linked {self.finder.settings=true}
                        }
                        if ui.button("Настроить звук").clicked(){self.switch(View::Settings)}
                    });
                });
                return;
            }
            for i in 0..self.db.recent.len(){
                let t=&self.db.recent[i];
                let h=Hit::from_track(t).unwrap_or_else(||Hit{name:t.title.clone(),..Default::default()});
                let active=if let Some(n)=&self.sound.now{n.hit.uri==h.uri}else{self.db.paused_at.as_ref().is_some_and(|c|c.src==t.src)};
                let (r,row)=ui.allocate_exact_size(vec2(ui.available_width(),56.),Sense::click());
                if !ui.is_rect_visible(r){continue}
                let p=ui.painter().clone();
                p.rect_filled(r,8.,if row.hovered(){RAISED}else{SIDE});
                let cover=Rect::from_min_size(r.min+vec2(8.,7.),vec2(42.,42.));
                ui.scope_builder(egui::UiBuilder::new().max_rect(cover),|ui|self.art.show(ui,&h,42.));
                let left=r.left_center()+vec2(64.,0.);
                let words=p.with_clip_rect(Rect::from_min_max(r.left_top(),r.right_bottom()-vec2(192.,0.)));
                words.text(left-vec2(0.,9.),Align2::LEFT_CENTER,&t.title,FontId::proportional(15.),if active{ACC}else{C::WHITE});
                words.text(left+vec2(0.,10.),Align2::LEFT_CENTER,if t.artist.is_empty(){t.label()}else{&t.artist},FontId::proportional(13.),DIM);
                p.text(r.right_center()-vec2(178.,0.),Align2::LEFT_CENTER,t.label(),FontId::proportional(13.),DIM);
                p.text(r.right_center()-vec2(56.,0.),Align2::RIGHT_CENTER,if t.ms==0{"—".into()}else{controls::timestamp(t.ms)},FontId::proportional(13.),DIM);
                p.text(r.right_center()-vec2(24.,0.),Align2::CENTER_CENTER,"▶",FontId::proportional(16.),if active||row.hovered(){ACC}else{DIM});
                if row.on_hover_cursor(egui::CursorIcon::PointingHand).clicked(){self.play(t.clone(),ctx)}
            }
        });
    }
    pub(super) fn queue_preview(&mut self, ui: &mut Ui) {
        let Some(l) = &self.sound.list else { return };
        ui.add_space(10.);
        ui.separator();
        ui.label(
            RichText::new(format!("{}   ·   Spotify", l.source.name))
                .size(19.)
                .strong(),
        );
        ui::clipped(
            ui,
            &format!("Сейчас    {}   ·   {}", l.current().name, l.current().by),
            ACC,
        );
        if l.repeat == "track" {
            hint(
                ui,
                "Включён повтор одной песни. Стрелка переключит на следующую.",
            )
        } else if l.repeat == "context" {
            hint(ui, "После последнего трека список начнётся сначала.")
        } else if l.upcoming().next().is_none() {
            hint(ui, "Это последний трек списка.")
        }
        let mut selected = None;
        let limit = if self.db.queue.is_empty() {
            ui.available_height()
        } else {
            ui.available_height() * 0.5
        };
        ScrollArea::vertical()
            .id_salt("next_spotify")
            .max_height(limit)
            .show(ui, |ui| {
                for (i, h) in l.upcoming().enumerate() {
                    let title = format!("▶     {}    ·    {}", h.name, h.by);
                    if ui
                        .add_sized(
                            [ui.available_width(), 33.],
                            egui::Button::new(title).truncate(),
                        )
                        .clicked()
                    {
                        selected = Some(i)
                    }
                }
            });
        if let Some(i) = selected {
            let mut l = l.clone();
            for _ in 0..=i {
                l.advance(false, false);
            }
            let h = self.sound.stage(l);
            self.spotify_cmd(Cmd::Play(h));
        }
    }
}
