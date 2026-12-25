//! The mix is an explicit, temporary Spotify queue. Never modify the source playlist.
use super::*;
use crate::{
    api::models::{PlayableItem, Track},
    model::TableItem,
};
use rand::seq::SliceRandom;
use std::collections::{HashMap, HashSet};

fn key(track: &Track) -> String {
    track.recording_key().unwrap_or_else(|| track.uri.clone())
}
fn eligible(t: &Track) -> bool {
    t.uri.starts_with("spotify:track:") && !t.is_local && t.is_playable != Some(false)
}
fn artists(t: &Track) -> impl Iterator<Item = String> + '_ {
    t.artists
        .iter()
        .map(|a| {
            a.id.clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| a.name.trim().to_lowercase())
        })
        .filter(|s| !s.is_empty())
}
#[derive(Default, Clone)]
struct Mix {
    uris: Vec<String>,
    suggestions: Vec<String>,
}
fn mix<'a>(items: &[TableItem], pool: impl Iterator<Item = &'a Track>) -> Mix {
    let mut weights = HashMap::new();
    let mut used = HashSet::new();
    let mut base = vec![];
    let mut uris = HashSet::new();
    for (item, _, _) in items {
        if let PlayableItem::Track(song) = item {
            let unique = used.insert(key(song)) && uris.insert(song.uri.clone());
            if !unique || !eligible(song) {
                continue;
            }
            for a in artists(song) {
                *weights.entry(a).or_insert(0usize) += 1;
            }
            base.push(song.uri.clone());
        }
    }
    let mut related = vec![];
    for song in pool.filter(|s| eligible(s)) {
        let score: usize = artists(song).filter_map(|a| weights.get(&a)).sum();
        if score > 0 && used.insert(key(song)) && uris.insert(song.uri.clone()) {
            related.push((score, song));
        }
    }
    let mut rng = rand::rng();
    base.shuffle(&mut rng);
    related.shuffle(&mut rng);
    related.sort_by_key(|(s, _)| *s);
    let mut result = Mix::default();
    for batch in base.chunks(3) {
        for uri in batch {
            if result.uris.len() == 500 {
                return result;
            }
            result.uris.push(uri.clone());
        }
        if result.uris.len() < 500
            && (batch.len() == 3 || base.len() < 3)
            && let Some((_, s)) = related.pop()
        {
            result.uris.push(s.uri.clone());
            result
                .suggestions
                .push(format!("{} — {}", s.artist_names(), s.name));
        }
    }
    result
}
fn clock(ms: u64) -> String {
    if ms < 60000 {
        format!("{} сек.", ms / 1000)
    } else {
        format!("{} ч. {:02} мин.", ms / 3600000, ms / 60000 % 60)
    }
}
#[allow(clippy::too_many_arguments)]
pub fn playlist_info(
    app: &mut App,
    ui: &mut egui::Ui,
    items: &[TableItem],
    id: &str,
    total: u32,
    duration: u64,
    complete: bool,
    revision: u64,
    generation: u64,
) {
    let p = app.palette;
    let cache_id = egui::Id::unique("resonara-liked-count");
    let liked = &app.library.liked;
    let stamp = egui::Id::unique((
        app.user_id(),
        id,
        generation,
        revision,
        liked.revision,
        liked.items.len(),
        app.saved.len(),
        items.len(),
    ));
    let count=ui.data(|d| d.get_temp::<(egui::Id,usize)>(cache_id)).filter(|(k,_)|*k==stamp).map(|v|v.1).unwrap_or_else(||{
        let mut keys=HashSet::new();
        for s in &liked.items { keys.insert(key(&s.track)); }
        let count=items.iter().filter(|(i,_,_)|matches!(i,PlayableItem::Track(t) if app.is_saved(&t.uri).unwrap_or_else(|| keys.contains(&key(t))))).count();
        ui.data_mut(|d|d.insert_temp(cache_id,(stamp,count))); count
    });
    let time = clock(duration);
    let summary = if complete {
        time
    } else {
        format!("{} из {}  ·  {}", items.len(), total, time)
    };
    let fraction = if !liked.loaded_once && !liked.loading {
        "нет данных".into()
    } else if !liked.is_complete() || !complete {
        format!("≥ {count}")
    } else {
        count.to_string()
    };
    let feedback = egui::Id::unique("resonara-mix-feedback").with(id);
    ui.horizontal_wrapped(|ui|{
        let available=app.network_reachable && !items.is_empty();
        if ui.add_enabled_ui(available,|ui|
            theme::soft_button(ui,&p,Some(Icon::Sparkles),"Умное перемешивание",false)
        ).inner.on_hover_text("Перемешать загруженные треки и добавить знакомых исполнителей из любимых, истории и других списков. До 500 треков.").clicked() {
            let pool=app.library.liked.items.iter().map(|s|&s.track)
                .chain(app.recents_view.iter().map(|s|&s.track))
                .chain(app.playlist_pages.values().flat_map(|x|&x.items.items).filter_map(|s|match s.playable()?{PlayableItem::Track(t)=>Some(t),_=>None}));
            let m=mix(items,pool);
            let msg=if m.suggestions.is_empty(){
                "В медиатеке пока нет других треков этих исполнителей. Очередь сохранена.".to_owned()
            }else{
                let msg=format!("В миксе {} треков  ·  Подобрано {}  ·  {}",m.uris.len(),m.suggestions.len(),m.suggestions.iter().take(3).cloned().collect::<Vec<_>>().join("  ·  "));
                if app.playing_context_shuffle(){app.actions.push(Action::SetShuffle(false));}
                app.actions.push(Action::PlayUris{uris:m.uris,index:0});
                msg
            };
            ui.data_mut(|d|d.insert_temp(feedback,msg));
        }
        ui.add_space(5.);
        theme::icon(ui,Icon::Clock,15.,p.secondary);
        theme::text(ui,summary,theme::medium(13.),p.secondary);
        ui.add_space(5.);
        theme::icon(ui,Icon::HeartFilled,15.,p.accent);
        theme::text(ui,format!("В любимых  {fraction}"),theme::medium(13.),p.text);
    });
    if let Some(text) = ui.data(|d| d.get_temp::<String>(feedback)) {
        ui.horizontal(|ui| {
            if theme::icon_button(ui, Icon::X, 14., p.secondary, p.text, "Скрыть").clicked() {
                ui.data_mut(|d| d.remove::<String>(feedback));
            }
            theme::subtle(ui, &p, &text).on_hover_text(text);
        });
    }
    ui.add_space(10.);
}
#[cfg(test)]
mod tests {
    use super::*;
    fn track(i: usize, artist: &str) -> Track {
        serde_json::from_value(serde_json::json!({"name":i.to_string(),"uri":format!("spotify:track:{i}"),"artists":[{"name":artist}]})).unwrap()
    }
    #[test]
    fn respects_artist_order_slots_and_restrictions() {
        let items = (0..18)
            .map(|i| (PlayableItem::Track(track(i, "A")), None, None))
            .collect::<Vec<_>>();
        let mut pool = (0..30).map(|i| track(i, "A")).collect::<Vec<_>>();
        pool[18].is_playable = Some(false);
        pool.push(track(31, "B"));
        let m = mix(&items, pool.iter());
        assert_eq!(m.uris.len(), 24);
        assert_eq!(m.suggestions.len(), 6);
        assert_eq!(m.uris.iter().collect::<HashSet<_>>().len(), 24);
        for (pos, uri) in m.uris.iter().enumerate() {
            let n = uri.rsplit(':').next().unwrap().parse::<usize>().unwrap();
            assert!(n != 18 && n < 30);
            assert_eq!(pos % 4 == 3, n >= 19);
        }
        assert!(mix(&items, pool[..18].iter()).suggestions.is_empty());
        assert_eq!(clock(596100000), "165 ч. 35 мин.");
    }
}
