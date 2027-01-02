//! The emoji picker: every Unicode emoji, every server's own, and the ones used most.

use super::*;
use crate::emoji::{self, GROUPS, Info, TONES};
use std::rc::Rc;

const COLUMNS: usize = 9;
const CELL: f32 = 36.0;

/// One emoji in the picker.
#[derive(Clone)]
struct Choice {
    emoji: Emoji,
    name: String,
    /// Its server, for custom emoji.
    guild: Option<String>,
}

enum Row {
    Heading(String),
    Emoji(Vec<Choice>),
}

/// Loads `url` when the element comes into view.
pub(in crate::app) fn wanting(frame: El, url: String) -> El {
    frame.on_visible(move |s: &mut State, on, _: &mut Tx| {
        s.assets.images.set_visible(&url, on);
        if on {
            s.want_image(url.clone());
        }
    })
}

fn unicode(glyph: &str) -> Emoji {
    Emoji {
        id: None,
        name: Some(glyph.to_owned()),
        animated: false,
    }
}

impl State {
    fn unicode_choices(&self, info: &'static Info) -> impl Iterator<Item = Choice> + use<> {
        let all = self.composing.emoji_picker.as_ref().is_some_and(|p| p.all_tones);
        let tone = self.local.tone;
        let range = if all && info.tones { 0..=TONES.len() } else { tone..=tone };
        range.map(move |t| info.toned(t))
            .chain(all.then(|| info.extra_tones()).into_iter().flatten().map(std::borrow::Cow::Borrowed))
            .map(move |glyph| Choice {
                name: if glyph == info.glyph { info.names[0].to_owned() } else { format!("{} {glyph}", info.names[0]) },
                emoji: Emoji { id: None, name: Some(glyph.into_owned()), animated: false },
                guild: None,
            })
    }

    /// Why an emoji can't be used in the open channel, if it can't.
    fn emoji_blocked(&self, emoji: &Emoji, guild: Option<&str>) -> Option<&'static str> {
        let guild = guild?;
        let nitro = self.session.me.as_ref().is_some_and(|me| me.premium_type != 0);
        let here = self.location.guild.as_deref() == Some(guild);
        if emoji.animated && !nitro {
            return Some(tr("Animated emoji need Discord Nitro."));
        }
        if here {
            return None;
        }
        if !nitro {
            return Some(tr("Emoji from other servers need Discord Nitro."));
        }
        let channel = self.location.channel.as_deref()?;
        (!self.can(channel, perm::USE_EXTERNAL_EMOJIS))
            .then_some(tr("Emoji from other servers aren't allowed in this channel."))
    }

    /// Every server's own emoji, the open server's first.
    fn custom_emoji(&self) -> impl Iterator<Item = (&Guild, &Emoji)> {
        let here = self.location.guild.as_deref();
        let mut guilds: Vec<&Guild> = self.guilds.list().iter().collect();
        guilds.sort_by_key(|g| Some(g.id.as_str()) != here);
        guilds
            .into_iter()
            .flat_map(|g| self.guilds.emojis(&g.id).into_iter().flatten().map(move |e| (g, e)))
    }

    /// The text for `:name:`: a usable custom emoji, else a Unicode one.
    pub(super) fn emoji_named(&self, name: &str) -> Option<String> {
        self.custom_emoji()
            .find(|(g, e)| e.name.as_deref() == Some(name) && self.emoji_blocked(e, Some(&g.id)).is_none())
            .map(|(_, e)| emoji_markup(e))
            .or_else(|| emoji::by_name(name).map(|i| i.toned(self.local.tone).into_owned()))
    }

    fn custom_hint(g: &Guild, e: &Emoji) -> Hint {
        Hint {
            label: format!(":{}:", e.name.as_deref().unwrap_or("_")),
            detail: g.name.clone(),
            insert: emoji_markup(e),
            image: e.image_url(),
        }
    }

    fn unicode_hint(&self, info: &Info, name: &str) -> Hint {
        Hint {
            label: format!(":{name}:"),
            detail: String::new(),
            insert: info.toned(self.local.tone).into_owned(),
            image: None,
        }
    }

    pub(super) fn emoji_hints(&self, typed: &str) -> Vec<Hint> {
        let usable = self.custom_emoji().filter(|(g, e)| self.emoji_blocked(e, Some(&g.id)).is_none());
        if typed.is_empty() {
            let frequent = self.frequent_emoji().into_iter().filter_map(|c| self.frequent_hint(&c));
            let rest = usable
                .map(|(g, e)| Self::custom_hint(g, e))
                .chain(emoji::all().iter().map(|i| self.unicode_hint(i, i.names[0])));
            let mut found: Vec<Hint> = Vec::with_capacity(10);
            for hint in frequent.chain(rest) {
                if found.len() == 10 {
                    break;
                }
                if found.iter().all(|h| h.insert != hint.insert) {
                    found.push(hint);
                }
            }
            return found;
        }
        let mut found: Vec<(u8, Hint)> = usable
            .filter_map(|(g, e)| {
                let lower = e.name.as_deref()?.to_lowercase();
                let rank = u8::from(!lower.starts_with(typed));
                lower.contains(typed).then(|| (rank, Self::custom_hint(g, e)))
            })
            .collect();
        found.extend(emoji::all().iter().filter_map(|i| {
            let rank = i.rank(typed)?;
            // The name that matched, so typing it and picking it agree.
            let name = i.names.iter().find(|n| n.starts_with(typed)).unwrap_or(&i.names[0]);
            Some((rank, self.unicode_hint(i, name)))
        }));
        found.sort_by_key(|f| f.0);
        found.into_iter().take(10).map(|f| f.1).collect()
    }

    /// A most used emoji as a suggestion, in the skin tone it was used in; none if it can't be
    /// used here.
    fn frequent_hint(&self, c: &Choice) -> Option<Hint> {
        if let Some(guild) = c.guild.as_deref() {
            let g = self.guilds.list().iter().find(|g| g.id == guild)?;
            return self.emoji_blocked(&c.emoji, Some(guild)).is_none().then(|| Self::custom_hint(g, &c.emoji));
        }
        let glyph = c.emoji.name.as_deref()?;
        let info = emoji::all().iter().find(|i| {
            i.glyph.chars().next() == glyph.chars().next() && (0..=TONES.len()).any(|t| i.toned(t) == glyph)
        });
        Some(Hint {
            label: info.map_or_else(|| glyph.to_owned(), |i| format!(":{}:", i.names[0])),
            detail: String::new(),
            insert: glyph.to_owned(),
            image: None,
        })
    }

    pub(in crate::app) fn note_emoji_used(&mut self, markup: &str) {
        *self.local.emoji.entry(markup.to_owned()).or_default() += 1;
    }

    /// The most used emoji that still exist.
    fn frequent_emoji(&self) -> Vec<Choice> {
        let mut used: Vec<(&String, &u32)> = self.local.emoji.iter().collect();
        used.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        used.into_iter()
            .filter_map(|(markup, _)| {
                if let Some((g, e)) = self.custom_emoji().find(|(_, e)| emoji_markup(e) == *markup) {
                    return Some(Choice {
                        emoji: e.clone(),
                        name: e.name.clone().unwrap_or_default(),
                        guild: Some(g.id.clone()),
                    });
                }
                if markup.starts_with('<') {
                    return None;
                }
                Some(Choice {
                    emoji: unicode(markup),
                    name: markup.clone(),
                    guild: None,
                })
            })
            .take(COLUMNS * 2)
            .collect()
    }

    fn picker_rows(&self) -> Vec<Row> {
        let query = self
            .composing.emoji_picker
            .as_ref()
            .map(|p| p.query.text.trim().trim_matches(':').to_lowercase())
            .unwrap_or_default();
        // The reaction grid also shares the row with the message avatar.
        let cfg = crate::config::get();
        let width = self.admin.width.get();
        let layout = self.desktop_layout(sc(width), &cfg);
        let mut available = width - 32.0;
        if !self.navigation_hidden() {
            available -= (layout.rail_width + layout.sidebar_width) / sc(1.0);
        }
        if let Some(shell::PanelPlace::Beside(width)) = self.panel_place() {
            available -= width;
        } else if layout.members_visible && self.location.guild.as_deref().is_some_and(|g| g != DMS && g != FRIENDS) {
            available -= 240.0;
        }
        if self.composing.emoji_picker.as_ref().is_some_and(|picker| picker.message.is_some()) {
            available -= 56.0;
        }
        let columns = (((available - 28.0) / CELL) as usize).clamp(1, COLUMNS);
        let mut rows = Vec::new();
        let mut section = |title: String, choices: Vec<Choice>| {
            if !choices.is_empty() {
                rows.push(Row::Heading(title));
                rows.extend(choices.chunks(columns).map(|c| Row::Emoji(c.to_vec())));
            }
        };
        let custom = |(g, e): (&Guild, &Emoji)| Choice {
            emoji: e.clone(),
            name: e.name.clone().unwrap_or_default(),
            guild: Some(g.id.clone()),
        };
        if !query.is_empty() {
            let mut found: Vec<(u8, Choice)> = self
                .custom_emoji()
                .map(custom)
                .filter_map(|c| {
                    let name = c.name.to_lowercase();
                    name.contains(&query).then(|| (u8::from(!name.starts_with(&query)), c))
                })
                .collect();
            let has_tone = TONES.iter().any(|tone| query.contains(tone));
            for info in emoji::all() {
                if let Some(rank) = info.rank(&query) {
                    found.extend(self.unicode_choices(info).map(|choice| (rank, choice)));
                } else if query == info.glyph || (has_tone && (info.extra_tones().any(|g| g == query)
                    || (info.tones && query.starts_with(info.glyph.chars().next().unwrap())
                        && (1..=TONES.len()).any(|t| info.toned(t) == query))))
                {
                    found.push((0, Choice { emoji: unicode(&query), name: info.names[0].into(), guild: None }));
                }
            }
            found.sort_by_key(|f| f.0);
            section(tr("Results").into(), found.into_iter().map(|f| f.1).collect());
            return rows;
        }
        section(tr("Frequently used").into(), self.frequent_emoji());
        let here = self.location.guild.as_deref();
        let mut guilds: Vec<&Guild> = self.guilds.list().iter().collect();
        guilds.sort_by_key(|g| Some(g.id.as_str()) != here);
        for g in guilds {
            let list = self.guilds.emojis(&g.id).into_iter().flatten();
            section(g.name.clone(), list.map(|e| custom((g, e))).collect());
        }
        for (i, (title, _)) in GROUPS.iter().enumerate() {
            let group = emoji::all().iter().filter(|e| e.group == i);
            section(tr(*title).into(), group.flat_map(|e| self.unicode_choices(e)).collect());
        }
        rows
    }

    fn use_emoji(&mut self, choice: &Choice, tx: &mut Tx) {
        if let Some(why) = self.emoji_blocked(&choice.emoji, choice.guild.as_deref()) {
            self.toast(why);
            return;
        }
        let markup = if choice.emoji.id.is_some() {
            emoji_markup(&choice.emoji)
        } else {
            choice.emoji.label()
        };
        self.note_emoji_used(&markup);
        self.select_picker_emoji(&choice.emoji, tx);
    }

    /// The first emoji found that can be used here, for Enter in the search box.
    pub(in crate::app) fn use_first_emoji(&mut self, tx: &mut Tx) {
        let first = self.picker_rows().into_iter().find_map(|r| match r {
            Row::Emoji(choices) => {
                choices.into_iter().find(|c| self.emoji_blocked(&c.emoji, c.guild.as_deref()).is_none())
            }
            Row::Heading(_) => None,
        });
        if let Some(choice) = first {
            self.use_emoji(&choice, tx);
        }
    }
}

fn cell(s: &State, c: &Choice, composing: bool, p: &Pal) -> El {
    let blocked = s.emoji_blocked(&c.emoji, c.guild.as_deref());
    let picture = match c.emoji.image_url() {
        Some(url) => {
            let frame = el().size(sc(26.0), sc(26.0));
            match s.assets.images.get(&url) {
                Some(img) => frame.pixels_fit(img.pixels(), SurfaceFit::Fit),
                None => wanting(frame.radius(sc(4.0)).fill(p.hover), url),
            }
        }
        None => text(c.emoji.label()).font(style(21.0, 500.0)).color(p.text),
    };
    let choice = c.clone();
    let opacity = if blocked.is_some() { 0.35 } else { 1.0 };
    el().key(format!("emoji-choice-{}", c.emoji.api_key()))
        .role("button")
        .focusable(blocked.is_none())
        .label(if composing {
            tf!("Insert {name}", name = c.name)
        } else {
            tf!("Add {name} reaction", name = c.name)
        })
        .help(blocked.map_or_else(|| format!(":{}:", c.name), str::to_owned))
        .size(sc(CELL), sc(CELL))
        .center()
        .radius(sc(5.0))
        .reacts(p.hover)
        .group_opacity(opacity, opacity)
        .child(picture)
        .on_press(move |s: &mut State, tx: &mut Tx| s.use_emoji(&choice, tx))
}

pub(in crate::app) fn picker_view(s: &State, p: &Pal) -> El {
    let Some(picker) = s.composing.emoji_picker.as_ref() else {
        return el();
    };
    let composing = picker.message.is_none();
    let input = text_input(&picker.query, body_style())
        .key("emoji-picker-search")
        .label(tr("Search emoji"))
        .placeholder(if s.is_narrow() { tr("Search") } else { tr("Search emoji") }, p.muted)
        .color(p.text)
        .grow(1.0)
        .h(sc(34.0))
        .padding(sc(8.0))
        .radius(sc(5.0))
        .fill(p.input)
        // An outside press can close the panel before the input's blur edit arrives.
        .on_edit(|s: &mut State| match &mut s.composing.emoji_picker {
            Some(picker) => &mut picker.query,
            None => &mut s.overlays.scratch,
        })
        .on_submit(|s: &mut State, tx: &mut Tx| s.use_first_emoji(tx));
    let tone = s.local.tone;
    let hand = emoji::by_name("raised_hand").map_or("✋".into(), |i| i.toned(tone));
    let tone_button = el()
        .key("emoji-tone")
        .focusable(true)
        .role("button")
        .label(tr("Change skin tone"))
        .help(tr("Change skin tone"))
        .size(sc(34.0), sc(34.0))
        .center()
        .radius(sc(5.0))
        .reacts(p.hover)
        .child(text(hand).font(style(20.0, 500.0)).color(p.text))
        .on_press(|s: &mut State| s.local.tone = (s.local.tone + 1) % (TONES.len() + 1));
    let burst = picker.burst;
    let super_button = (!composing && s.has_nitro()).then(|| {
        let button = el().key("emoji-super")
            .role("checkbox")
            .label(tr("Super reaction"))
            .focusable(true)
            .help(tr("Super reaction"))
            .checked(burst)
            .size(sc(34.0), sc(34.0))
            .center()
            .radius(sc(5.0))
            .child(text("✦").font(style(18.0, 700.0)).color(if burst { Color::WHITE } else { p.muted }))
            .on_press(|s: &mut State| {
                if let Some(picker) = &mut s.composing.emoji_picker {
                    picker.burst = !picker.burst;
                }
            });
        if burst { button.fill(p.blurple).reacts_deep(p.blurple_hover) } else { button.reacts(p.hover) }
    });
    let close = el()
        .key("emoji-picker-close")
        .focusable(true)
        .role("button")
        .label(tr("Close emoji picker"))
        .size(sc(26.0), sc(26.0))
        .center()
        .radius(sc(4.0))
        .reacts(p.hover)
        .child(text("×").font(style(18.0, 500.0)).color(p.muted))
        .on_press(|s: &mut State, tx: &mut Tx| s.close_emoji_picker(tx));
    let mut panel = col()
        .key("emoji-picker")
        .w_full()
        .max_w(sc(COLUMNS as f32 * CELL + 28.0))
        .gap(sc(6.0))
        .padding(sc(10.0))
        .radius(sc(8.0))
        .fill(p.panel)
        .border(1.0, p.edge)
        .child(row().w_full().gap(sc(6.0)).center_y().child(input).children(super_button).child(tone_button).child(close));
    panel = panel.child(
        row().key("emoji-all-tones").role("checkbox").label(tr("All skin tones"))
            .checked(picker.all_tones).focusable(true).center_y().gap(sc(6.0)).w_full().h(sc(24.0)).reacts(p.hover)
            .child(text(if picker.all_tones { "☑" } else { "☐" }).color(p.link))
            .child(text(tr("All skin tones")).font(style(12.0, 500.0)).color(p.text))
            .on_press(|s: &mut State, tx: &mut Tx| {
                if let Some(picker) = &mut s.composing.emoji_picker {
                    picker.all_tones = !picker.all_tones;
                    tx.scroll_to_y("emoji-grid", 0.0);
                }
            }),
    );
    if let Some((guild, error)) = s
        .location.guild
        .as_ref()
        .and_then(|g| Some((g.clone(), s.guilds.emoji_error(g)?)))
    {
        panel = panel.child(
            row()
                .w_full()
                .gap(sc(8.0))
                .center_y()
                .child(
                    text(tf!("Custom emoji unavailable: {error}", error = error))
                        .font(style(12.0, 400.0))
                        .color(p.muted)
                        .grow(1.0)
                        .shrink()
                        .wrap(),
                )
                .child(
                    el().key("emoji-picker-retry")
                        .focusable(true)
                        .role("button")
                        .label(tr("Retry custom emoji load"))
                        .h(sc(26.0))
                        .px(sc(8.0))
                        .center()
                        .radius(sc(4.0))
                        .fill(p.hover)
                        .reacts(p.selected)
                        .child(text(tr("Retry")).font(style(12.0, 600.0)).color(p.link))
                        .on_press(move |s: &mut State| s.retry_guild_emojis(&guild)),
                ),
        );
    }
    let rows = Rc::new(s.picker_rows());
    if rows.is_empty() {
        return panel.child(text(tr("No emoji matches.")).font(style(12.0, 400.0)).color(p.muted));
    }
    if picker.query.text.trim().is_empty() {
        // One jump per section, like Discord's category rail: recent, each server, then categories.
        let frequent = tr("Frequently used");
        let jumps = rows
            .iter()
            .enumerate()
            .filter_map(|(at, r)| match r {
                Row::Heading(t) => Some((at, t.clone())),
                Row::Emoji(_) => None,
            })
            .map(|(at, title)| {
                let glyph = match GROUPS.iter().find(|(t, _)| tr(*t) == title) {
                    Some((_, glyph)) => (*glyph).to_owned(),
                    None if title == frequent => "🕘".to_owned(),
                    None => title.chars().next().map_or_else(String::new, |c| c.to_uppercase().collect()),
                };
                el().key(format!("emoji-group-{at}"))
                    .role("button")
                    .focusable(true)
                    .label(title.as_str())
                    .help(title.as_str())
                    .h(sc(28.0))
                    .center()
                    .radius(sc(4.0))
                    .reacts(p.hover)
                    .child(text(glyph).font(style(if s.is_narrow() && !composing { 12.0 } else { 16.0 }, 500.0)).color(p.text))
                    .on_press(move |_: &mut State, tx: &mut Tx| tx.scroll_to_y("emoji-grid", at as f32 * sc(CELL)))
            });
        panel = panel.child(jump_bar("emoji-groups", jumps, 11, 1.0));
    }
    let count = rows.len();
    let colors = p.clone();
    let height = (count as f32 * CELL).min(260.0);
    panel.child(
        col()
            .key("emoji-grid")
            .directional_focus()
            .w_full()
            .h(sc(height))
            .scroll(ScrollSpec::default())
            .child(col().key("emoji-rows").w_full().growth(rune::GrowthSpec::default()).virtual_rows(
                count,
                sc(CELL),
                |_: &State, i| format!("emoji-row-{i}").into(),
                move |s: &State, i| {
                    let p = &colors;
                    let line = row().w_full().h(sc(CELL)).center_y();
                    match rows.get(i) {
                        Some(Row::Heading(t)) => {
                            line.child(text(t.to_uppercase()).font(style(11.0, 700.0)).color(p.muted))
                        }
                        Some(Row::Emoji(choices)) => {
                            line.children(choices.iter().map(|c| cell(s, c, composing, p)))
                        }
                        None => line,
                    }
                },
            ))
            .slim_bar(p),
    )
}

pub(in crate::app) fn scene_emoji_picker(s: &mut State) {
    scene_main(s);
    s.composing.take_reply();
    s.local.emoji = [("👍", 9), ("🎉", 4), ("😂", 2)].map(|(e, n)| (e.to_owned(), n)).into();
    let custom = |id: &str, name: &str, animated| Emoji {
        id: Some(id.into()),
        name: Some(name.into()),
        animated,
    };
    s.guilds.set_emojis("100".into(), vec![custom("1", "blob", false), custom("2", "dance", true)]);
    s.composing.emoji_picker = Some(EmojiPicker::default());
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    fn custom(id: &str, name: &str, animated: bool) -> Emoji {
        Emoji {
            id: Some(id.into()),
            name: Some(name.into()),
            animated,
        }
    }

    fn titles(s: &State) -> Vec<String> {
        s.picker_rows()
            .into_iter()
            .filter_map(|r| match r {
                Row::Heading(t) => Some(t),
                Row::Emoji(_) => None,
            })
            .collect()
    }

    #[test]
    fn sections_run_from_used_to_servers_to_categories() {
        let (mut s, _rx) = testing::state();
        s.guilds.set_emojis("101".into(), vec![custom("9", "crab", false)]);
        s.guilds.set_emojis("100".into(), vec![custom("1", "blob", false)]);
        s.note_emoji_used("🎉");
        s.note_emoji_used("<:gone:404>");
        s.composing.emoji_picker = Some(EmojiPicker::default());
        let t = titles(&s);
        assert_eq!(t[..4], ["Frequently used", "Rune Club", "Rust Lang", "Smileys"]);
        assert_eq!(s.frequent_emoji().len(), 1, "an emoji that no longer exists is left out");
        s.composing.emoji_picker.as_mut().unwrap().query = TextEdit::new("crab");
        for width in [300.0, 500.0, 1200.0] {
            s.admin.width.set(width);
            let rows = s.picker_rows();
            let mut found = rows.iter().filter_map(|row| match row {
                Row::Emoji(choices) => Some(choices),
                Row::Heading(_) => None,
            }).flatten();
            assert!(found.next().unwrap().guild.is_some());
            assert!(found.any(|c| c.emoji.label() == "🦀"));
        }
    }

    #[test]
    fn a_pressed_emoji_goes_in_the_box_and_only_rows_in_view_are_built() {
        let mut s = State::default();
        scene_emoji_picker(&mut s);
        let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
        for _ in 0..3 {
            rt.settle_all();
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.elements().iter().filter(|e| e.role == "button").count() < 250);
        rt.click("emoji-choice-%F0%9F%8E%89");
        assert_eq!(rt.state.composing.draft().text, "🎉");
    }

    #[test]
    fn nitro_emoji_are_locked_without_it() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        s.composing.emoji_picker = Some(EmojiPicker::default());
        let far = Choice { emoji: custom("9", "crab", false), name: "crab".into(), guild: Some("101".into()) };
        s.use_emoji(&far, &mut tx);
        assert!(s.composing.draft().text.is_empty() && s.overlays.toast.is_some());
        assert!(s.emoji_blocked(&custom("1", "a", true), Some("100")).is_some());
        assert!(s.emoji_blocked(&custom("1", "a", false), Some("100")).is_none());
        s.session.me.as_mut().unwrap().premium_type = 2;
        s.use_emoji(&far, &mut tx);
        assert_eq!(s.composing.draft().text, "<:crab:9>");
        assert_eq!(s.local.emoji["<:crab:9>"], 1);
    }

    /// Opens the picker in a narrow window and checks that its grid and jumps stay inside it.
    fn fits_narrow(reaction: bool) {
        const WIDTH: f32 = 360.0;
        let mut s = State::default();
        scene_emoji_picker(&mut s);
        // A second guild forces the jump bar to wrap onto another line.
        s.guilds.set_emojis("101".into(), vec![custom("3", "crab", false)]);
        if reaction {
            let id = s.current_messages().last().expect("a message").id.clone();
            s.composing.emoji_picker.as_mut().unwrap().message = Some(id);
        }
        let mut rt = rune::Runtime::new(s, view, (WIDTH, 700.0), rune::Env::new(true, 1.0));
        crate::app::tests::settle(&mut rt);
        let elements = rt.elements();
        let [px, _, pw, _] = elements.iter().find(|e| e.key.as_deref() == Some("emoji-picker")).expect("picker").rect;
        assert!(px >= 0.0 && px + pw <= WIDTH && pw >= 240.0, "picker {px} + {pw}");
        let (mut jumps, mut cells) = (0, 0);
        for e in &elements {
            let Some(key) = e.key.as_deref() else { continue };
            let count = match key {
                k if k.starts_with("emoji-group-") => &mut jumps,
                k if k.starts_with("emoji-choice-") => &mut cells,
                _ => continue,
            };
            *count += 1;
            let [x, _, w, _] = e.rect;
            assert!(w > 0.0 && x >= px && x + w <= px + pw + 0.5, "{key}: {x} + {w} outside {px} + {pw}");
        }
        assert!(jumps > 11 && cells > 0, "{jumps} jumps, {cells} cells");
    }

    #[test]
    fn the_composer_picker_fits_a_narrow_window() {
        fits_narrow(false);
    }

    #[test]
    fn the_reaction_picker_fits_a_narrow_window() {
        fits_narrow(true);
    }

    #[test]
    fn enter_skips_locked_results() {
        let (mut s, _rx) = testing::state();
        s.guilds.set_emojis("100".into(), vec![custom("7", "crabby", true)]);
        s.composing.emoji_picker = Some(EmojiPicker { query: TextEdit::new("crab"), ..Default::default() });
        s.use_first_emoji(&mut Tx::default());
        assert_eq!(s.composing.draft().text, "🦀");
        assert!(s.composing.emoji_picker.is_none());
    }

    #[test]
    fn all_tones_includes_every_unicode_17_sequence() {
        let (mut s, _rx) = testing::state();
        s.local.tone = 3;
        s.composing.emoji_picker = Some(EmojiPicker { all_tones: true, ..Default::default() });
        let glyphs: std::collections::HashSet<_> = s.picker_rows().into_iter()
            .filter_map(|row| match row { Row::Emoji(c) => Some(c), _ => None })
            .flatten().filter(|c| c.guild.is_none()).map(|c| c.emoji.label()).collect();
        assert_eq!(glyphs.len(), 3944);
        for glyph in ["🫱🏻‍🫲🏿", "🧑🏽‍🩰", "👍", "👍🏾"] {
            assert!(glyphs.contains(glyph));
            s.composing.emoji_picker.as_mut().unwrap().query = TextEdit::new(glyph);
            let Some(Row::Emoji(matches)) = s.picker_rows().into_iter().nth(1) else { panic!() };
            assert_eq!(matches[0].emoji.label(), glyph);
        }
    }

    #[test]
    fn the_skin_tone_applies_to_people_only() {
        let (mut s, _rx) = testing::state();
        s.local.tone = 2;
        assert_eq!(s.emoji_named("thumbsup").as_deref(), Some("👍🏼"));
        assert_eq!(s.emoji_named("fire").as_deref(), Some("🔥"));
    }
}
