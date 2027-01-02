//! The inbox under the window's top bar: recent mentions, and every unread channel.

use super::search::card::MessageCard;
use super::*;

/// From one unread channel to the next, before scale.
const PITCH: f32 = 54.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tab {
    Mentions,
    Unread,
}

impl State {
    pub(super) fn open_inbox(&mut self, tx: &mut Tx) {
        if self.location.screen != Screen::Main {
            return;
        }
        self.palette.inbox = Some(Tab::Mentions);
        self.load_mentions();
        tx.focus_when_shown("inbox-tab-Mentions", false);
    }

    /// Unread channels, conversations and threads that aren't muted, with their server; newest first.
    fn unread_places(&self) -> Vec<(&str, &Channel)> {
        let unread = |c: &Channel| self.channel_unread(&c.id) && !self.is_muted(&c.id);
        let mut places: Vec<(&str, &Channel)> = self.location.dms.iter().filter(|c| self.has_unread(c)).map(|c| (DMS, c)).collect();
        for g in self.guilds.list() {
            let channels = self.channels.get(&g.id).into_iter().flatten();
            // Opening a voice channel would join its call.
            for c in channels.filter(|c| !c.is_voice()) {
                if c.is_forum() {
                    let posts = self.thread_tools.active(&c.id);
                    if posts.iter().any(|t| self.channel_unread(&t.id)) && self.visible(c) {
                        places.extend(posts.iter().filter(|t| unread(t)).map(|t| (g.id.as_str(), t)));
                    }
                    continue;
                }
                if self.has_unread(c) {
                    places.push((g.id.as_str(), c));
                }
                places.extend(self.sidebar_threads(&c.id).filter(|t| unread(t)).map(|t| (g.id.as_str(), t)));
            }
        }
        places.sort_by(|a, b| snowflake_cmp(self.newest(b.1), self.newest(a.1)));
        places
    }

    /// The newest message known in a channel.
    fn newest<'a>(&'a self, c: &'a Channel) -> &'a str {
        self.unread.latest(&c.id).or(c.last_message_id.as_deref()).unwrap_or_default()
    }
}

/// The top bar's button, dotted while a mention waits.
pub(super) fn button(s: &State, p: &Pal) -> El {
    let waiting = s.unread.mentioned().next().is_some();
    let on = s.palette.inbox.is_some();
    el().key("inbox-open")
        .role("button")
        .label(if waiting { tr("Inbox, with unread mentions") } else { tr("Inbox") })
        .help(tr("Inbox"))
        .focusable(true)
        .size(sc(24.0), sc(24.0))
        .center()
        .radius(control_radius())
        .fill(if on { p.selected } else { Color::TRANSPARENT })
        .hover(p.hover)
        .child(rune::icon(&icons::INBOX, sc(18.0)).color(if on { p.text } else { p.muted }))
        .children(waiting.then(|| {
            el().pin(None, Some(sc(1.0)), Some(sc(1.0)), None).size(sc(8.0), sc(8.0)).radius(sc(4.0)).fill(c("#da373c"))
        }))
        .on_press(|s: &mut State, tx: &mut Tx| s.open_inbox(tx))
}

pub(super) fn view(s: &State, p: &Pal, [width, height]: [f32; 2]) -> El {
    let Some(tab) = s.palette.inbox else { return el() };
    let places = if tab == Tab::Unread { s.unread_places() } else { Vec::new() };
    let tab_button = |this: Tab, label: &str| {
        let on = tab == this;
        el().key(format!("inbox-tab-{this:?}"))
            .role("tab")
            .label(label.to_owned())
            .a11y_selected(on)
            .focusable(true)
            .h(sc(32.0))
            .px(sc(12.0))
            .center()
            .radius(control_radius())
            .fill(if on { p.selected } else { Color::TRANSPARENT })
            .hover(if on { p.selected } else { p.hover })
            .child(text(label.to_owned()).font(style(14.0, 600.0)).color(if on { p.text } else { p.muted }))
            .on_press(move |s: &mut State| s.palette.inbox = Some(this))
    };
    let head = row()
        .w_full()
        .h(sc(48.0))
        .px(sc(8.0))
        .gap(sc(8.0))
        .center_y()
        .child(tab_button(Tab::Mentions, tr("Mentions")))
        .child(tab_button(Tab::Unread, tr("Unread")))
        .child(el().grow(1.0))
        .children((!places.is_empty()).then(|| {
            icons::icon_button("inbox-read-all", tr("Mark all as read"), &icons::CHECK_ALL, false, p, |s, _| {
                let ids: Vec<String> = s.unread_places().into_iter().map(|(_, c)| c.id.clone()).collect();
                s.mark_read(ids)
            })
        }));
    let body = match tab {
        Tab::Mentions => mentions_view(s, p),
        Tab::Unread => unread_view(places, p),
    };
    col()
        .key("inbox")
        .role("dialog")
        .label(tr("Inbox"))
        .w(sc(440.0).min(width - sc(16.0)))
        .h(sc(600.0).min(height - sc(48.0)))
        .radius(sc(8.0))
        .fill(p.side)
        .border(1.0, p.hover)
        .child(head)
        .child(divider(p.edge))
        .child(body)
        .anchored("inbox-open", rune::Side::Bottom, rune::Align::End, sc(4.0))
        // Keeps Tab inside; a press beside it closes it.
        .modal(true, |s: &mut State| s.palette.inbox = None)
}

fn mentions_view(s: &State, p: &Pal) -> El {
    let entries = s.mention_entries(true);
    let error = s.palette.mentions_error.as_deref().filter(|_| !s.palette.mentions_loading);
    if entries.is_empty() && error.is_none() {
        return if s.palette.mentions_loading {
            text(tr("Loading mentions…")).font(style(14.0, 500.0)).color(p.muted).w_full().wrap().padding(sc(16.0))
        } else {
            let hint = tr("Messages that mention you, your roles or everyone show here.");
            empty_state(&icons::INBOX, tr("No recent mentions"), Some(hint), None, p).grow(1.0).center()
        };
    }
    let mut list = arrow_list(col())
        .key("inbox-mentions")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .gap(sc(8.0))
        .padding(sc(12.0))
        .scroll(ScrollSpec::default());
    if let Some(error) = error {
        list = list
            .child(text(error.to_owned()).font(style(14.0, 500.0)).color(p.danger).w_full().wrap())
            .child(row().child(dialog::button("inbox-retry", tr("Retry"), dialog::Tone::Plain, p, |s, _| s.load_mentions())));
    }
    let mut shown: Option<String> = None;
    for entry in entries {
        let (Target::Message { channel, .. } | Target::Channel { id: channel, .. }) = &entry.target else { continue };
        let channel = channel.clone();
        if shown.as_ref() != Some(&channel) {
            list = list.child(place_row(s, &channel, &entry.hint, p));
        }
        let message = match &entry.target {
            Target::Message { id, .. } => s.palette.mentions.iter().find(|m| m.id == *id),
            _ => None,
        };
        let target = entry.target.clone();
        let line = match message {
            Some(message) => message_card(
                s,
                MessageCard {
                    key: format!("inbox-mention-{}", message.id),
                    label: format!("{}, {}", entry.label, entry.hint),
                    message,
                    terms: &[],
                    marked: false,
                    action: None,
                },
                p,
            ),
            // Older than what was fetched: only the channel is known.
            None => el()
                .key(format!("inbox-mention-{channel}"))
                .role("button")
                .label(tf!("Open {name}", name = entry.label))
                .focusable(true)
                .w_full()
                .padding(sc(12.0))
                .radius(sc(8.0))
                .fill(p.chat)
                .border(1.0, p.edge)
                .hover(p.hover)
                .child(text(tf!("Unread mentions in {name}", name = entry.label)).font(style(14.0, 400.0)).color(p.body).w_full().wrap()),
        };
        list = list.child(line.on_press(move |s: &mut State, tx: &mut Tx| s.pick(target.clone(), tx)));
        shown = Some(channel);
    }
    list
}

/// Where the mentions under it are, and a way to mark them read.
fn place_row(s: &State, channel: &str, place: &str, p: &Pal) -> El {
    row()
        .w_full()
        .min_h(sc(32.0))
        .gap(sc(8.0))
        .center_y()
        .child(text(place.to_owned()).font(style(14.0, 600.0)).color(p.text).w(0.0).grow(1.0).min_w(0.0).max_lines(1))
        .children(s.unread.is_pending(channel).then(|| read_button(channel, p).label(tf!("Mark {name} as read", name = place))))
}

fn read_button(channel: &str, p: &Pal) -> El {
    let id = channel.to_owned();
    icons::icon_button(format!("inbox-read-{channel}"), tr("Mark as read"), &icons::CHECK, false, p, move |s, _| s.mark_read([id.clone()]))
}

fn unread_view(places: Vec<(&str, &Channel)>, p: &Pal) -> El {
    if places.is_empty() {
        let hint = tr("Channels and conversations with unread messages show here.");
        return empty_state(&icons::INBOX, tr("You're all caught up"), Some(hint), None, p).grow(1.0).center();
    }
    // Only rows near the viewport are built.
    let places: Rc<[(String, String)]> = places.into_iter().map(|(guild, c)| (guild.to_owned(), c.id.clone())).collect();
    let (keys, colors) = (places.clone(), p.clone());
    col().key("inbox-unread").w_full().grow(1.0).shrink().min_h(0.0).padding(sc(8.0)).scroll(ScrollSpec::default()).child(
        arrow_list(col()).w_full().growth(rune::GrowthSpec::default()).virtual_rows(
            places.len(),
            sc(PITCH),
            move |_: &State, i| format!("inbox-place-{}", keys[i].1).into(),
            move |s: &State, i| {
                let (guild, id) = &places[i];
                s.channel(id).map_or_else(el, |c| unread_row(s, guild, c, &colors))
            },
        ),
    )
}

fn unread_row(s: &State, guild: &str, ch: &Channel, p: &Pal) -> El {
    let server = s.guilds.get(guild);
    let face = match (server, &ch.recipients[..]) {
        (Some(g), _) => avatar(s, &g.name, &g.id, 36.0, g.icon_url(), p).radius(sc(10.0)),
        (None, [user]) if ch.kind == 1 => people::status::face(s, user, 36.0, p),
        _ => avatar(s, &ch.title(), &ch.id, 36.0, ch.icon_url(), p),
    };
    // What was said last, when it's here; else only the place.
    let latest = s.timeline.messages.get(&ch.id).and_then(|list| list.last()).filter(|m| !s.is_hidden(&m.author.id));
    let said = latest.map(|m| format!("{}: {}", m.author.display(), plain_text(s, m)));
    let under: Vec<&str> = server.map(|g| g.name.as_str()).into_iter().chain(said.as_deref()).collect();
    let name = channel_label(s, &ch.id);
    let target = Target::Channel { guild: guild.to_owned(), id: ch.id.clone() };
    let open = row()
        .key(format!("inbox-unread-{}", ch.id))
        .role("button")
        .label(access::state_label(&tf!("Open {name}", name = name), false, s.unread.mention_count(&ch.id), false))
        .focusable(true)
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .px(sc(8.0))
        .gap(sc(12.0))
        .center_y()
        .radius(control_radius())
        .hover(p.hover)
        .child(face)
        .child(
            col()
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .child(
                    row()
                        .w_full()
                        .gap(sc(6.0))
                        .center_y()
                        .child(text(name.clone()).font(style(14.0, 600.0)).color(p.text).shrink().min_w(0.0).max_lines(1))
                        .children(notify::badge_view(s.unread.mention_count(&ch.id))),
                )
                .children((!under.is_empty()).then(|| text(under.join(" · ")).font(style(12.0, 400.0)).color(p.muted).w_full().max_lines(1))),
        )
        .on_press(move |s: &mut State, tx: &mut Tx| s.pick(target.clone(), tx));
    let (here, key) = (s.access.in_row(&ch.id), ch.id.clone());
    let read = read_button(&ch.id, p).label(tf!("Mark {name} as read", name = name));
    row()
        .w_full()
        .h(sc(PITCH - 2.0))
        .gap(sc(4.0))
        .center_y()
        .child(open)
        .child(read.focus_group_item(false).tab_index(if here { 0 } else { -1 }))
        .on_focus_within_change(move |s: &mut State, on, tx: &mut Tx| s.access.note_row(&key, on, tx))
}

/// Mentions in two servers and one whose message isn't known, with a name too long for its line.
pub(super) fn scene_mentions(s: &mut State) {
    scene_main(s);
    s.composing.take_reply();
    s.palette.inbox = Some(Tab::Mentions);
    s.channels.replace("101", vec![Channel {
        id: "40".into(),
        name: Some("help-with-lifetimes-and-borrowing-for-absolute-beginners".into()),
        ..Default::default()
    }]);
    let long = demo_user("30", "Maximiliana Featherstonehaugh-Cholmondeley of the Northern Reaches");
    let say = |id: &str, channel: &str, guild: &str, author: User, content: &str| Message {
        id: id.into(),
        channel_id: channel.into(),
        guild_id: Some(guild.into()),
        author,
        content: content.into(),
        mentions: vec![demo_user("1", "Ann")],
        timestamp: "2026-12-20T05:57:03.000000+00:00".into(),
        ..Default::default()
    };
    s.palette.mentions = vec![
        say("903", "22", "100", demo_user("9", "Bob"), "<@1>, can you take a look?"),
        say("902", "22", "100", demo_user("8", "Cleo"), "Thanks <@1>!"),
        say("901", "40", "101", long, "<@1> the borrow ends at the last use, so moving the call below the loop is enough here. ||Spoiler||"),
    ];
    s.unread.set_mentioned("22");
    s.unread.set_mentioned("23");
    s.unread.set_unread("23");
}

pub(super) fn scene_loading(s: &mut State) {
    scene_main(s);
    s.palette.inbox = Some(Tab::Mentions);
    s.palette.mentions_loading = true;
}

pub(super) fn scene_empty(s: &mut State) {
    scene_main(s);
    s.palette.inbox = Some(Tab::Mentions);
}

pub(super) fn scene_error(s: &mut State) {
    scene_empty(s);
    s.palette.mentions_error = Some("Could not load mentions: HTTP 503".into());
}

pub(super) fn scene_unread_tab(s: &mut State) {
    scene_mentions(s);
    s.palette.inbox = Some(Tab::Unread);
    s.location.dms = vec![Channel { id: "7".into(), kind: 1, recipients: vec![demo_user("9", "Bob")], ..Default::default() }];
    for id in ["7", "40"] {
        s.unread.set_unread(id);
    }
    s.unread.set_count("7", 3);
    s.unread.set_count("23", 1);
}

pub(super) fn scene_read(s: &mut State) {
    scene_main(s);
    s.unread.clear_unread();
    s.palette.inbox = Some(Tab::Unread);
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use crate::app::tests::settle;
    // The whole window, which the inbox is part of.
    use super::super::view;
    use super::*;
    use serde_json::json;

    fn open(scene: fn(&mut State), size: (f32, f32)) -> rune::Runtime<State> {
        let mut s = State::default();
        scene(&mut s);
        let mut rt = rune::Runtime::new(s, view, size, rune::Env::new(true, 1.0));
        settle(&mut rt);
        rt
    }

    fn rect(rt: &rune::Runtime<State>, key: &str) -> Option<[f32; 4]> {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key) && !e.exiting).map(|e| e.rect)
    }

    #[test]
    fn the_inbox_stays_inside_every_window_with_its_controls_in_reach() {
        for size in [(1280.0, 800.0), (360.0, 700.0)] {
            let mut rt = open(scene_mentions, size);
            for key in ["inbox-open", "inbox", "inbox-tab-Unread", "inbox-mention-903", "inbox-read-22"] {
                let [x, y, w, h] = rect(&rt, key).unwrap_or_else(|| panic!("no {key} at {size:?}"));
                assert!(w > 0.0 && x >= 0.0 && y >= 0.0 && x + w <= size.0 && y + h <= size.1, "{key} at {size:?}: {:?}", [x, y, w, h]);
            }
            rt.click("inbox-tab-Unread");
            settle(&mut rt);
            for key in ["inbox-read-all", "inbox-unread-23", "inbox-read-23"] {
                let [x, _, w, _] = rect(&rt, key).unwrap_or_else(|| panic!("no {key} at {size:?}"));
                assert!(w > 0.0 && x >= 0.0 && x + w <= size.0, "{key} at {size:?}");
            }
        }
    }

    #[test]
    fn mentions_read_aloud_keep_their_spoilers() {
        let rt = open(scene_mentions, (1280.0, 800.0));
        let all = rt.elements();
        let label = all.iter().find(|e| e.key.as_deref() == Some("inbox-mention-901")).and_then(|e| e.label.as_deref()).unwrap();
        assert!(label.contains("the borrow ends") && !label.contains("Spoiler"), "{label}");
    }

    #[test]
    fn tab_stays_in_the_inbox() {
        let mut rt = open(scene_mentions, (1280.0, 800.0));
        for _ in 0..12 {
            rt.key(KeyEvent { key: Key::Tab, mods: Default::default() });
            settle(&mut rt);
            let all = rt.elements();
            let at = all.iter().find(|e| e.focused).and_then(|e| e.key.as_deref());
            assert!(at.is_some_and(|key| key.starts_with("inbox-") && key != "inbox-open"), "{at:?}");
        }
    }

    #[test]
    fn an_entry_opens_its_channel_and_closes_the_inbox() {
        let mut rt = open(scene_unread_tab, (1280.0, 800.0));
        rt.click("inbox-unread-40");
        settle(&mut rt);
        assert_eq!(rt.state.location.channel.as_deref(), Some("40"));
        assert_eq!(rt.state.location.guild.as_deref(), Some("101"));
        assert!(rect(&rt, "inbox").is_none());
    }

    #[test]
    fn unread_places_leave_out_muted_and_voice_channels_and_can_all_be_read() {
        let (mut s, mut rx) = testing::state();
        for (id, latest) in [("22", "25"), ("23", "27"), ("12", "30")] {
            s.unread.observe(id, latest);
            s.unread.seed(id, Some("1"), None);
            s.unread.reconcile(id);
        }
        let ids = |s: &State| s.unread_places().iter().map(|(_, c)| c.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&s), ["23", "22"], "newest first, without the voice channel");
        let all = ids(&s);
        s.mark_read(all);
        let mut sent = std::iter::from_fn(|| rx.try_recv().ok());
        assert!(sent.any(|c| matches!(c, Cmd::AckBulk(reads) if reads.len() == 2)));
        s.set_muted("23", true, None);
        assert_eq!(ids(&s), ["22"]);
    }

    #[test]
    fn mentions_load_fail_and_load_again() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.open_inbox(&mut tx);
        assert!(s.palette.mentions_loading);
        let (id, request) = testing::next_call(&mut rx).unwrap();
        assert!(request.path.starts_with("/users/@me/mentions"));
        s.answer_call(id, Err("HTTP 503".into()), &mut tx);
        assert!(!s.palette.mentions_loading && s.palette.mentions_error.is_some());
        s.load_mentions();
        let (id, _) = testing::next_call(&mut rx).unwrap();
        let mention = json!({"id": "600", "channel_id": "22", "guild_id": "100", "content": "hi", "author": {"id": "9", "username": "bob"}});
        s.answer_call(id, Ok(json!([mention])), &mut tx);
        assert!(s.palette.mentions_error.is_none());
        assert!(s.mention_entries(true).iter().any(|e| e.label == "bob: hi"));
    }
}
