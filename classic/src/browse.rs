use super::{
    ui::{clipped, hint, primary, ACC, DIM},
    *,
};
use crate::sequence::Sequence;
use egui::{ScrollArea, Ui};
use serde_json::Value;

#[derive(Default)]
pub struct Shelf {
    pub owner: Hit,
    pub rows: Vec<Hit>,
    pub offset: Option<usize>,
    pub ask: bool,
    pub autoplay: bool,
    pub error: String,
}
pub struct Batch {
    pub session: spotify::Session,
    pub uri: String,
    pub offset: usize,
    pub result: Result<(Vec<Hit>, Option<usize>), String>,
}
fn items(v: &Value, owner: &Hit, offset: usize) -> Result<(Vec<Hit>, Option<usize>), String> {
    let rows = v["items"]
        .as_array()
        .ok_or("Spotify не вернул содержимое списка.")?;
    let mut tracks = Vec::new();
    for (position, row) in rows.iter().enumerate() {
        let record = if owner.kind == Kind::Playlist {
            row.get("item")
                .filter(|x| !x.is_null())
                .or_else(|| row.get("track"))
                .unwrap_or(row)
        } else {
            row
        };
        if record["type"].as_str().is_some_and(|k| k != "track") {
            continue;
        }
        if let Some(mut h) = spotify::hit(record, Kind::Track) {
            if owner.kind == Kind::Album && h.art.is_empty() {
                h.art.clone_from(&owner.art)
            }
            h.slot = Some(offset + position);
            tracks.push(h)
        }
    }
    let next = offset + rows.len();
    let more = !rows.is_empty()
        && (v["next"].is_string() || v["total"].as_u64().is_some_and(|n| n > next as u64));
    Ok((tracks, more.then_some(next)))
}
fn fetch(
    s: &mut spotify::Session,
    h: &Hit,
    offset: usize,
) -> Result<(Vec<Hit>, Option<usize>), String> {
    if !spotify::valid_uri(&h.uri) {
        return Err("Неверный адрес Spotify.".into());
    }
    let id = h.uri.rsplit(':').next().unwrap_or_default();
    let endpoint = match h.kind {
        Kind::Playlist => format!("playlists/{id}/items"),
        Kind::Album => format!("albums/{id}/tracks"),
        _ => return Err("Выберите альбом или плейлист.".into()),
    };
    let url = url::Url::parse(&format!(
        "https://api.spotify.com/v1/{endpoint}?limit=50&offset={offset}"
    ))
    .unwrap();
    let data = s
        .request("GET", &url, None)?
        .ok_or("Пустой ответ Spotify.")?;
    items(&data, h, offset)
}
impl Player {
    pub(super) fn open_shelf(&mut self, owner: Hit, autoplay: bool) {
        self.switch(View::Shelf);
        self.shelf = Shelf {
            owner,
            autoplay,
            offset: Some(0),
            ask: true,
            ..Default::default()
        };
    }
    pub(super) fn shelf_tick(&mut self, ctx: &egui::Context) {
        if self.view != View::Shelf || !self.shelf.ask || self.busy {
            return;
        }
        self.shelf.ask = false;
        let Some(mut session) = self.finder.session.clone() else {
            self.shelf.error = "Подключите Spotify в настройках.".into();
            return;
        };
        let owner = self.shelf.owner.clone();
        let offset = self.shelf.offset.unwrap_or(0);
        self.load(ctx, move || {
            let result = fetch(&mut session, &owner, offset);
            Ok(Reply::Batch(Box::new(Batch {
                session,
                uri: owner.uri,
                offset,
                result,
            })))
        })
    }
    pub(super) fn accept_batch(&mut self, b: Batch) {
        let _ = b.session.remember();
        self.finder.session = Some(b.session);
        if self.view != View::Shelf
            || self.shelf.owner.uri != b.uri
            || Some(b.offset) != self.shelf.offset
        {
            return;
        }
        match b.result {
            Err(e) => {
                self.shelf.error = e;
                self.shelf.autoplay = false
            }
            Ok((batch, next)) => {
                self.shelf.error.clear();
                for l in [&mut self.sound.list, &mut self.sound.staged]
                    .into_iter()
                    .flatten()
                {
                    if l.source.uri == b.uri
                        && b.offset > 0
                        && l.tracks.len() == self.shelf.rows.len()
                    {
                        l.extend(&batch)
                    }
                }
                self.shelf.rows.extend(batch);
                self.shelf.offset = next;
                if self.shelf.autoplay {
                    if let Some(i) = self.shelf.rows.iter().position(|h| !h.blocked) {
                        self.shelf.autoplay = false;
                        self.shelf_play(i)
                    } else {
                        self.shelf.ask = next.is_some()
                    }
                }
            }
        }
    }
    fn shelf_play(&mut self, index: usize) {
        self.run_list(self.shelf.owner.clone(), self.shelf.rows.clone(), index)
    }
    pub(super) fn run_list(&mut self, owner: Hit, tracks: Vec<Hit>, index: usize) {
        if let Some(l) = Sequence::new(owner, tracks, index) {
            let h = self.sound.stage(l);
            self.spotify_cmd(Cmd::Play(h))
        }
    }
    pub(super) fn play_search_hit(&mut self, h: Hit, index: Option<usize>) {
        if let Some(i) = index {
            self.shelf_play(i);
            return;
        }
        if matches!(h.kind, Kind::Playlist | Kind::Album) {
            self.open_shelf(h, true);
            return;
        }
        let artist = if h.kind == Kind::Artist {
            Some(h.name.clone())
        } else {
            let q = self.finder.submitted.trim();
            (!q.is_empty()
                && h.by
                    .split(", ")
                    .any(|a| a.to_lowercase() == q.to_lowercase()))
            .then(|| q.to_owned())
        };
        if h.kind == Kind::Artist && !self.finder.submitted.eq_ignore_ascii_case(&h.name) {
            self.query = h.name.clone();
            self.finder.kind = Kind::Track;
            self.finder.suggest = false;
            self.finder.page = Default::default();
            self.finder.deadline = Some(Instant::now());
            self.artist_play = Some(h);
            return;
        }
        let mut list: Vec<_> = self
            .finder
            .page
            .hits
            .iter()
            .filter(|t| {
                t.kind == Kind::Track
                    && artist.as_ref().is_none_or(|a| {
                        t.by.split(", ")
                            .any(|n| n.to_lowercase() == a.to_lowercase())
                    })
            })
            .cloned()
            .collect();
        let pos = if h.kind == Kind::Artist {
            let Some(i) = list.iter().position(|t| !t.blocked) else {
                self.msg = "Нет доступных треков исполнителя в выдаче.".into();
                return;
            };
            i
        } else if let Some(i) = list.iter().position(|t| t.uri == h.uri) {
            i
        } else {
            list.insert(0, h.clone());
            0
        };
        let source = Hit {
            name: artist.unwrap_or_else(|| format!("Поиск · {}", self.finder.submitted)),
            ..Default::default()
        };
        self.run_list(source, list, pos)
    }
    pub(super) fn shelf_page(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let h = self.shelf.owner.clone();
        ui.horizontal(|ui| {
            if ui.button("‹  К поиску").clicked() {
                self.switch(View::Search)
            }
            if self.sound.active_source().is_some_and(|s| s.uri == h.uri) {
                clipped(ui, "Сейчас играет", ACC)
            }
        });
        ui.horizontal(|ui| {
            self.art.show(ui, &h, 76.);
            ui.vertical(|ui| {
                ui.heading(&h.name);
                clipped(ui, &h.by, DIM);
                ui.horizontal(|ui| {
                    if let Some(index) = self.shelf.rows.iter().position(|x| !x.blocked) {
                        if ui.add(primary("▶ Слушать")).clicked() {
                            self.shelf_play(index)
                        }
                    } else if !self.shelf.error.is_empty()
                        && ui.button("Запустить через Spotify").clicked()
                    {
                        self.sound.staged = None;
                        self.spotify_cmd(Cmd::Play(h.clone()))
                    }
                    ui.hyperlink_to("Spotify ↗", spotify::web(&h.uri));
                    if !self.shelf.rows.is_empty() {
                        hint(
                            ui,
                            &format!("Загружено треков  ·  {}", self.shelf.rows.len()),
                        )
                    }
                });
            });
        });
        ui.separator();
        if self.shelf.ask || self.busy && !self.sound.working {
            hint(ui, "Загрузка…")
        } else if !self.shelf.error.is_empty() {
            ui.label(&self.shelf.error);
            if ui.button("Повторить").clicked() {
                self.shelf.ask = true
            }
            if self.shelf.owner.kind == Kind::Playlist
                && ui.button("Разрешить чтение плейлистов").clicked()
            {
                self.login_lists(ctx)
            }
        } else if self.shelf.rows.is_empty() {
            hint(ui, "В этом списке нет доступных записей.")
        }
        ScrollArea::vertical().id_salt(&h.uri).show(ui, |ui| {
            for i in 0..self.shelf.rows.len() {
                let song = self.shelf.rows[i].clone();
                ui.push_id(i, |ui| self.hit_row(ui, &song, ctx, Some(i)));
            }
            if (!self.busy || self.sound.working)
                && self.shelf.offset.is_some()
                && self.shelf.error.is_empty()
                && ui.button("Загрузить ещё").clicked()
            {
                self.shelf.ask = true
            }
        });
        if self.shelf.ask {
            ctx.request_repaint()
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn playlist_reads_item_or_legacy_track_and_keeps_order() {
        let t = json!({"id":"abcdefghijklmnopqrstuv","type":"track","name":"Numb"});
        let v = json!({"items":[{"item":t},{"track":null},{"item":{"type":"episode"}},{"track":t}],"total":9});
        let (list, next) = items(
            &v,
            &Hit {
                kind: Kind::Playlist,
                ..Default::default()
            },
            0,
        )
        .unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(next, Some(4));
        assert_eq!(list[1].name, "Numb");
    }
}
