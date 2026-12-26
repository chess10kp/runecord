//! Every Unicode emoji with its names, from `emoji.tsv`: glyph, group, whether it takes skin
//! tones, short names, label and search words, in Discord's order. Generated from Emojibase
//! data 16.0.3 with Unicode 17 additions (see THIRD_PARTY_NOTICES.txt).

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;

pub struct Info {
    pub glyph: &'static str,
    /// Index into [`GROUPS`].
    pub group: usize,
    pub tones: bool,
    /// Without colons; the first is shown.
    pub names: Vec<&'static str>,
    label: &'static str,
    tags: &'static str,
}

/// The categories, each with an emoji standing for it.
pub const GROUPS: [(&str, &str); 9] = [
    ("Smileys", "😀"),
    ("People", "👋"),
    ("Nature", "🌿"),
    ("Food", "🍔"),
    ("Travel", "🚲"),
    ("Activities", "🎮"),
    ("Objects", "💡"),
    ("Symbols", "🔣"),
    ("Flags", "🏁"),
];

pub const TONES: [&str; 5] = ["🏻", "🏼", "🏽", "🏾", "🏿"];

pub fn all() -> &'static [Info] {
    static ALL: OnceLock<Vec<Info>> = OnceLock::new();
    ALL.get_or_init(|| {
        include_str!("emoji.tsv")
            .lines()
            .filter_map(|line| {
                let mut f = line.split('\t');
                let (glyph, group, tones) = (f.next()?, f.next()?.parse::<usize>().ok()?, f.next()?);
                Some(Info {
                    glyph,
                    // Group 2 holds skin tones and hair, which aren't emoji to pick.
                    group: if group > 2 { group - 1 } else { group },
                    tones: tones == "1",
                    names: f.next()?.split(' ').collect(),
                    label: f.next()?,
                    tags: f.next()?,
                })
            })
            .collect()
    })
}

pub fn by_name(name: &str) -> Option<&'static Info> {
    static NAMES: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();
    let names = NAMES.get_or_init(|| {
        let mut names = HashMap::new();
        for (i, e) in all().iter().enumerate() {
            for n in &e.names {
                names.entry(*n).or_insert(i);
            }
        }
        names
    });
    names.get(name).map(|&i| &all()[i])
}

impl Info {
    /// Multi-person sequences that cannot be formed with a single modifier.
    pub(crate) fn extra_tones(&self) -> impl Iterator<Item = &'static str> {
        static EXTRA: OnceLock<HashMap<&str, &str>> = OnceLock::new();
        let variants = EXTRA.get_or_init(|| include_str!("emoji-tones.tsv").lines()
            .map(|line| line.split_once('\t').unwrap()).collect());
        variants.get(self.glyph).copied().unwrap_or_default().split_whitespace()
    }

    /// The glyph in skin tone 1 to 5, or the default for 0.
    pub fn toned(&self, tone: usize) -> Cow<'static, str> {
        let Some(modifier) = tone.checked_sub(1).and_then(|t| TONES.get(t)).filter(|_| self.tones) else {
            return Cow::Borrowed(self.glyph);
        };
        let mut chars = self.glyph.chars();
        let mut out: String = chars.next().into_iter().collect();
        out.push_str(modifier);
        let rest = chars.as_str();
        out.push_str(rest.strip_prefix('\u{fe0f}').unwrap_or(rest));
        Cow::Owned(out)
    }

    /// 0 for a name starting with `query`, 1 for one containing it, 2 for a label or tag.
    pub fn rank(&self, query: &str) -> Option<u8> {
        if self.names.iter().any(|n| n.starts_with(query)) {
            Some(0)
        } else if self.names.iter().any(|n| n.contains(query)) {
            Some(1)
        } else {
            let words = query.replace('_', " ");
            (self.label.contains(&words) || self.tags.split(' ').any(|t| t.starts_with(query))).then_some(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_set_is_grouped_named_and_toned() {
        assert!(all().len() > 1800);
        for (i, _) in GROUPS.iter().enumerate() {
            assert!(all().iter().any(|e| e.group == i), "group {i}");
        }
        assert_eq!(by_name("thumbsup").unwrap().toned(3), "👍🏽");
        assert_eq!(by_name("heart").unwrap().toned(3), "❤️");
        assert_eq!(by_name("wave").unwrap().rank("wav"), Some(0));
        // A tone goes after the person, not at the end of the sequence.
        let cook = all().iter().find(|e| e.glyph == "👩‍🍳").unwrap();
        assert_eq!(cook.toned(5), "👩🏿‍🍳");
    }
}
