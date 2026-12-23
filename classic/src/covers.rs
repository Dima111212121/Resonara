//! Bounded, memory-only thumbnail loader. No account headers go to image hosts.
use eframe::egui::{self, TextureHandle};
use std::{
    collections::{HashSet, VecDeque},
    io::Read,
    sync::mpsc,
    time::Duration,
};
type ResultImage = (String, Option<egui::ColorImage>);
pub struct Covers {
    textures: VecDeque<(String, Option<TextureHandle>)>,
    loading: HashSet<String>,
    tx: mpsc::Sender<ResultImage>,
    rx: mpsc::Receiver<ResultImage>,
}
impl Default for Covers {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            textures: Default::default(),
            loading: Default::default(),
            tx,
            rx,
        }
    }
}
fn allowed(raw: &str) -> bool {
    crate::library::https(raw).is_ok_and(|u| {
        u.port().is_none()
            && u.host_str().is_some_and(|host| {
                host.ends_with(".scdn.co")
                    || host.ends_with(".spotifycdn.com")
                    || host.ends_with(".spotifycdn.net")
            })
    })
}
fn load(raw: &str) -> Option<egui::ColorImage> {
    let r = ureq::AgentBuilder::new()
        .https_only(true)
        .redirects(0)
        .timeout(Duration::from_secs(8))
        .build()
        .get(raw)
        .call()
        .ok()?;
    if r.status() != 200 {
        return None;
    }
    let mut bytes = Vec::new();
    r.into_reader()
        .take(2_000_001)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 2_000_000 {
        return None;
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2000);
    limits.max_image_height = Some(2000);
    limits.max_alloc = Some(24 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?.thumbnail(192, 192).into_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [img.width() as usize, img.height() as usize],
        img.as_raw(),
    ))
}
impl Covers {
    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok((key, r)) = self.rx.try_recv() {
            self.loading.remove(&key);
            if self.textures.len() >= 64 {
                self.textures.pop_front();
            }
            self.textures.push_back((
                key,
                r.map(|c| ctx.load_texture("spotify-art", c, egui::TextureOptions::LINEAR)),
            ));
        }
    }
    pub fn show(&mut self, ui: &mut egui::Ui, hit: &crate::spotify::Hit, size: f32) {
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(size), egui::Sense::hover());
        if !ui.is_rect_visible(rect) {
            return;
        }
        let key = &hit.art;
        if let Some((_, tex)) = self.textures.iter().find(|(k, _)| k == key) {
            if let Some(t) = tex {
                let scale = size / t.size_vec2().max_elem();
                ui.painter().image(
                    t.id(),
                    egui::Rect::from_center_size(rect.center(), t.size_vec2() * scale),
                    egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                    egui::Color32::WHITE,
                );
                return;
            }
        } else if !cfg!(test)
            && self.loading.len() < 3
            && allowed(key)
            && self.loading.insert(key.clone())
        {
            let k = key.clone();
            let tx = self.tx.clone();
            let c = ui.ctx().clone();
            std::thread::spawn(move || {
                let r = load(&k);
                let _ = tx.send((k, r));
                c.request_repaint();
            });
        }
        ui.painter().rect_filled(rect, 5., crate::ui::RAISED);
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            hit.name.chars().next().unwrap_or('♪'),
            egui::FontId::proportional(size * 0.5),
            crate::ui::ACC,
        );
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn covers_only_from_spotify() {
        assert!(allowed("https://i.scdn.co/image/abc"));
        for u in [
            "https://i.scdn.co.example.com/a",
            "http://i.scdn.co/a",
            "https://127.0.0.1/a",
        ] {
            assert!(!allowed(u))
        }
    }
}
