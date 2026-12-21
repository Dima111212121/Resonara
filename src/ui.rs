use super::*;
use egui::{
    vec2, Align, Button, Frame, Label, Layout, Margin, RichText as T, ScrollArea, TextEdit, Ui,
};
pub const BASE: C = C::from_rgb(20, 21, 28);
pub const SIDE: C = C::from_rgb(26, 28, 37);
pub const RAISED: C = C::from_rgb(38, 41, 54);
const ACC: C = C::from_rgb(155, 232, 204);
const DIM: C = C::from_rgb(160, 166, 187);
const GREY: C = C::from_rgb(141, 146, 161);
fn primary(s: &str) -> Button<'_> {
    Button::new(T::new(s).strong().color(BASE))
        .fill(ACC)
        .corner_radius(8.)
}
fn nav(ui: &mut Ui, text: &str, active: bool) -> bool {
    let col = if active {
        ACC
    } else {
        C::from_rgb(212, 215, 228)
    };
    ui.add_sized(
        [ui.available_width(), 35.],
        Button::new(T::new(text).color(col))
            .truncate()
            .fill(if active { RAISED } else { C::TRANSPARENT })
            .stroke(egui::Stroke::NONE),
    )
    .clicked()
}
fn hint(ui: &mut Ui, s: &str) {
    ui.label(T::new(s).size(13.).color(DIM));
}
fn clipped(ui: &mut Ui, text: &str, c: C) {
    ui.add(Label::new(T::new(text).color(c)).truncate())
        .on_hover_text(text);
}
fn panel(col: C, margin: i8) -> Frame {
    Frame::new().fill(col).inner_margin(Margin::same(margin))
}
fn header(ui: &mut Ui, t: &str) {
    ui.add(Label::new(T::new(t).size(27.).strong()).truncate());
}
fn mark(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(29., 30.), egui::Sense::hover());
    for (i, h) in [7., 16., 27., 19., 10.].iter().enumerate() {
        let center = r.left_center() + vec2(i as f32 * 5.4 + 3., 0.);
        ui.painter()
            .rect_filled(egui::Rect::from_center_size(center, vec2(3.5, *h)), 2., ACC);
    }
}
impl Player {
    pub(super) fn sidebar(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("nav")
            .resizable(false)
            .exact_width(207.)
            .frame(panel(SIDE, 14))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    mark(ui);
                    ui.label(T::new("Resonara").strong().size(23.));
                });
                ui.add_space(18.);
                for (v, name) in [
                    (View::Search, "Поиск".to_string()),
                    (View::Collection, "Медиатека".into()),
                    (View::Queue, format!("Очередь   {}", self.db.queue.len())),
                    (View::Remote, "Пульт Windows".into()),
                ] {
                    if nav(ui, &name, v == self.view) {
                        self.switch(v);
                        if v == View::Remote {
                            self.remote.command(Command::Refresh, ctx.clone())
                        }
                    }
                }
                if nav(ui, &self.updater.label(), self.updater.open) {
                    self.updater.open = true;
                }
                ui.add_space(6.);
                ui.horizontal(|ui| {
                    #[cfg(windows)]
                    if ui.button("+ Файлы").clicked() {
                        if let Some(paths) = rfd::FileDialog::new()
                            .add_filter("Музыка", &["mp3", "flac", "wav", "ogg", "m4a", "aac"])
                            .pick_files()
                        {
                            for p in paths {
                                self.add_file(p)
                            }
                            self.save();
                        }
                    }
                    if ui.button("+ Ссылка").clicked() {
                        self.show_link = true;
                        self.msg.clear()
                    }
                });
                ui.add_space(10.);
                ui.separator();
                ui.horizontal(|ui| {
                    hint(ui, "ПЛЕЙЛИСТЫ");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("+").on_hover_text("Новый плейлист").clicked() {
                            self.new_playlist(None)
                        }
                    });
                });
                ScrollArea::vertical().id_salt("lists").show(ui, |ui| {
                    if self.db.lists.is_empty() && nav(ui, "Создать плейлист", false)
                    {
                        self.new_playlist(None)
                    }
                    for i in 0..self.db.lists.len() {
                        if nav(ui, &self.db.lists[i].name, self.view == View::List(i)) {
                            self.switch(View::List(i))
                        }
                    }
                });
            });
    }
    fn new_playlist(&mut self, t: Option<Track>) {
        self.add_to_new = t;
        self.new_name.clear();
        self.show_new = true
    }
    pub(super) fn bottom(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("bar")
            .frame(panel(SIDE, 15))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let w = ui.available_width();
                    ui.allocate_ui_with_layout(
                        vec2(w * 0.33, 51.),
                        Layout::top_down(Align::Min),
                        |ui| {
                            if let Some(t) = &self.db.paused_at {
                                clipped(ui, &t.title, C::WHITE);
                                let label = match &self.playing {
                                    Some(p) if p.sink.is_paused() => "Пауза",
                                    Some(p) if p.sink.empty() => "Загрузка…",
                                    Some(_) => "Играет",
                                    None => "Остановлено",
                                };
                                clipped(ui, &format!("{}   ·   {}", t.label(), label), ACC);
                            } else {
                                clipped(ui, "Выберите трек", C::WHITE);
                                hint(ui, "Пробел для паузы")
                            }
                        },
                    );
                    if ui
                        .add_enabled(!self.history.is_empty(), Button::new("Назад"))
                        .clicked()
                    {
                        self.back(ctx)
                    }
                    let txt = if self.playing.as_ref().is_some_and(|p| !p.sink.is_paused()) {
                        "Пауза"
                    } else {
                        "Играть"
                    };
                    if ui
                        .add_enabled(
                            self.db.paused_at.is_some() || !self.db.queue.is_empty(),
                            primary(txt),
                        )
                        .clicked()
                    {
                        self.toggle(ctx)
                    }
                    if ui
                        .add_enabled(
                            self.db.paused_at.is_some() || !self.db.queue.is_empty(),
                            Button::new("Далее"),
                        )
                        .clicked()
                    {
                        self.next(ctx)
                    }
                    if ui
                        .add_enabled(self.playing.is_some(), Button::new("Стоп"))
                        .clicked()
                    {
                        self.playing = None
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().slider_width = 95.;
                        if ui
                            .add(egui::Slider::new(&mut self.volume, 0.0..=1.0).show_value(false))
                            .on_hover_text("Громкость плеера")
                            .changed()
                        {
                            if let Some(p) = &self.playing {
                                p.sink.set_volume(self.volume)
                            }
                        }
                        hint(ui, &format!("{} %", (self.volume * 100.).round()))
                    });
                });
                if !self.error.is_empty() {
                    clipped(ui, &self.error, C::LIGHT_RED)
                }
                if !self.msg.is_empty() {
                    clipped(ui, &self.msg, DIM)
                }
            });
    }
    pub(super) fn web_search(&self, ctx: &egui::Context, n: usize) {
        let q = self.query.trim();
        if !q.is_empty() {
            ctx.open_url(egui::OpenUrl::new_tab(lookup(LOOKUP[n].1, q)))
        }
    }
    fn search_box(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let linked = self.finder.session.is_some();
        let spotify = self.finder.source == Catalog::Spotify;
        ui.horizontal(|ui| {
            let r = ui.add_sized(
                [ui.available_width() - 145., 38.],
                TextEdit::singleline(&mut self.query)
                    .char_limit(200)
                    .hint_text("Исполнитель или название трека")
                    .margin(Margin::same(9)),
            );
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let label = if spotify && !linked {
                "В Spotify ↗"
            } else {
                "Найти"
            };
            if ui
                .add_enabled(!self.busy && !self.query.trim().is_empty(), primary(label))
                .clicked()
                || enter
            {
                self.search(ctx)
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(!self.busy, |ui| {
                if ui.selectable_label(spotify, "Spotify").clicked() && !spotify {
                    self.choose(Catalog::Spotify)
                }
                for i in [1, 2] {
                    if ui
                        .add_enabled(
                            !self.query.trim().is_empty(),
                            Button::new(format!("{} ↗", LOOKUP[i].0)),
                        )
                        .on_hover_text("Искать тот же запрос на сайте сервиса")
                        .clicked()
                    {
                        self.web_search(ctx, i)
                    }
                }
                ui.menu_button("Ещё", |ui| {
                    for (src, label) in [
                        (Catalog::Local, "Моя медиатека"),
                        (Catalog::Audius, "Audius · слушать"),
                        (Catalog::Apple, "iTunes · каталог"),
                    ] {
                        if ui
                            .selectable_label(src == self.finder.source, label)
                            .clicked()
                        {
                            self.choose(src);
                            ui.close_menu();
                            self.search(ctx)
                        }
                    }
                    ui.separator();
                    hint(ui, "Искать в браузере");
                    for (i, (name, _)) in LOOKUP.iter().enumerate().skip(3) {
                        if ui
                            .add_enabled(!self.query.trim().is_empty(), Button::new(*name))
                            .clicked()
                        {
                            self.web_search(ctx, i);
                            ui.close_menu()
                        }
                    }
                });
            });
            if ui
                .button(if linked {
                    "Аккаунт"
                } else {
                    "Подключить Spotify"
                })
                .clicked()
            {
                self.finder.settings = true
            }
        });
        ui.horizontal_wrapped(|ui|{
        if self.busy{ui.spinner();}
        hint(ui,match self.finder.source{
            Catalog::Spotify if linked=>"Каталог Spotify   ·   Нажмите ↗, чтобы открыть трек в Spotify.",
            Catalog::Spotify=>"Поиск по умолчанию — Spotify. Для результатов в этом окне подключите аккаунт.",
            Catalog::Apple=>"Каталог iTunes   ·   Украина",
            Catalog::Audius=>"Audius   ·   Открытые треки для воспроизведения здесь",
            Catalog::Local=>"Моя медиатека   ·   Поиск на этом ПК"
        });
        if self.finder.source==Catalog::Local{ui.checkbox(&mut self.only_playable,"Только доступные");}
        if spotify&&linked&&self.finder.more && !self.busy && self.query.trim()==self.finder.submitted&&ui.button("Ещё 10").clicked(){self.spotify_page(ctx,self.finder.offset+10)}
    });
    }
    fn spotify_dialog(&mut self, ctx: &egui::Context) {
        if !self.finder.settings {
            return;
        }
        egui::Window::new("Spotify  /  Поиск").collapsible(false).resizable(false).show(ctx,|ui|{
      ui.set_width(455.);
      if let Some(session)=&self.finder.session{
         ui.label("Аккаунт подключён к каталогу Spotify.");
         hint(ui,&format!("Client ID   {}…",&session.id[..6]));
         hint(ui,"Результаты открываются в Spotify. При отключении вход будет удалён на этом компьютере.");
         if ui.add_enabled(!self.busy,Button::new("Отключить")).clicked(){
            if spotify::Session::disconnect(){self.finder.session=None;self.choose(Catalog::Spotify);self.msg="Spotify отключён.".into()}
            else{self.msg="Не удалось удалить данные входа Windows.".into()}
         }
      }else{
         let configured=spotify::valid_id(self.finder.id.trim());
         if configured {ui.label("Resonara готова к входу. Подтвердите подключение в браузере.");}
         egui::CollapsingHeader::new("Настроить Client ID").default_open(!configured).show(ui,|ui|{
            ui.label("1. Откройте приложение в Spotify Dashboard или создайте его.");
            ui.hyperlink_to("Открыть Spotify Dashboard ↗","https://developer.spotify.com/dashboard");
            ui.label("2. Укажите этот Redirect URI и сохраните настройки.");
            ui.horizontal(|ui|{ui.monospace(spotify::REDIRECT);if ui.button("Копировать").clicked(){ctx.copy_text(spotify::REDIRECT.into())}});
            ui.label("3. Введите публичный Client ID приложения.");
            ui.add(TextEdit::singleline(&mut self.finder.id).hint_text("Client ID").desired_width(435.).char_limit(64));
         });
         hint(ui,"Не вводите Client Secret или пароль. Разрешение на поиск выдаётся на сайте Spotify. Данные входа сохраняются в диспетчере учётных данных Windows.");
         if let Some(flag)=&self.finder.cancel{
             ui.horizontal(|ui|{
               ui.spinner();ui.label("Ожидаю входа в браузере");
               if ui.button("Отменить").clicked(){flag.store(true,std::sync::atomic::Ordering::Relaxed)}
             });
         }else if ui.add_enabled(!self.busy,primary("Войти через Spotify")).clicked(){self.login(ctx)}
      }
      if !self.msg.is_empty(){hint(ui,&self.msg)}
      if ui.button("Закрыть").clicked(){self.finder.settings=false}
    });
    }

    pub(super) fn content(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().frame(panel(BASE,21)).show(ctx,|ui|{
    if self.view==View::Remote{self.sessions(ui,ctx);return}
    let title=match self.view{View::Search=>"Поиск музыки",View::Collection=>"Медиатека",View::List(n)=>&self.db.lists[n].name,View::Queue=>"Следующие треки",_=>""};
    header(ui,title);ui.add_space(5.);
    if self.view==View::Search{
        self.search_box(ui,ctx);
    }else{
        ui.horizontal(|ui|{
           if self.view!=View::Queue{
             ui.add_sized([200.,32.],TextEdit::singleline(&mut self.filter).hint_text("Фильтр"));
             ui.checkbox(&mut self.only_playable,"Только доступные");
           }
           let selection=self.select();
           if ui.add_enabled(!selection.is_empty(),primary(if self.view==View::Queue{"Начать очередь"}else{"Слушать"})).on_hover_text("Играть доступные треки по порядку. Заменяет очередь.").clicked(){
              let skipped=self.items().iter().filter(|t|t.matches(&self.filter)).count()-selection.len();
              self.db.queue=selection;self.next(ctx);
              if skipped>0&&self.msg.is_empty(){self.msg=format!("Пропущено недоступных версий: {skipped}")}
           }
           if self.view==View::Queue{
              if ui.button("Очистить").clicked(){self.db.queue.clear();self.save()}
           }else if matches!(self.view,View::List(_))&&ui.button("Удалить список").clicked(){self.delete_list=true}
        });
    }
    ui.add_space(5.);ui.separator();
    let visible:Vec<usize>=self.items().iter().enumerate().filter(|(_,t)|(!self.only_playable||self.available(t)||self.view==View::Queue||(self.view==View::Search&&self.finder.source!=Catalog::Local))&&t.matches(&self.filter)).map(|(i,_)|i).collect();
    if visible.is_empty()&&!self.busy{
       ui.add_space(22.);
       ui.vertical_centered(|ui|{
        if self.view==View::Search && self.results.is_empty() && self.finder.submitted.is_empty(){
          ui.label(T::new("Что послушаем?").size(21.));ui.add_space(4.);
          hint(ui,"Выберите пример для поиска или перетащите свою музыку в окно.");
          ui.add_space(8.);
          ui.horizontal(|ui|{
            ui.add_space((ui.available_width()*0.5-165.).max(0.));
            for s in ["lofi","Linkin Park In the End","Daft Punk"]{
             if ui.button(s).clicked(){self.query=s.into();self.search(ctx)}
            }
          });
        }else if self.view==View::Search&&self.results.is_empty(){hint(ui,&self.msg)}
        else if !self.items().is_empty(){hint(ui,"Нет совпадений. Измените фильтр.")}
        else{hint(ui,match self.view{View::Collection=>"Перетащите музыку сюда или добавьте ссылку.",View::Queue=>"Нажмите «В очередь» рядом с нужным треком.",_=>"Добавляйте треки через меню «+» в любой строке."})}
       });return
    }
    let mut action=None;let mut new=None;
    ScrollArea::vertical().id_salt(("tracks",self.view_id())).auto_shrink([false,false]).show_rows(ui,53.,visible.len(),|ui,range|{
      for vi in range{
        let i=visible[vi];let t=&self.items()[i];let active=self.available(t);
        let selected=self.db.paused_at.as_ref().is_some_and(|cur|cur.src==t.src);
        let shade=if selected{C::from_rgb(32,57,55)}else if vi%2==0{SIDE}else{BASE};
        ui.push_id(i,|ui|{
          Frame::new().fill(shade).inner_margin(Margin::symmetric(8,4)).corner_radius(8.).show(ui,|ui|{
           let w=ui.available_width();ui.set_min_width(w);ui.set_min_height(45.);
           ui.horizontal(|ui|{
             ui.set_height(45.);
             let error=self.failed.iter().find(|(s,_)|s==&t.src);
             let tip=if let Some((_,e))=error{e.as_str()}else if active{"Воспроизвести в Resonara"}else{"Сервис не подключён для прямого воспроизведения. Открыть на сайте."};
             let play=if active{"▶"}else if t.playable(){"↻"}else{"↗"};
             if ui.add_sized([36.,32.],Button::new(T::new(play).color(if active{ACC}else{GREY}))).on_hover_text(tip).clicked(){action=Some((if t.playable(){Action::Play}else{Action::Open},i))}
             let name_width=w-if self.view==View::Queue{341.}else{339.};
             ui.allocate_ui_with_layout(vec2(name_width.max(80.),43.),Layout::top_down(Align::Min),|ui|{
                ui.spacing_mut().item_spacing.y=2.;
                clipped(ui,&t.title,if active{C::WHITE}else{GREY});
                clipped(ui,if t.artist.is_empty(){"Локальный файл"}else{&t.artist},if active{DIM}else{GREY});
             });
             ui.add_sized([105.,30.],Label::new(T::new(t.label()).size(13.).color(if active{ACC}else{GREY})).truncate()).on_hover_text(tip);
             ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
               ui.menu_button(" + ",|ui|{
                   if ui.button("Сохранить в медиатеку").clicked(){action=Some((Action::Library,i));ui.close_menu()}
                   if ui.button("Новый плейлист").clicked(){new=Some(t.clone());ui.close_menu()}
                   for (n,l) in self.db.lists.iter().enumerate(){if ui.button(format!("В «{}»",l.name)).clicked(){action=Some((Action::Add(n),i));ui.close_menu()}}
                   if !active&&self.finder.source!=Catalog::Spotify&&ui.button("Найти другие версии").clicked(){action=Some((Action::Find,i));ui.close_menu()}
                   if matches!(self.view,View::List(_)|View::Queue){
                     for (name,a) in [("Выше",Action::Up),("Ниже",Action::Down)]{if ui.button(name).clicked(){action=Some((a,i));ui.close_menu()}}
                   }
                   if self.view!=View::Search&&ui.button("Убрать из списка").clicked(){action=Some((Action::Remove,i));ui.close_menu()}
               });
               if self.view==View::Queue{
                 for (text,a) in [("×",Action::Remove),("↓",Action::Down),("↑",Action::Up)]{if ui.button(text).clicked(){action=Some((a,i))}}
               }else if active{
                  if ui.button("В очередь").clicked(){action=Some((Action::Enqueue,i))}
               }else{ui.label(T::new(if t.playable(){"Ошибка"}else{"На сайте"}).color(GREY).size(13.)).on_hover_text(tip);}
             });
           });
          });
        });
      }
    });
    if let Some((a,i))=action{self.do_action(a,i,ctx)}
    if let Some(t)=new{self.new_playlist(Some(t))}
  });
    }
    fn view_id(&self) -> usize {
        match self.view {
            View::Search => 0,
            View::Queue => 1,
            View::Collection => 2,
            View::Remote => 3,
            View::List(i) => 4 + i,
        }
    }
    fn sessions(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        header(ui, "Пульт Windows");
        hint(
            ui,
            "Звук воспроизводит открытое приложение. Доступные кнопки зависят от него.",
        );
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!self.remote.busy, primary("Обновить"))
                .clicked()
            {
                self.remote.command(Command::Refresh, ctx.clone())
            }
            if self.remote.busy {
                ui.spinner();
            }
        });
        hint(ui, &self.remote.msg);
        ui.separator();
        let mut cmd = None;
        ScrollArea::vertical().show(ui, |ui| {
            for (i, s) in self.remote.items.iter().enumerate() {
                panel(SIDE, 13).corner_radius(8.).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    clipped(ui, &s.name, DIM);
                    clipped(ui, &format!("{}   {}", s.artist, s.title), C::WHITE);
                    ui.horizontal(|ui| {
                        for (label, ok, c) in [
                            ("Назад", s.prev, Command::Prev(i)),
                            (
                                if s.playing {
                                    "Пауза"
                                } else {
                                    "Играть"
                                },
                                s.toggle,
                                Command::Toggle(i),
                            ),
                            ("Далее", s.next, Command::Next(i)),
                        ] {
                            if ui
                                .add_enabled(ok && !self.remote.busy, Button::new(label))
                                .clicked()
                            {
                                cmd = Some(c)
                            }
                        }
                    });
                });
            }
        });
        if let Some(c) = cmd {
            if let Some(p) = &self.playing {
                p.sink.pause()
            }
            self.remote.command(c, ctx.clone())
        }
    }
    pub(super) fn dialogs(&mut self, ctx: &egui::Context) {
        self.spotify_dialog(ctx);
        if self.show_link {
            egui::Window::new("Добавить ссылку").collapsible(false).resizable(false).show(ctx,|ui|{
       ui.set_width(435.);hint(ui,"Публичный HTTPS-адрес аудиофайла, трека Audius или страницы сервиса. Ссылка хранится на этом ПК в открытом виде. Не добавляйте ключи и приватные ссылки.");
       ui.add(TextEdit::singleline(&mut self.add_link).desired_width(425.).hint_text("https://…"));
       ui.add(TextEdit::singleline(&mut self.add_name).desired_width(425.).hint_text("Исполнитель и название (для поиска)"));
       if !self.msg.is_empty(){hint(ui,&self.msg)}
       ui.horizontal(|ui|{
        if ui.add_enabled(!self.busy,primary("Добавить")).clicked(){self.add_link(ctx)}
        if ui.button("Отмена").clicked(){self.show_link=false}
       });
     });
        }
        if self.show_new {
            egui::Window::new("Новый плейлист")
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    let r = ui.add(
                        TextEdit::singleline(&mut self.new_name)
                            .desired_width(290.)
                            .char_limit(65)
                            .hint_text("Название плейлиста"),
                    );
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.horizontal(|ui| {
                        if ui.add(primary("Создать")).clicked() || enter {
                            match self.db.create(&self.new_name) {
                                Ok(i) => {
                                    if let Some(t) = self.add_to_new.take() {
                                        self.db.lists[i].add(t)
                                    }
                                    self.switch(View::List(i));
                                    self.save();
                                    self.show_new = false
                                }
                                Err(e) => self.msg = e,
                            }
                        }
                        if ui.button("Отмена").clicked() {
                            self.show_new = false;
                            self.add_to_new = None
                        }
                    });
                    if self.msg == "Нужно уникальное название плейлиста"
                    {
                        hint(ui, &self.msg)
                    }
                });
        }
        if self.delete_list {
            if let View::List(i) = self.view {
                egui::Window::new("Удаление плейлиста")
                    .collapsible(false)
                    .resizable(false)
                    .show(ctx, |ui| {
                        ui.label(format!(
                            "Удалить «{}»? Файлы останутся на диске.",
                            self.db.lists[i].name
                        ));
                        ui.horizontal(|ui| {
                            if ui.button("Отмена").clicked() {
                                self.delete_list = false
                            }
                            if ui.button("Удалить").clicked() {
                                self.db.lists.remove(i);
                                self.delete_list = false;
                                self.switch(View::Collection);
                                self.save()
                            }
                        });
                    });
            } else {
                self.delete_list = false
            }
        }
    }
}

// Browser shortcuts only. Never fetch catalogs through an undocumented API.
const LOOKUP: &[(&str, &str)] = &[
    ("Spotify", "https://open.spotify.com/search/"),
    ("SoundCloud", "https://soundcloud.com/search/sounds?q="),
    ("YouTube Music", "https://music.youtube.com/search?q="),
    ("Apple Music", "https://music.apple.com/ua/search?term="),
    ("Amazon Music", "https://music.amazon.com/search/"),
    ("Deezer", "https://www.deezer.com/search/"),
    ("TIDAL", "https://listen.tidal.com/search?q="),
    ("Tencent · QQ Music", "https://y.qq.com/n/ryqq/search?w="),
    (
        "NetEase Cloud Music",
        "https://music.163.com/#/search/m/?s=",
    ),
    ("Яндекс Музыка", "https://music.yandex.ru/search?text="),
];
fn lookup(base: &str, q: &str) -> String {
    let encoded: String = url::form_urlencoded::byte_serialize(q.as_bytes()).collect();
    format!("{base}{}", encoded.replace('+', "%20"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_ten_web_shortcuts_are_https() {
        assert_eq!(LOOKUP.len(), 10);
        for &(_, base) in LOOKUP {
            let u = lookup(base, "тест & ? / +");
            assert!(library::https(&u).is_ok());
            assert!(u.ends_with("%26%20%3F%20%2F%20%2B"))
        }
    }
    #[test]
    fn keep_versions_and_skip_unavailable() {
        let mut p = Player::new(None);
        assert_eq!(p.finder.source, Catalog::Spotify);
        p.view = View::List(p.db.create("Mixed").unwrap());
        for s in [
            "open.spotify.com",
            "music.apple.com",
            "www.deezer.com",
            "soundcloud.com",
        ] {
            p.db.lists[0]
                .add(Track::link(&format!("https://{s}/song"), "Linkin Park In the End").unwrap());
        }
        let t = Track::file("Linkin Park In the End.mp3".into());
        p.db.lists[0].add(t.clone());
        assert_eq!(p.items().len(), 5);
        assert_eq!(p.select(), vec![t.clone()]);
        p.failed.push((t.src, "Unavailable".into()));
        assert!(p.select().is_empty());
        assert_eq!(p.items().len(), 5)
    }
    #[test]
    fn renders_core_views_at_minimum_width() {
        let c = egui::Context::default();
        style(&c);
        let mut p = Player::new(None);
        assert_eq!(p.finder.source, Catalog::Spotify);
        let a = Track::link("https://open.spotify.com/track/test", "In the End").unwrap();
        let b = Track::file("Длинное название.flac".into());
        p.db.create("Ночь").unwrap();
        p.results = vec![a.clone(), b.clone()];
        p.db.collection.items = p.results.clone();
        p.db.lists[0].items = p.results.clone();
        p.db.queue.push(b);
        for v in [
            View::Search,
            View::Collection,
            View::List(0),
            View::Queue,
            View::Remote,
        ] {
            p.switch(v);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(910., 540.),
                )),
                ..Default::default()
            };
            let out = c.run(input, |ctx| p.show(ctx));
            assert!(out.shapes.len() > 15);
        }
    }
}
