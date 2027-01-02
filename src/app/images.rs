//! Decoded pictures by URL: downloads asked for, the images they decoded to (with a first-frame
//! fallback and a playback control for animated GIFs), what is on screen, and eviction.
//!
//! Every download is charged to one of three byte budgets by its URL (see [`Class`]): avatars,
//! media previews and GIFs, and emoji and icons. A budget counts decoded pixels — width × height
//! × 4 bytes × frames, plus a GIF's fallback still — so an animation costs what its frames do.
//! Over a budget, the pictures of that class least recently wanted go first; whatever the last
//! sweep wanted (everything on screen) never does. An evicted URL may be asked for again.

pub(super) mod loading;

use super::{is_gif_media_url, still};
use rune::{AnimationControl, Image, Pixels};
use std::collections::{HashMap, HashSet};

const MIB: usize = 1 << 20;

/// What a decoded picture is charged to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    /// User and server-member avatars.
    Avatar,
    /// Attachment and embed previews, stickers, banners and GIFs.
    Media,
    /// Custom emoji and server, role and channel icons.
    Art,
}

impl Class {
    const ALL: [Class; 3] = [Class::Avatar, Class::Media, Class::Art];

    fn of(url: &str) -> Class {
        match url.strip_prefix("https://cdn.discordapp.com/") {
            Some(path) if path.starts_with("avatars/") || path.contains("/avatars/") => Class::Avatar,
            Some(path)
                if ["emojis/", "icons/", "role-icons/", "channel-icons/"]
                    .iter()
                    .any(|p| path.starts_with(p)) =>
            {
                Class::Art
            }
            _ => Class::Media,
        }
    }

    fn index(self) -> usize {
        self as usize
    }

    /// Decoded bytes this class may hold.
    fn budget(self) -> usize {
        match self {
            Class::Avatar => 4 * MIB,
            Class::Media => 12 * MIB,
            Class::Art => 4 * MIB,
        }
    }
}

/// Pixels an image holds decoded: 0 until it has decoded, or if it failed.
fn decoded_bytes(image: &Image) -> usize {
    image.size().map_or(0, |[w, h]| w as usize * h as usize * 4 * image.frame_count().max(1))
}

#[derive(Default)]
pub struct Images {
    /// Decoded pictures by URL, or by a local key for ones made here.
    decoded: HashMap<String, Image>,
    /// When each downloaded picture was last wanted, by URL. Local ones aren't here and stay.
    seen: HashMap<String, u64>,
    clock: u64,
    /// First-frame-only images used if a GIF animation fails to decode.
    fallbacks: HashMap<String, Image>,
    /// Playback controls are per image view; Rune wakes the view at each frame boundary.
    controls: HashMap<String, AnimationControl>,
    /// URLs already asked for (also covers failures, so they are not retried every frame).
    requested: HashSet<String>,
    /// Image addresses on screen. One that left without saying so may linger; it was asked for
    /// already.
    visible: HashSet<String>,
    /// What is being drawn is pointed at, so its animations play even while motion is reduced.
    lively: std::cell::Cell<bool>,
}

impl Images {
    /// A picture; an animation is its first frame while motion is reduced.
    pub fn get(&self, url: &str) -> Option<&Image> {
        let image = self.decoded.get(url)?;
        let held = (still() && !self.lively.get()).then(|| self.fallbacks.get(url)).flatten();
        Some(held.unwrap_or(image))
    }

    /// Draws with animations playing if `on`, whatever the motion setting.
    pub fn drawing<T>(&self, on: bool, draw: impl FnOnce() -> T) -> T {
        let before = self.lively.replace(on);
        let drawn = draw();
        self.lively.set(before);
        drawn
    }

    /// What to draw for `url`: an animated GIF under its own control, or its bounded still if
    /// Rune's animation decode failed. Other images keep the zero-overhead pixel path.
    pub fn pixels(&self, url: &str) -> Option<Pixels> {
        let image = self.get(url)?;
        if is_gif_media_url(url) {
            if (!image.is_ready() || image.error().is_some())
                && let Some(fallback) = self.fallbacks.get(url)
            {
                return Some(fallback.pixels().clone());
            }
            if image.is_animated()
                && let Some(control) = self.controls.get(url)
            {
                return Some(image.controlled(control));
            }
        }
        Some(image.pixels().clone())
    }

    /// Keeps a downloaded picture, charged to its URL's budget.
    pub fn insert(&mut self, url: String, image: Image) {
        self.seen.insert(url.clone(), self.clock);
        self.decoded.insert(url, image);
    }

    /// Keeps a downloaded animation with the still shown if it fails to decode.
    pub fn insert_animated(&mut self, url: String, animated: Image, fallback: Image) {
        self.fallbacks.insert(url.clone(), fallback);
        self.controls.entry(url.clone()).or_default();
        self.insert(url, animated);
    }

    /// Keeps a picture made here (not downloaded) under `key` until [`Images::remove`]; it is
    /// never evicted.
    pub fn insert_local(&mut self, key: &str, image: Image) {
        self.decoded.insert(key.to_owned(), image);
    }

    /// Every picture held, decoded or not.
    pub fn all(&self) -> impl Iterator<Item = &Image> {
        self.decoded.values().chain(self.fallbacks.values())
    }

    pub fn remove(&mut self, key: &str) {
        self.evict(key);
    }

    /// Whether `url` should be fetched: true once, until it is evicted or forgotten.
    pub fn request(&mut self, url: &str) -> bool {
        !self.requested.contains(url) && self.requested.insert(url.to_owned())
    }

    /// Whether `url` was asked for and hasn't been evicted since.
    pub fn requested(&self, url: &str) -> bool {
        self.requested.contains(url)
    }

    /// Requests that never delivered a picture (failed, or meant for an account no longer
    /// shown) may be asked for again.
    pub fn forget_undelivered(&mut self) {
        let decoded = &self.decoded;
        self.requested.retain(|url| decoded.contains_key(url));
    }

    /// An element showing `url` came into view (`on`) or left it.
    pub fn set_visible(&mut self, url: &str, on: bool) {
        if on {
            if !self.visible.contains(url) {
                self.visible.insert(url.to_owned());
            }
        } else {
            self.visible.remove(url);
        }
    }

    pub fn visible(&self) -> impl Iterator<Item = &str> {
        self.visible.iter().map(String::as_str)
    }

    /// Bytes each class holds decoded, indexed by [`Class::index`].
    fn used(&self) -> [usize; 3] {
        let mut used = [0; 3];
        for url in self.seen.keys() {
            used[Class::of(url).index()] += self.bytes(url);
        }
        used
    }

    fn bytes(&self, url: &str) -> usize {
        self.decoded.get(url).map_or(0, decoded_bytes)
            + self.fallbacks.get(url).map_or(0, decoded_bytes)
    }

    /// Some class holds more than its budget.
    pub fn over_budget(&self) -> bool {
        let used = self.used();
        Class::ALL.iter().any(|c| used[c.index()] > c.budget())
    }

    /// Marks `wanted` (everything on screen) as just seen, then brings each class over its
    /// budget back under it, least recently wanted first. Nothing in `wanted` goes.
    pub fn trim(&mut self, wanted: &[String]) {
        self.clock += 1;
        let now = self.clock;
        for url in wanted {
            if let Some(seen) = self.seen.get_mut(url) {
                *seen = now;
            }
        }
        let mut used = self.used();
        for class in Class::ALL {
            if used[class.index()] <= class.budget() {
                continue;
            }
            let mut oldest: Vec<(u64, &str)> = self
                .seen
                .iter()
                .filter(|(url, seen)| **seen < now && Class::of(url) == class)
                .map(|(url, seen)| (*seen, url.as_str()))
                .collect();
            oldest.sort_unstable();
            let mut gone = Vec::new();
            for (_, url) in oldest {
                if used[class.index()] <= class.budget() {
                    break;
                }
                used[class.index()] -= self.bytes(url);
                gone.push(url.to_owned());
            }
            for url in gone {
                self.evict(&url);
            }
        }
    }

    fn evict(&mut self, url: &str) {
        self.seen.remove(url);
        self.decoded.remove(url);
        self.fallbacks.remove(url);
        self.controls.remove(url);
        self.requested.remove(url);
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.decoded.len()
    }

    #[cfg(test)]
    pub fn has_fallback(&self, url: &str) -> bool {
        self.fallbacks.contains_key(url)
    }

    #[cfg(test)]
    pub fn fallback(&self, url: &str) -> Option<&Image> {
        self.fallbacks.get(url)
    }

    #[cfg(test)]
    pub fn animations(&self) -> usize {
        self.controls.len()
    }

    #[cfg(test)]
    pub fn has_control(&self, url: &str) -> bool {
        self.controls.contains_key(url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::ImageCache;
    use std::sync::Arc;

    const AVATAR: &str = "https://cdn.discordapp.com/avatars/1/a.png?size=64";
    const EMOJI: &str = "https://cdn.discordapp.com/emojis/2.png?size=64";

    /// A decoded `side` × `side` still: `side`² × 4 bytes.
    fn still(cache: &ImageCache, side: u32) -> Image {
        let image = cache.rgba(side, side, vec![255u8; (side * side * 4) as usize]);
        image.wait().unwrap();
        image
    }

    fn media(i: usize) -> String {
        format!("https://media.discordapp.net/attachments/1/{i}/shot.png")
    }

    #[test]
    fn urls_are_charged_to_their_class() {
        assert_eq!(Class::of(AVATAR), Class::Avatar);
        assert_eq!(Class::of("https://cdn.discordapp.com/guilds/1/users/2/avatars/h.png"), Class::Avatar);
        assert_eq!(Class::of(EMOJI), Class::Art);
        assert_eq!(Class::of("https://cdn.discordapp.com/icons/1/h.png?size=128"), Class::Art);
        assert_eq!(Class::of("https://cdn.discordapp.com/role-icons/1/h.png?size=64"), Class::Art);
        assert_eq!(Class::of(&media(1)), Class::Media);
        assert_eq!(Class::of("https://cdn.discordapp.com/banners/8/b.png?size=512"), Class::Media);
    }

    #[test]
    fn each_class_is_trimmed_to_its_own_budget_oldest_first() {
        let cache = ImageCache::new(Arc::new(|| {}));
        let mut images = Images::default();
        // 1 MiB each: 13 overflow the 12 MiB media budget by one.
        for i in 0..13 {
            images.insert(media(i), still(&cache, 512));
            if i < 12 {
                images.trim(&[]);
            }
        }
        // Small art of other classes is charged elsewhere and stays.
        images.insert(AVATAR.into(), still(&cache, 64));
        images.insert(EMOJI.into(), still(&cache, 64));
        assert!(images.over_budget());
        images.trim(&[]);
        assert!(!images.over_budget());
        assert!(images.get(&media(0)).is_none(), "the least recently wanted goes first");
        assert!((1..13).all(|i| images.get(&media(i)).is_some()));
        assert!(images.get(AVATAR).is_some() && images.get(EMOJI).is_some());
    }

    #[test]
    fn avatars_over_their_budget_evict_too() {
        let cache = ImageCache::new(Arc::new(|| {}));
        let mut images = Images::default();
        let avatar = |i: usize| format!("https://cdn.discordapp.com/avatars/{i}/h.png?size=64");
        // 256 KiB each: 17 pass 4 MiB.
        for i in 0..17 {
            images.insert(avatar(i), still(&cache, 256));
        }
        images.trim(&[avatar(0)]);
        assert!(!images.over_budget());
        assert!(images.get(&avatar(0)).is_some(), "a wanted avatar stays");
        assert_eq!((0..17).filter(|&i| images.get(&avatar(i)).is_none()).count(), 1);
    }

    #[test]
    fn wanted_pictures_stay_even_over_budget() {
        let cache = ImageCache::new(Arc::new(|| {}));
        let mut images = Images::default();
        let urls: Vec<String> = (0..14).map(media).collect();
        for url in &urls {
            images.insert(url.clone(), still(&cache, 512));
        }
        images.trim(&urls);
        assert!(urls.iter().all(|url| images.get(url).is_some()));
        assert!(images.over_budget());
    }

    #[test]
    fn local_pictures_are_never_evicted() {
        let cache = ImageCache::new(Arc::new(|| {}));
        let mut images = Images::default();
        images.insert_local("new icon", still(&cache, 1024));
        images.insert(media(0), still(&cache, 512));
        images.trim(&[]);
        images.trim(&[]);
        assert!(images.get("new icon").is_some() && images.get(&media(0)).is_some());
        images.remove("new icon");
        assert!(images.get("new icon").is_none());
    }

    #[test]
    fn evicted_pictures_can_be_requested_again() {
        let cache = ImageCache::new(Arc::new(|| {}));
        let mut images = Images::default();
        let gone = media(0);
        assert!(images.request(&gone));
        assert!(!images.request(&gone), "asked for once");
        images.insert_animated(gone.clone(), still(&cache, 512), still(&cache, 512));
        images.trim(&[]);
        for i in 1..12 {
            images.insert(media(i), still(&cache, 512));
        }
        images.trim(&[]);
        assert!(images.get(&gone).is_none());
        assert!(!images.has_fallback(&gone) && !images.has_control(&gone));
        assert!(images.request(&gone));
    }

    #[test]
    fn a_gif_holds_still_under_reduced_motion_unless_pointed_at() {
        let cache = ImageCache::new(Arc::new(|| {}));
        let mut images = Images::default();
        let gif = media(0);
        images.insert_animated(gif.clone(), still(&cache, 8), still(&cache, 4));
        let size = |images: &Images| images.get(&gif).unwrap().wait().unwrap()[0];
        super::super::note_motion(false);
        assert_eq!(size(&images), 8);
        super::super::note_motion(true);
        assert_eq!(size(&images), 4);
        images.drawing(true, || assert_eq!(size(&images), 8));
        assert_eq!(size(&images), 4, "only while that message is drawn");
        super::super::note_motion(false);
    }

    #[test]
    fn undelivered_requests_are_forgotten() {
        let cache = ImageCache::new(Arc::new(|| {}));
        let mut images = Images::default();
        images.request(&media(0));
        images.request(&media(1));
        images.insert(media(0), still(&cache, 1));
        images.forget_undelivered();
        assert!(!images.request(&media(0)));
        assert!(images.request(&media(1)));
    }
}
