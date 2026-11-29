//! `artist-tags.ron` in the data folder: which tags name an artist, so
//! "Find artist" can pass over pictures that have one already.
//!
//! It starts from every tag the slides hold the first time it is needed
//! (the user's tags were nearly all artists' handles, from PureRef group
//! names), then learns: a handle picked on Lens or taken from a post is an
//! artist; a tag given while sending from the browser ("pose hands") is
//! not. The tag list's switch says so for any tag. Tags are kept as
//! `units::tag_key` folds them. Written whole on each change, atomically.
//!
//! It also keeps which tags name the same artist (`aliases`: another
//! site's handle; both tags stay, find and counts take them together),
//! and accounts that post other people's art (`never`: reposters), whose
//! handles are never taken as the artist.

use crate::canvas::units::tag_key;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;

const FILE: &str = "artist-tags.ron";

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    /// Started from the slides' tags already.
    #[serde(default)]
    seeded: bool,
    #[serde(default)]
    artists: Vec<String>,
    /// Tags known not to be artists (left out when it starts).
    #[serde(default)]
    not_artists: Vec<String>,
    /// Tags that name the same artist, a group each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    aliases: Vec<Vec<String>>,
    /// Accounts whose handle is never the artist (reposters).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    never: Vec<String>,
}

#[derive(Default)]
pub struct ArtistTags {
    artists: HashSet<String>,
    not_artists: HashSet<String>,
    /// Each group of two or more tags that name one artist.
    aliases: Vec<Vec<String>>,
    never: HashSet<String>,
    seeded: bool,
    path: Option<PathBuf>,
}

impl ArtistTags {
    /// What earlier runs kept, from the data folder.
    pub fn load() -> Self {
        match super::paths::data_dir() {
            Ok(d) => Self::load_from(d.join(FILE)),
            Err(e) => {
                log::warn!("no data folder for artist tags: {e}");
                Self::default()
            }
        }
    }

    pub fn load_from(path: PathBuf) -> Self {
        let saved = match std::fs::read_to_string(&path) {
            Ok(text) => ron::from_str::<Saved>(&text).unwrap_or_else(|e| {
                log::warn!("{} unreadable, starting it over: {e}", path.display());
                Saved::default()
            }),
            Err(_) => Saved::default(),
        };
        let aliases = saved.aliases.into_iter().map(|g| g.iter().map(|t| tag_key(t)).collect::<Vec<_>>()).filter(|g| g.len() > 1).collect();
        ArtistTags {
            artists: saved.artists.into_iter().collect(),
            not_artists: saved.not_artists.into_iter().collect(),
            aliases,
            never: saved.never.iter().map(|h| tag_key(h)).collect(),
            seeded: saved.seeded,
            path: Some(path),
        }
    }

    pub fn is_seeded(&self) -> bool {
        self.seeded
    }

    /// Start from `tags` (every tag on the slides), once: each is an
    /// artist unless known not to be.
    pub fn seed<'a>(&mut self, tags: impl IntoIterator<Item = &'a str>) {
        if self.seeded {
            return;
        }
        for t in tags {
            let k = tag_key(t);
            if !self.not_artists.contains(&k) {
                self.artists.insert(k);
            }
        }
        self.seeded = true;
        self.save();
    }

    #[cfg(test)]
    pub fn is_artist(&self, tag: &str) -> bool {
        self.artists.contains(&tag_key(tag))
    }

    /// Say whether `tag` names an artist.
    pub fn set(&mut self, tag: &str, artist: bool) {
        let k = tag_key(tag);
        let changed = if artist {
            let a = self.artists.insert(k.clone());
            self.not_artists.remove(&k) || a
        } else {
            let a = self.artists.remove(&k);
            self.not_artists.insert(k) || a
        };
        if changed {
            self.save();
        }
    }

    /// `tag` was given while sending (a subject, not who made it): not an
    /// artist, unless it is known to be one.
    pub fn note_subject(&mut self, tag: &str) {
        let k = tag_key(tag);
        if !self.artists.contains(&k) && self.not_artists.insert(k) {
            self.save();
        }
    }

    /// Tag `from` became `to` everywhere: what was said of it carries over,
    /// its aliases too (none left when `to` is empty: it was removed).
    pub fn rename(&mut self, from: &str, to: &[String]) {
        let k = tag_key(from);
        let (was_artist, was_not) = (self.artists.remove(&k), self.not_artists.remove(&k));
        for t in to {
            if was_artist {
                self.artists.insert(tag_key(t));
            } else if was_not && !self.artists.contains(&tag_key(t)) {
                self.not_artists.insert(tag_key(t));
            }
        }
        let mut grouped = false;
        if let Some(g) = self.aliases.iter_mut().find(|g| g.contains(&k)) {
            g.retain(|m| *m != k);
            for t in to {
                let t = tag_key(t);
                if !g.contains(&t) {
                    g.push(t);
                }
            }
            grouped = true;
        }
        self.aliases.retain(|g| g.len() > 1);
        if was_artist || was_not || grouped {
            self.save();
        }
    }

    /// The other tags that name the same artist as `tag`, folded.
    pub fn aliases_of(&self, tag: &str) -> Vec<String> {
        let k = tag_key(tag);
        self.aliases.iter().find(|g| g.contains(&k)).map(|g| g.iter().filter(|m| **m != k).cloned().collect()).unwrap_or_default()
    }

    /// Every group of tags that name one artist, folded.
    pub fn alias_groups(&self) -> &[Vec<String>] {
        &self.aliases
    }

    /// `a` and `b` name the same artist (their groups join): both are
    /// artists' tags. Whether they were not linked before.
    pub fn link(&mut self, a: &str, b: &str) -> bool {
        let (a, b) = (tag_key(a), tag_key(b));
        if a == b || a.is_empty() || b.is_empty() {
            return false;
        }
        let ga = self.aliases.iter().position(|g| g.contains(&a));
        let gb = self.aliases.iter().position(|g| g.contains(&b));
        let changed = match (ga, gb) {
            (Some(x), Some(y)) if x == y => false,
            (Some(x), Some(y)) => {
                let other = self.aliases.remove(x.max(y));
                self.aliases[x.min(y)].extend(other);
                true
            }
            (Some(x), None) => {
                self.aliases[x].push(b.clone());
                true
            }
            (None, Some(y)) => {
                self.aliases[y].push(a.clone());
                true
            }
            (None, None) => {
                self.aliases.push(vec![a.clone(), b.clone()]);
                true
            }
        };
        let artists = self.artists.insert(a.clone()) | self.artists.insert(b.clone());
        let nots = self.not_artists.remove(&a) | self.not_artists.remove(&b);
        if changed || artists || nots {
            self.save();
        }
        changed
    }

    /// `tag` no longer names the same artist as its group.
    pub fn unlink(&mut self, tag: &str) -> bool {
        let k = tag_key(tag);
        let Some(g) = self.aliases.iter_mut().find(|g| g.contains(&k)) else { return false };
        g.retain(|m| *m != k);
        self.aliases.retain(|g| g.len() > 1);
        self.save();
        true
    }

    /// Whether the account `handle` posts other people's art.
    pub fn is_never(&self, handle: &str) -> bool {
        self.never.contains(&tag_key(handle))
    }

    /// Say whether `handle` is never the artist. Whether anything changed.
    pub fn set_never(&mut self, handle: &str, never: bool) -> bool {
        let k = tag_key(handle);
        if k.is_empty() {
            return false;
        }
        let changed = if never { self.never.insert(k) } else { self.never.remove(&k) };
        if changed {
            self.save();
        }
        changed
    }

    /// The accounts never taken as the artist, folded, in order.
    pub fn never(&self) -> Vec<String> {
        let mut v: Vec<String> = self.never.iter().cloned().collect();
        v.sort();
        v
    }

    /// The artists, as `tag_key` folds them.
    pub fn artists(&self) -> &HashSet<String> {
        &self.artists
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        let mut artists: Vec<String> = self.artists.iter().cloned().collect();
        artists.sort();
        let mut not_artists: Vec<String> = self.not_artists.iter().cloned().collect();
        not_artists.sort();
        let saved = Saved { seeded: self.seeded, artists, not_artists, aliases: self.aliases.clone(), never: self.never() };
        let text = match ron::ser::to_string_pretty(&saved, ron::ser::PrettyConfig::default()) {
            Ok(t) => t,
            Err(e) => return log::warn!("could not write artist tags: {e}"),
        };
        let tmp = path.with_extension("tmp");
        if let Err(e) = std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, path)) {
            log::warn!("could not keep artist tags: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artists_start_from_the_tags_then_learn() {
        let dir = std::env::temp_dir().join(format!("osn-artist-tags-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        let _ = std::fs::remove_file(&path);
        let mut a = ArtistTags::load_from(path.clone());
        assert!(!a.is_seeded());
        // A tag given while sending before it starts stays out.
        a.note_subject("pose");
        a.seed(["Antin_Illust", "kaizin.art", "pose", "AI"]);
        assert!(a.is_seeded());
        assert!(a.is_artist("antin_illust") && a.is_artist("KAIZIN.ART"));
        assert!(!a.is_artist("pose"));
        a.seed(["later"]);
        assert!(!a.is_artist("later"), "it starts once");
        a.set("AI", false);
        a.set("Punipaws", true);
        a.note_subject("Punipaws");
        assert!(a.is_artist("punipaws"), "a known artist stays one");
        a.rename("kaizin.art", &["kaizin".to_string()]);
        let a = ArtistTags::load_from(path.clone());
        assert!(a.is_seeded());
        assert!(!a.is_artist("ai") && !a.is_artist("kaizin.art"));
        assert!(a.is_artist("kaizin") && a.is_artist("punipaws") && a.is_artist("antin_illust"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn aliases_join_and_reposters_are_kept() {
        let dir = std::env::temp_dir().join(format!("osn-artist-aliases-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        let _ = std::fs::remove_file(&path);
        let mut a = ArtistTags::load_from(path.clone());
        a.note_subject("kzn");
        assert!(a.link("kaizin_art", "Kaizin.Art"));
        assert!(!a.link("kaizin.art", "KAIZIN_ART"), "already one artist");
        assert!(a.link("kzn", "other"));
        assert!(a.link("other", "kaizin.art"), "two groups become one");
        let mut got = a.aliases_of("Kaizin_Art");
        got.sort();
        assert_eq!(got, ["kaizin.art", "kzn", "other"]);
        assert!(a.is_artist("kzn"), "linked tags are artists");
        a.rename("kzn", &["kzn_draws".to_string()]);
        assert!(a.aliases_of("kaizin_art").contains(&"kzn_draws".to_string()));
        assert!(a.unlink("other"));
        assert!(a.aliases_of("other").is_empty());
        assert!(a.set_never("ArtDaily", true));
        assert!(!a.set_never("artdaily", true));
        let a = ArtistTags::load_from(path.clone());
        assert!(a.is_never("ARTDAILY"));
        assert_eq!(a.never(), ["artdaily"]);
        assert_eq!(a.alias_groups().len(), 1);
        assert_eq!(a.aliases_of("kzn_draws").len(), 2);
        let _ = std::fs::remove_file(&path);
    }
}
