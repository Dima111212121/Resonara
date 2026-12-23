//! Resonara additions. Spotify sessions, device events, playback commands, library
//! writes and queue reconciliation stay in the engine. YouTube is explicit opt-in.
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

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct Clip {
    id: String,
    name: String,
}

impl Clip {
    fn featured() -> Self {
        Self {
            id: "Fj6Ru7q99us".into(),
            name: "Libera Me From Hell  ·  Taku Iwasaki  ·  4:44".into(),
        }
    }

    fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_lowercase();
        let extra = if self.id == "Fj6Ru7q99us" {
            "gurren lagann liberame ивасаки гуррен лаганн"
        } else {
            ""
        };
        let haystack = format!(
            "{} {} {}",
            self.name.to_lowercase(),
            extra,
            self.id.to_lowercase()
        );
        q.chars().count() >= 3 && q.split_whitespace().all(|word| haystack.contains(word))
    }

    #[cfg(any(windows, test))]
    fn embed(&self, repeat: bool) -> String {
        let mut url = format!(
            "https://www.youtube.com/embed/{}?autoplay=1&controls=1&playsinline=1",
            self.id
        );
        if repeat {
            url.push_str(&format!("&loop=1&playlist={}", self.id));
        }
        url
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

// Never navigate a privileged view to a user-supplied URL. Extract only the ID.
fn youtube_id(value: &str) -> Option<String> {
    let url = reqwest::Url::parse(value.trim()).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    let id = match url.host_str()? {
        "youtu.be" => url.path().strip_prefix('/')?.to_string(),
        "youtube.com" | "www.youtube.com" | "music.youtube.com" | "m.youtube.com" => {
            match url.path() {
                "/watch" => url
                    .query_pairs()
                    .find(|(key, _)| key == "v")?
                    .1
                    .into_owned(),
                s => s
                    .strip_prefix("/shorts/")
                    .or_else(|| s.strip_prefix("/embed/"))?
                    .to_string(),
            }
        }
        _ => return None,
    };
    valid_id(&id).then_some(id)
}

#[derive(Default)]
struct Shelf {
    visible: bool,
    playing: Option<Clip>,
    repeat: bool,
    url: String,
    name: String,
    error: String,
    loaded: Option<PathBuf>,
    clips: Vec<Clip>,
    legacy: Vec<(String, String)>,
    rect: Option<egui::Rect>,
    #[cfg(windows)]
    view: Option<wry::WebView>,
    #[cfg(windows)]
    bounds: Option<[i32; 4]>,
}

thread_local! {
    static SHELF: RefCell<Shelf> = RefCell::new(Shelf { repeat: true, ..Default::default() });
    static UPDATES: RefCell<Manager> = RefCell::new(Manager::default());
}

pub fn is_open() -> bool {
    SHELF.with_borrow(|s| s.visible)
}

pub fn open() {
    SHELF.with_borrow_mut(|s| s.visible = true);
}

pub fn close() {
    SHELF.with_borrow_mut(|s| {
        s.stop();
        s.visible = false;
    });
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

impl Shelf {
    fn load(&mut self, app: &App) {
        let path = app.dirs.config.join("resonara-videos.json");
        if self.loaded.as_ref() == Some(&path) {
            return;
        }
        self.clips = vec![Clip::featured()];
        if let Ok(bytes) = std::fs::read(&path) {
            match serde_json::from_slice::<Vec<Clip>>(&bytes) {
                Ok(items) => self.clips.extend(
                    items
                        .into_iter()
                        .filter(|c| valid_id(&c.id) && c.id != "Fj6Ru7q99us"),
                ),
                Err(_) => {
                    self.error = "Проверьте файл resonara-videos.json. Запись отключена.".into();
                    return;
                }
            }
        }
        self.legacy = legacy_path()
            .and_then(|p| std::fs::read(p).ok())
            .map(|b| read_legacy(&b))
            .unwrap_or_default();
        self.loaded = Some(path);
    }

    fn save(&self) -> Result<(), String> {
        let Some(path) = &self.loaded else {
            return Err("Нет доступа к подборке".into());
        };
        let file = path.with_extension("tmp");
        let bytes = serde_json::to_vec_pretty(&self.clips[1..]).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(path.parent().unwrap())
            .and_then(|_| std::fs::write(&file, bytes))
            .and_then(|_| std::fs::rename(&file, path))
            .map_err(|e| e.to_string())
    }

    fn add(&mut self) -> Result<(), String> {
        let id =
            youtube_id(&self.url).ok_or("Вставьте ссылку на видео YouTube или YouTube Music.")?;
        if self.clips.iter().any(|item| item.id == id) {
            return Err("Эта запись уже есть в подборке.".into());
        }
        let name = if self.name.trim().is_empty() {
            format!("YouTube · {id}")
        } else {
            self.name.trim().to_owned()
        };
        self.clips.push(Clip { id, name });
        if let Err(error) = self.save() {
            self.clips.pop();
            return Err(error);
        }
        self.url.clear();
        self.name.clear();
        Ok(())
    }

    fn stop(&mut self) {
        self.playing = None;
        self.rect = None;
        self.error.clear();
        #[cfg(windows)]
        {
            self.view = None;
            self.bounds = None;
        }
    }

    fn start(&mut self, app: &mut App, clip: Clip) {
        self.stop();
        if app.believed_playing() {
            app.actions.push(Action::TogglePlay);
        }
        self.playing = Some(clip);
        self.visible = true;
    }

    fn draw(&mut self, app: &mut App, ui: &mut egui::Ui) -> bool {
        let size = ui.ctx().content_rect().size();
        let width = (size.x - 84.)
            .clamp(260., 740.)
            .min(((size.y - 175.) * 16. / 9.).max(340.));
        ui.set_width(width);
        let mut dismiss = false;
        ui.horizontal(|ui| {
            ui.heading(if self.playing.is_some() {
                "YouTube"
            } else {
                "Моя подборка"
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                dismiss = ui.button("Закрыть").clicked();
                if self.playing.is_some() && ui.button("К подборке").clicked() {
                    self.stop();
                }
            });
        });
        ui.add_space(10.0);
        if let Some(clip) = &self.playing {
            ui.strong(&clip.name);
            let height = (width * 9.0 / 16.).max(200.);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
            ui.painter().rect_filled(rect, 3.0, egui::Color32::BLACK);
            self.rect = Some(rect);
            #[cfg(not(windows))]
            ui.label("Встроенный плеер YouTube доступен в сборке Windows.");
            if ui
                .checkbox(&mut self.repeat, "Повторять запись")
                .on_hover_text("Изменение перезапустит видео")
                .changed()
            {
                #[cfg(windows)]
                {
                    self.view = None;
                    self.bounds = None;
                }
                self.error.clear();
            }
        } else {
            ui.label("YouTube  ·  видео воспроизводится здесь, отдельно от очереди Spotify.");
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.url)
                        .hint_text("Ссылка YouTube")
                        .desired_width(width * 0.40)
                        .char_limit(1024),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.name)
                        .hint_text("Название")
                        .desired_width((width * 0.60 - 118.).max(58.))
                        .char_limit(100),
                );
                if ui.button("Добавить").clicked() {
                    self.error = self.add().err().unwrap_or_default();
                }
            });
            ui.add_space(8.);
            ui.checkbox(&mut self.repeat, "Повторять запись");
            ui.separator();
            let mut play = None;
            let mut remove = None;
            egui::ScrollArea::vertical()
                .max_height((size.y - 290.).max(120.))
                .show(ui, |ui| {
                    for (i, item) in self.clips.iter().enumerate() {
                        ui.push_id(i, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                if ui.button("Слушать").clicked() {
                                    play = Some(item.clone());
                                }
                                ui.strong(&item.name);
                                if i > 0 && ui.small_button("Убрать").clicked() {
                                    remove = Some(i);
                                }
                            })
                        });
                    }
                    if !self.legacy.is_empty() {
                        ui.add_space(16.);
                        ui.strong("Spotify  ·  сохранено в Alpha 5");
                        for (label, uri) in &self.legacy {
                            if ui.link(label).clicked() {
                                app.actions.push(Action::OpenLink(uri.clone()));
                                dismiss = true;
                            }
                        }
                    }
                });
            if let Some(item) = play {
                self.start(app, item);
            }
            if let Some(i) = remove {
                let old = self.clips.remove(i);
                if let Err(error) = self.save() {
                    self.clips.insert(i, old);
                    self.error = error;
                }
            }
        }
        if !self.error.is_empty() {
            ui.colored_label(app.palette.danger, &self.error);
        }
        dismiss
    }
}

pub fn suggest(app: &mut App, ui: &mut egui::Ui) {
    if app.search.query.trim().chars().count() < 3 {
        return;
    }
    SHELF.with_borrow_mut(|s| {
        s.load(app);
        if let Some(item) = s
            .clips
            .iter()
            .find(|item| item.matches(&app.search.query))
            .cloned()
        {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(app.palette.accent, "Моя подборка  ·  YouTube");
                if ui.button(&item.name).clicked() {
                    s.start(app, item);
                }
            });
            ui.add_space(8.);
        }
    });
}

pub fn overlay(app: &mut App, ctx: &egui::Context) {
    UPDATES.with_borrow_mut(|m| {
        m.display(
            ctx,
            !is_open(),
            app.settings.check_for_updates && !app.offline,
        );
        if std::mem::take(&mut m.restarting) {
            app.actions.push(Action::Quit);
            ctx.request_repaint();
        }
    });
    if !is_open() {
        return;
    }
    let response = egui::Modal::new(egui::Id::unique("resonara-shelf")).show(ctx, |ui| {
        SHELF.with_borrow_mut(|s| {
            s.load(app);
            s.rect = None;
            s.draw(app, ui)
        })
    });
    if response.inner || response.should_close() {
        close();
    }
}

// Created on demand on the Windows UI thread. The native Spotify player never
// creates a web runtime. Dropping this child also stops the embed's sound.
#[cfg(windows)]
pub fn sync_view(ctx: &egui::Context, frame: &eframe::Frame) {
    use wry::{
        WebViewBuilder,
        dpi::{PhysicalPosition, PhysicalSize},
        http::{HeaderMap, HeaderValue, header::REFERER},
    };
    SHELF.with_borrow_mut(|s| {
        let (Some(clip), Some(rect), Some(window)) = (&s.playing, s.rect, frame.winit_window())
        else {
            return;
        };
        if !s.error.is_empty() || !rect.is_positive() {
            return;
        }
        let px = ctx.pixels_per_point();
        let [x, y, w, h] =
            [rect.left(), rect.top(), rect.width(), rect.height()].map(|n| (n * px).round() as i32);
        let bounds = wry::Rect {
            position: PhysicalPosition::new(x, y).into(),
            size: PhysicalSize::new(w.max(1) as u32, h.max(1) as u32).into(),
        };
        if let Some(view) = &s.view {
            if s.bounds != Some([x, y, w, h]) {
                if view.set_bounds(bounds).is_ok() {
                    s.bounds = Some([x, y, w, h]);
                }
            }
            return;
        }
        let mut headers = HeaderMap::new();
        headers.insert(
            REFERER,
            HeaderValue::from_static("https://io.github.dima111212121.resonara/"),
        );
        let result = WebViewBuilder::new()
            .with_incognito(true)
            .with_devtools(false)
            .with_background_color((12, 12, 12, 255))
            .with_url_and_headers(clip.embed(s.repeat), headers)
            .with_navigation_handler(|raw| {
                reqwest::Url::parse(&raw).is_ok_and(|url| {
                    url.scheme() == "https"
                        && url.host_str() == Some("www.youtube.com")
                        && url.path().starts_with("/embed/")
                })
            })
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
            .with_bounds(bounds)
            .build_as_child(window.as_ref());
        match result {
            Ok(view) => {
                s.view = Some(view);
                s.bounds = Some([x, y, w, h]);
            }
            Err(e) => {
                s.error = format!("Проверьте Microsoft Edge WebView2 Runtime. {e}");
                ctx.request_repaint();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn featured_song_has_exact_id_and_single_video_loop() {
        let item = Clip::featured();
        for q in [
            "Taku Iwasaki",
            "libera me",
            "Gurren Lagann",
            "liberame from hell",
        ] {
            assert!(item.matches(q));
        }
        assert!(!item.matches("Linkin Park"));
        assert!(item.embed(true).ends_with("&loop=1&playlist=Fj6Ru7q99us"));
        assert!(!item.embed(false).contains("playlist"));
    }

    #[test]
    fn only_embed_ids_can_be_saved() {
        for link in [
            "https://youtu.be/Fj6Ru7q99us?t=4",
            "https://music.youtube.com/watch?v=Fj6Ru7q99us&list=abc",
        ] {
            assert_eq!(youtube_id(link).as_deref(), Some("Fj6Ru7q99us"));
        }
        for link in [
            "https://youtube.com.example/watch?v=Fj6Ru7q99us",
            "file:///tmp/video",
            "https://youtu.be/x",
            "https://youtube.com/watch?v=abcdefghij%26",
        ] {
            assert_eq!(youtube_id(link), None);
        }
    }

    #[test]
    fn shelf_preserves_owner_pin_and_saves_only_personal_additions() {
        let dir = std::env::temp_dir().join(format!("resonara-shelf-{}", std::process::id()));
        let path = dir.join("videos.json");
        let mut s = Shelf {
            clips: vec![Clip::featured()],
            loaded: Some(path.clone()),
            ..Shelf::default()
        };
        s.url = "https://youtu.be/Fj6Ru7q99us".into();
        assert!(s.add().is_err());
        s.url = "https://youtu.be/abcd0123456".into();
        s.add().unwrap();
        let rows: Vec<Clip> = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "abcd0123456");
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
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
