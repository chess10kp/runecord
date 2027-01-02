use super::NavMetrics;
use crate::app::icons::Round;
use crate::app::*;

/// What a sidebar row shows and which state it is in.
struct NavRow {
    key: String,
    label: String,
    glyph: Option<&'static str>,
    selected: bool,
    unread: bool,
    /// Mentions to count.
    badge: u64,
    muted: bool,
    /// A small second line.
    note: Option<String>,
}

impl NavRow {
    /// A plain row: not selected, unread or muted.
    fn plain(key: &str, label: String, glyph: Option<&'static str>) -> Self {
        Self { key: key.to_owned(), label, glyph, selected: false, unread: false, badge: 0, muted: false, note: None }
    }
}

fn nav_item(
    item: NavRow,
    p: &Pal,
    // Scaled row height, from the navigation density.
    height: f32,
    lead: Option<El>,
    on: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let NavRow { key, label, glyph, selected, unread, badge, muted, note } = item;
    let mut r = keyed(el())
        .key(key)
        .role("button")
        .label(access::state_label(&label, unread, badge, muted))
        .a11y_selected(selected)
        .focus_selected(selected)
        .w_full()
        .h(height)
        .px(sc(8.0))
        .gap(sc(8.0))
        .center_y()
        .radius(control_radius())
        .chosen(selected, p);
    if let Some(l) = lead {
        r = r.child(l);
    } else if let Some(glyph) = glyph {
        r = r.child(
            text(glyph.to_owned())
                .font(style(if glyph == "#" { 22.0 } else { 18.0 }, 500.0))
                .color(p.muted),
        );
    }
    let strong = selected || unread;
    let name = text(label)
        .font(style(if note.is_some() { 15.0 } else { 16.0 }, if unread { 700.0 } else { 500.0 }))
        .color(if strong { p.text } else if muted { p.muted.alpha(if p.outline.is_some() { 1.0 } else { 0.5 }) } else { p.muted })
        .max_lines(1);
    r = r.child(match note {
        // The tightest rows have no room for a second line.
        Some(note) if height >= sc(34.0) => col()
            .w(0.0)
            .grow(1.0)
            .min_w(0.0)
            .child(name.w_full())
            .child(text(note).font(style(11.0, 400.0)).color(p.muted).w_full().max_lines(1)),
        _ => name.w(0.0).grow(1.0).min_w(0.0),
    });
    if badge > 0 {
        r = r.children(notify::badge_view(badge));
    } else if unread && !selected {
        r = r.child(el().size(sc(8.0), sc(8.0)).radius(sc(4.0)).fill(p.text));
    }
    r.on_press(on)
}

pub(in crate::app) fn voice_display_name(s: &State, id: &str) -> String {
    if let Some(user) = s.session.me.as_ref().filter(|user| user.id == id) {
        return user.display().to_owned();
    }
    if let Some(user) = s
        .guilds
        .all_members()
        .find_map(|item| match item {
            crate::model::MemberItem::Member { user, .. } if user.id == id => Some(user),
            _ => None,
        })
    {
        return user.display().to_owned();
    }
    if let Some(user) = s
        .location.dms
        .iter()
        .flat_map(|channel| channel.recipients.iter())
        .find(|user| user.id == id)
    {
        return user.display().to_owned();
    }
    id.to_owned()
}


pub(in crate::app) fn sidebar_view(s: &State, p: &Pal, width: f32) -> El {
    let dm_page = matches!(s.location.guild.as_deref(), Some(DMS | FRIENDS) | None);
    let (heading, chans): (String, &[Channel]) = match s.location.guild.as_deref() {
        Some(DMS | FRIENDS) | None => (tr("Direct Messages").into(), &s.location.dms[..]),
        Some(id) => (
            s.guilds
                .get(id)
                .map(|g| g.name.clone())
                .unwrap_or_default(),
            s.channels.get(id).unwrap_or_default(),
        ),
    };
    let m = NavMetrics::current();
    let row_h = m.row;
    let mut list = arrow_list(col()).w_full().gap(m.gap).padding(sc(8.0));
    if dm_page {
        let people = rune::icon(&icons::PEOPLE, sc(20.0)).color(p.muted);
        let friends = NavRow {
            selected: s.location.guild.as_deref() == Some(FRIENDS),
            badge: s.people.friend_requests().len() as u64,
            ..NavRow::plain("open-friends", tr("Friends").into(), None)
        };
        list = list.child(nav_item(friends, p, row_h, Some(el().child(people)), |s, tx| s.visit_guild(FRIENDS, tx)));
        let bag = rune::icon(&icons::SHOP, sc(20.0)).color(p.muted);
        list = list.child(nav_item(NavRow::plain("open-shop", tr("Shop").into(), None), p, row_h, Some(el().child(bag)), |s, _| s.open_shop()));
        let target = rune::icon(&icons::QUEST, sc(20.0)).color(p.muted);
        list = list.child(nav_item(NavRow::plain("open-quests", tr("Quests").into(), None), p, row_h, Some(el().child(target)), |s, _| s.open_quests()));
    }
    if chans.is_empty() {
        list = list.child(
            text(tr("Nothing here yet."))
                .font(style(14.0, 400.0))
                .color(p.muted)
                .padding(sc(8.0)),
        );
    }
    let ordered: Vec<&Channel> = if dm_page {
        Vec::new()
    } else {
        sidebar_order(chans, s.guilds.collapsed())
    };
    if let Some(g) = s.location.guild.as_deref().filter(|g| s.guilds.list().iter().any(|x| x.id == *g)) {
        let count = s.upcoming(g).len();
        if count > 0 {
            let g = g.to_owned();
            let label = if count == 1 { tr("1 event").to_owned() } else { tf!("{count} events", count = count) };
            list = list.child(nav_item(NavRow::plain("server-events", label, Some("◷")), p, row_h, None, move |s, _| {
                s.open_events(&g)
            }));
        }
    }
    if dm_page {
        // Long-time users have hundreds of DMs: only the rows near the viewport are built.
        let ids: Rc<[String]> = s
            .listed_dms()
            .into_iter()
            .filter(|c| !s.hidden_by_mute(c) && s.visible(c))
            .map(|c| c.id.clone())
            .collect();
        let (keys, colors) = (ids.clone(), p.clone());
        list = list.child(
            arrow_list(col())
                .key("dm-rows")
                .w_full()
                .gap(m.gap)
                .growth(rune::GrowthSpec::default())
                .virtual_rows(
                    ids.len(),
                    m.pitch(),
                    move |_: &State, i| format!("chan-{}", keys[i]).into(),
                    move |s: &State, i| {
                        s.location.dms.iter().find(|c| c.id == ids[i]).map_or_else(el, |c| channel_line(s, c, &colors, row_h))
                    },
                ),
        );
    }
    let ours = s.location.guild.as_deref().is_some_and(|g| s.may_move_channels(g));
    let arrange = |line: El, ch: &Channel| if ours && !ch.is_dm() { admin::channels::draggable(line, ch) } else { line };
    for ch in ordered {
        if s.hidden_by_mute(ch) || !s.visible(ch) {
            continue;
        }
        let id = ch.id.clone();
        if ch.is_category() {
            let shut = s.guilds.collapsed().contains(&ch.id);
            list = list.child(arrange(
                keyed(row())
                    .key(format!("cat-{}", ch.id))
                    .role("button")
                    .expanded(!shut)
                    .label(ch.title())
                    .w_full()
                    .h(m.category)
                    .px(sc(6.0))
                    .gap(sc(4.0))
                    .center_y()
                    .reacts(p.hover)
                    .radius(control_radius())
                    .child(
                        text(if shut { "▸" } else { "▾" })
                            .font(style(11.0, 600.0))
                            .color(p.muted),
                    )
                    .child(
                        text(ch.title().to_uppercase())
                            .font(style(12.0, 700.0))
                            .color(p.muted)
                            .grow(1.0),
                    )
                    .on_press(move |s: &mut State| {
                        s.guilds.toggle_collapsed(&id);
                    })
                    .on_secondary_press({
                        let id = ch.id.clone();
                        move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.channel_menu(&id))
                    }),
                ch,
            ));
            continue;
        }
        if ch.is_voice() {
            let mut rows = calls::voice_channel_view(s, ch, p).into_iter();
            list = list.children(rows.next().map(|line| arrange(line, ch))).children(rows);
            continue;
        }
        list = list.child(arrange(channel_line(s, ch, p, row_h), ch));
        for t in s.sidebar_threads(&ch.id) {
            let (id, menu) = (t.id.clone(), t.id.clone());
            let item = nav_item(
                NavRow {
                    key: format!("chan-{}", t.id),
                    label: t.title(),
                    glyph: Some("↳"),
                    selected: s.location.channel.as_deref() == Some(t.id.as_str()),
                    unread: s.channel_unread(&t.id) && !s.is_muted(&t.id),
                    badge: s.badge(&t.id),
                    muted: s.is_muted(&t.id),
                    note: None,
                },
                p,
                row_h,
                None,
                move |s: &mut State, tx: &mut Tx| s.pick_channel(&id, tx),
            )
            .on_secondary_press(move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.channel_menu(&menu)));
            list = list.child(el().w_full().pl(sc(20.0)).child(reading::prefetching(item, &t.id)));
        }
    }
    col()
        .role("navigation")
        .label(heading.clone())
        .w(width)
        .h_full()
        .fill(p.side)
        .radius(sc(8.0))
        .child(
            row()
                .w_full()
                .h(sc(48.0))
                .pl(sc(16.0))
                .pr(sc(8.0))
                .gap(sc(2.0))
                .center_y()
                .child(text(heading).font(style(16.0, 700.0)).color(p.text).w(0.0).grow(1.0).min_w(0.0).max_lines(1))
                .children(admin::settings::header_buttons(s, p)),
        )
        .child(divider(p.edge))
        .child(
            col()
                .key("channel-list")
                .w_full()
                .grow(1.0)
                .shrink()
                .scroll(ScrollSpec::default())
                .child(list)
                .slim_bar(p),
        )
}

/// A compact call button; its look follows the one in the call, and its icon says the same as its colour.
fn voice_toggle(key: &str, (label, glyph, look): (&str, &'static rune::Icon, Round), p: &Pal, press: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    let (fill, hover, color) = match look {
        Round::Held => (p.wash(p.danger, 0.18), p.wash_hover(p.danger, 0.3), p.danger),
        Round::On => (p.wash(p.green, 0.18), p.wash_hover(p.green, 0.3), p.green),
        _ => (p.hover, p.selected, p.text),
    };
    outlined(el(), p)
        .key(key.to_owned())
        .role("button")
        .label(label.to_owned())
        .help(label.to_owned())
        .focusable(true)
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .h(sc(32.0))
        .center()
        .radius(control_radius())
        .fill(fill)
        .reacts(hover)
        .child(rune::icon(glyph, sc(18.0)).color(color))
        .on_press(press)
}

/// Our call: its connection and place, leading back to it, and the quick controls.
fn voice_area(s: &State, p: &Pal) -> El {
    let call = &s.voice_call;
    let (status, tone) = s.voice_status_line(p);
    let channel = call.channel().and_then(|id| s.channel(id)).map(Channel::title).unwrap_or_default();
    let place = match s.call_server() {
        Some(server) => format!("{channel} / {server}"),
        None => channel,
    };
    let shown = if s.call_shown() { tr("Back to chat") } else { tr("Show the call") };
    let head = row()
        .w_full()
        .gap(sc(4.0))
        .center_y()
        .child(
            row()
                .key("call-show")
                .role("button")
                .label(format!("{shown}: {status}, {place}"))
                .help(shown)
                .focusable(true)
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .px(sc(4.0))
                .py(sc(2.0))
                .gap(sc(8.0))
                .center_y()
                .radius(control_radius())
                .reacts(p.hover)
                .child(rune::icon(&icons::SIGNAL, sc(18.0)).color(tone))
                .child(
                    col()
                        .w(0.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .child(text(status).font(style(13.0, 600.0)).color(tone).w_full().wrap().max_lines(3))
                        .child(text(place).font(style(12.0, 400.0)).color(p.muted).w_full().max_lines(1)),
                )
                .on_press(|s: &mut State| s.show_call(!s.call_shown())),
        )
        .child(icons::icon_button("voice-leave", tr("Leave call"), &icons::HANG_UP, false, p, |s, _| s.disconnect_voice()));
    let mute = if call.muted() { (tr("Unmute microphone"), &icons::MIC_OFF, Round::Held) } else { (tr("Mute microphone"), &icons::MIC, Round::Plain) };
    let deafen = if call.deafened() { (tr("Undeafen"), &icons::HEADPHONES_OFF, Round::Held) } else { (tr("Deafen"), &icons::HEADPHONES, Round::Plain) };
    let mut controls = row()
        .w_full()
        .gap(sc(6.0))
        .child(voice_toggle("voice-mute", mute, p, |s, _| s.toggle_voice_mute()))
        .child(voice_toggle("voice-deafen", deafen, p, |s, _| s.toggle_voice_deafen()));
    if s.may_show_video() {
        controls = controls.child(voice_toggle("voice-camera", video::camera_face(s), p, |s, _| s.toggle_camera()));
        if call.guild().is_some() {
            controls = controls.child(voice_toggle("voice-share", video::share_face(s), p, State::ask_screen_share));
        }
    }
    col().key("voice-area").w_full().padding(sc(8.0)).gap(sc(6.0)).child(head).child(controls)
}

/// The floating account and connected-voice area, spanning the server rail and the channel list.
pub(in crate::app) fn account_panel(s: &State, p: &Pal) -> El {
    let (me, me_id) =
        s.session.me.as_ref()
            .map(|u| (u.display().to_owned(), u.id.clone()))
            .unwrap_or_default();
    let user_row = row()
        .w_full()
        .h(sc(54.0))
        .px(sc(8.0))
        .gap(sc(8.0))
        .center_y()
        .fill(p.panel)
        .child({
            let picture = avatar(s, &me, &me_id, 34.0, s.session.me.as_ref().and_then(User::avatar_url), p);
            match &s.session.me {
                Some(me) => people::flair::decorated(s, me, 34.0, picture),
                None => picture,
            }
        })
        .child(
            col()
                .key("own-status")
                .role("button")
                .label(format!("{}, {me}", tr("Set your status")))
                .has_popup(rune::HasPopup::Menu)
                .focusable(true)
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .gap(sc(1.0))
                .radius(control_radius())
                .reacts(p.hover)
                .child(text(me).font(style(14.0, 600.0)).color(p.text).w_full().max_lines(1))
                .child(
                    row()
                        .w_full()
                        .gap(sc(6.0))
                        .center_y()
                        .child(el().size(sc(8.0), sc(8.0)).radius(sc(4.0)).fill(if s.session.online {
                            status_color(s.own_status(), p)
                        } else {
                            p.muted
                        }))
                        .child(
                            text(if s.session.online { s.own_line() } else { tr("Connecting…").into() })
                                .font(style(12.0, 400.0))
                                .color(p.muted)
                                .w(0.0)
                                .grow(1.0)
                                .min_w(0.0)
                                .max_lines(1),
                        ),
                )
                .on_press(|s: &mut State, tx: &mut Tx| s.open_menu_from("own-status", s.own_menu(), tx)),
        )
        .child(icons::icon_button("panel-logout", tr("Log out"), &icons::SIGN_OUT, false, p, |s, _| s.logout()))
        .child(icons::icon_button("settings", tr("Settings"), &icons::SETTINGS, false, p, |s, _| s.open_user_settings()));
    let mut panel = col()
        .key("account-panel")
        .w_full()
        .fill(p.panel)
        .radius(sc(8.0))
        .border(1.0, p.edge);
    if s.voice_call.is_connected() && s.session.worker.is_some() {
        panel = panel.child(voice_area(s, p)).child(divider(p.edge));
    }
    if let Some(bar) = people::listen::bar(s, p) {
        panel = panel.child(bar).child(divider(p.edge));
    }
    panel.child(user_row)
}

/// A text channel, forum or DM in the sidebar, fetched ahead when the pointer rests on it.
// Out of line for `benches/view_instructions.rs`: DM rows build during layout, outside `view`.
#[inline(never)]
fn channel_line(s: &State, ch: &Channel, p: &Pal, height: f32) -> El {
    let lead = ch.is_dm().then(|| match &ch.recipients[..] {
        [u] if ch.kind == 1 => people::status::face(s, u, 28.0, p),
        _ => avatar(s, &ch.title(), &ch.id, 28.0, ch.icon_url(), p),
    });
    let glyph = if ch.is_forum() {
        Some("▤")
    } else if ch.is_dm() {
        None
    } else {
        Some("#")
    };
    let id = ch.id.clone();
    let line = nav_item(
        NavRow {
            key: format!("chan-{}", ch.id),
            label: ch.title(),
            glyph,
            selected: s.location.channel.as_deref() == Some(ch.id.as_str()),
            unread: s.has_unread(ch),
            badge: s.channel_badge(ch),
            muted: s.is_muted_channel(ch),
            note: (ch.kind == 3).then(|| tf!("{count} members", count = ch.recipients.len() + 1)),
        },
        p,
        height,
        lead,
        move |s: &mut State, tx: &mut Tx| s.pick_channel(&id, tx),
    )
    .on_secondary_press({
        let id = ch.id.clone();
        move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.channel_menu(&id))
    });
    reading::prefetching(line, &ch.id)
}
