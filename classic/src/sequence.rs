//! A snapshot of the records the listener picked. Never advance an unrelated remote queue.
use crate::spotify::{Hit, Kind};
use ring::rand::{SecureRandom, SystemRandom};
#[derive(Clone, Debug)]
pub struct Sequence {
    pub source: Hit,
    pub tracks: Vec<Hit>,
    pub at: usize,
    order: Vec<usize>,
    pub shuffle: bool,
    pub repeat: &'static str,
    inserted: usize,
}
impl Sequence {
    pub fn new(source: Hit, tracks: Vec<Hit>, index: usize) -> Option<Self> {
        if tracks
            .get(index)
            .is_none_or(|h| h.blocked || h.kind != Kind::Track)
        {
            return None;
        }
        let order: Vec<_> = tracks
            .iter()
            .enumerate()
            .filter_map(|(i, h)| (!h.blocked && h.kind == Kind::Track).then_some(i))
            .collect();
        let at = order.iter().position(|i| *i == index)?;
        Some(Self {
            source,
            tracks,
            order,
            at,
            shuffle: false,
            repeat: "off",
            inserted: 0,
        })
    }
    pub fn index(&self) -> usize {
        self.order[self.at]
    }
    pub fn current(&self) -> &Hit {
        &self.tracks[self.index()]
    }
    pub fn upcoming(&self) -> impl Iterator<Item = &Hit> {
        self.order[self.at + 1..].iter().map(|i| &self.tracks[*i])
    }
    pub fn set_shuffle(&mut self, on: bool) {
        if self.shuffle == on {
            return;
        }
        let current = self.index();
        self.order.sort_unstable();
        if on {
            let random = SystemRandom::new();
            self.order.retain(|i| *i != current);
            for i in (1..self.order.len()).rev() {
                let mut b = [0; 4];
                if random.fill(&mut b).is_ok() {
                    self.order.swap(i, u32::from_le_bytes(b) as usize % (i + 1))
                }
            }
            self.order.insert(0, current);
        }
        self.at = self.order.iter().position(|i| *i == current).unwrap_or(0);
        self.shuffle = on;
        self.inserted = 0;
    }
    pub fn advance(&mut self, back: bool, natural: bool) -> bool {
        if natural && self.repeat == "track" {
            return true;
        }
        if back {
            if self.at > 0 {
                self.at -= 1
            } else if self.repeat == "context" {
                self.at = self.order.len() - 1
            } else {
                return false;
            }
        } else if self.at + 1 < self.order.len() {
            self.at += 1
        } else if self.repeat == "context" {
            self.at = 0
        } else {
            return false;
        }
        self.inserted = self.inserted.saturating_sub(1);
        true
    }
    pub fn enqueue(&mut self, h: Hit) {
        let index = self.tracks.len();
        self.tracks.push(h);
        self.order
            .insert((self.at + 1 + self.inserted).min(self.order.len()), index);
        self.inserted += 1;
    }
    pub fn follow(&mut self, uri: &str) -> bool {
        if self.current().uri == uri {
            return true;
        }
        if let Some(i) = self.order.iter().position(|i| self.tracks[*i].uri == uri) {
            self.at = i;
            self.inserted = 0;
            return true;
        }
        false
    }
    pub fn extend(&mut self, more: &[Hit]) {
        let start = self.tracks.len();
        self.tracks.extend_from_slice(more);
        self.order
            .extend((start..self.tracks.len()).filter(|i| !self.tracks[*i].blocked));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn list() -> Sequence {
        let songs = (0..7)
            .map(|i| Hit {
                kind: Kind::Track,
                name: [
                    "In the End",
                    "Somewhere I Belong",
                    "What I've Done",
                    "Faint",
                    "Burn It Down",
                    "Given Up",
                    "Numb",
                ][i]
                    .into(),
                uri: format!("spotify:track:{i:022}"),
                ..Default::default()
            })
            .collect();
        Sequence::new(Hit::default(), songs, 1).unwrap()
    }
    #[test]
    fn repeat_context_advances_while_repeat_track_only_repeats_at_end() {
        let mut l = list();
        assert!(l.advance(false, false));
        assert_eq!(l.current().name, "What I've Done");
        l.repeat = "context";
        assert!(l.advance(false, true));
        assert_eq!(l.current().name, "Faint");
        l.repeat = "track";
        assert!(l.advance(false, true));
        assert_eq!(l.current().name, "Faint");
        assert!(l.advance(false, false));
        assert_eq!(l.current().name, "Burn It Down");
        l.repeat = "context";
        l.at = 6;
        assert!(l.advance(false, true));
        assert_eq!(l.current().name, "In the End");
    }
    #[test]
    fn shuffle_stays_in_list_and_previous_retraces_permutation() {
        let mut l = list();
        l.set_shuffle(true);
        assert_eq!(l.current().name, "Somewhere I Belong");
        let mut played = vec![l.index()];
        while l.advance(false, false) {
            played.push(l.index())
        }
        let order = played.clone();
        played.sort();
        assert_eq!(played, (0..7).collect::<Vec<_>>());
        assert!(l.advance(true, false));
        assert_eq!(l.index(), order[5]);
        let current = l.index();
        l.set_shuffle(false);
        assert_eq!(l.index(), current);
    }
    #[test]
    fn skips_unavailable_and_preserves_duplicates() {
        let mut songs = list().tracks;
        songs[2].blocked = true;
        songs[4] = songs[3].clone();
        let mut l = Sequence::new(Hit::default(), songs, 1).unwrap();
        l.advance(false, false);
        assert_eq!(l.index(), 3);
        l.advance(false, false);
        assert_eq!(l.index(), 4);
        assert!(l.advance(true, false));
        assert_eq!(l.index(), 3);
    }
}
