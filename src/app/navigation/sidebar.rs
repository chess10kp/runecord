use super::NavMetrics;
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
}

impl NavRow {
    /// A plain row: not selected, unread or muted.
    fn plain(key: &str, label: String, glyph: Option<&'static str>) -> Self {
        Self { key: key.to_owned(), label, glyph, selected: false, unread: false, badge: 0, muted: false }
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
    let NavRow { key, label, glyph, selected, unread, badge, muted } = item;
    let hover = if selected { p.selected } else { p.hover };
    let mut r = el()
        .key(key)
        .role("button")
        .label(label.clone())
        .w_full()
        .h(height)
        .px(sc(8.0))
        .gap(sc(8.0))
        .center_y()
        .radius(sc(4.0))
        .fill(if selected {
            p.selected
        } else {
            Color::TRANSPARENT
        })
        .hover(hover);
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
    r = r.child(
        text(label)
            .font(style(16.0, if unread { 700.0 } else { 500.0 }))
            .color(if strong { p.text } else if muted { p.muted.alpha(0.5) } else { p.muted })
            .w(0.0)
            .grow(1.0)
            .min_w(0.0)
            .max_lines(1),
    );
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
    let friends_page = s.location.guild.as_deref() == Some(FRIENDS);
    let (heading, chans): (String, &[Channel]) = match s.location.guild.as_deref() {
        Some(FRIENDS) => (tr("Friends").into(), &[]),
        Some(DMS) | None => (tr("Direct Messages").into(), &s.location.dms[..]),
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
    let mut list = col().w_full().gap(m.gap).padding(sc(8.0));
    if friends_page {
        list = list.child(nav_item(NavRow::plain("back-to-dms", tr("Direct Messages").into(), Some("‹")), p, row_h, None, |s, tx| {
            s.visit_guild(DMS, tx)
        }));
    } else if matches!(s.location.guild.as_deref(), Some(DMS) | None) {
        let people = rune::icon(&icons::PEOPLE, sc(20.0)).color(p.muted);
        list = list.child(nav_item(NavRow::plain("open-friends", tr("Friends").into(), None), p, row_h, Some(el().child(people)), |s, tx| {
            s.visit_guild(FRIENDS, tx)
        }));
    }
    if friends_page {
        let create = el()
            .key("create-group-dm")
            .role("button")
            .label(if s.people.group_dm_creating() {
                tr("Creating group DM")
            } else {
                tr("Create group DM from selected friends")
            })
            .h(sc(34.0))
            .px(sc(10.0))
            .center()
            .radius(sc(4.0))
            .fill(p.blurple)
            .hover(p.blurple_hover)
            .child(
                text(if s.people.group_dm_creating() {
                    tr("Creating…").to_owned()
                } else {
                    tf!("New group DM ({len}/{MAX_GROUP_DM_RECIPIENTS})", len = s.people.group_dm_count(), MAX_GROUP_DM_RECIPIENTS = MAX_GROUP_DM_RECIPIENTS)
                })
                    .font(style(13.0, 600.0))
                    .color(Color::WHITE),
            )
            .on_press(|s: &mut State| s.create_group_dm());
        list = list.child(people::friends::tabs_view(s, p));
        if s.friends_tab_is_list() {
            list = list.child(create);
        }
        for relationship in s.people.friend_requests().iter().filter(|_| s.friends_tab_is_pending()) {
            let Some(user) = relationship.user.as_ref() else {
                continue;
            };
            let (user, request_id) = (user.clone(), user.id.clone());
            let name = user.display().to_owned();
            let accept_id = request_id.clone();
            let decline_id = request_id.clone();
            let pending = s.people.friend_update_pending(&request_id);
            list = list.child(
                row()
                    .key(format!("friend-request-{}", user.id))
                    .w_full()
                    .h(sc(38.0))
                    .center_y()
                    .gap(sc(4.0))
                    .child(
                        text(tf!("Request: {name}", name = name))
                            .font(style(13.0, 500.0))
                            .color(p.text)
                            .grow(1.0),
                    )
                    .child(
                        el().role("button")
                            .label(if pending {
                                tf!("Updating {name}'s friend request", name = name)
                            } else {
                                tf!("Accept {name}'s friend request", name = name)
                            })
                            .h(sc(30.0))
                            .px(sc(8.0))
                            .center()
                            .radius(sc(4.0))
                            .hover(p.hover)
                            .child(
                                text(if pending { tr("Working…") } else { tr("Accept") })
                                    .font(style(12.0, 600.0))
                                    .color(p.green),
                            )
                            .on_press(move |s: &mut State| {
                                s.respond_friend_request(&accept_id, true)
                            }),
                    )
                    .child(
                        el().role("button")
                            .label(if pending {
                                tf!("Updating {name}'s friend request", name = name)
                            } else {
                                tf!("Decline {name}'s friend request", name = name)
                            })
                            .h(sc(30.0))
                            .px(sc(8.0))
                            .center()
                            .radius(sc(4.0))
                            .hover(p.hover)
                            .child(
                                text(if pending { tr("Working…") } else { tr("Decline") })
                                    .font(style(12.0, 600.0))
                                    .color(p.danger),
                            )
                            .on_press(move |s: &mut State| {
                                s.respond_friend_request(&decline_id, false)
                            }),
                    ),
            );
        }
        if s.people.friends_loading() && !s.people.friends_loaded() {
            list = list.child(
                text(tr("Loading friends…"))
                    .font(style(14.0, 400.0))
                    .color(p.muted)
                    .padding(sc(8.0)),
            );
        } else if let Some(error) = s.people.friends_error() {
            let retry = el()
                .key("friends-retry")
                .role("button")
                .label(tr("Retry loading friends"))
                .h(sc(32.0))
                .px(sc(10.0))
                .center()
                .radius(sc(4.0))
                .fill(p.hover)
                .hover(p.selected)
                .child(text(tr("Retry")).font(style(13.0, 600.0)).color(p.link))
                .on_press(|s: &mut State| s.load_friends());
            list = list.child(
                col()
                    .w_full()
                    .gap(sc(8.0))
                    .padding(sc(8.0))
                    .child(
                        text(tf!("Could not load friends: {error}", error = error))
                            .font(style(13.0, 400.0))
                            .color(p.danger)
                            .w_full()
                            .wrap(),
                    )
                    .child(retry),
            );
        } else if s.friends_tab_is_list() && s.people.friends().is_empty() {
            list = list.child(
                text(if s.people.friends_loaded() {
                    tr("No friends yet.")
                } else {
                    tr("Loading friends…")
                })
                .font(style(14.0, 400.0))
                .color(p.muted)
                .padding(sc(8.0)),
            );
        } else {
            list = list.children(people::friends::others_view(s, p));
            for relationship in s.people.friends() {
                let Some(user) = relationship.user.as_ref() else {
                    continue;
                };
                if !s.friend_listed(&user.id) {
                    continue;
                }
                let (user, profile) = (user.clone(), user.clone());
                let name = relationship.nickname.clone().unwrap_or_else(|| user.display().to_owned());
                let selected = s.people.in_group_dm(&user.id);
                let group_user = user.clone();
                list = list.child(
                    row()
                        .key(format!("friend-{}", user.id))
                        .on_secondary_press({
                            let user = user.clone();
                            move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.user_menu(&user))
                        })
                        .w_full()
                        .h(sc(44.0))
                        .gap(sc(4.0))
                        .center_y()
                        .child(
                            row()
                                .role("button")
                                .label(tf!("Open DM with {name}", name = name))
                                .grow(1.0)
                                .shrink()
                                .h_full()
                                .px(sc(8.0))
                                .gap(sc(8.0))
                                .center_y()
                                .radius(sc(4.0))
                                .hover(p.hover)
                                .child(people::status::face(s, &user, 30.0, p))
                                .child(people::status::name_and_doing(&name, s.doing(&user.id), p.text, p))
                                .on_press(move |s: &mut State, tx: &mut Tx| {
                                    s.open_dm_for(&user, tx)
                                }),
                        )
                        .child(
                            el().key(format!("group-select-{}", group_user.id))
                                .role("button")
                                .label(if selected {
                                    tf!("Remove {name} from group DM selection", name = name)
                                } else {
                                    tf!("Add {name} to group DM selection", name = name)
                                })
                                .h(sc(30.0))
                                .px(sc(7.0))
                                .center()
                                .radius(sc(4.0))
                                .hover(p.hover)
                                .child(
                                    text(if selected { tr("Selected") } else { tr("Group") })
                                        .font(style(12.0, 600.0))
                                        .color(p.link),
                                )
                                .on_press(move |s: &mut State| {
                                    s.toggle_group_dm_member(&group_user)
                                }),
                        )
                        // Also in the row's menu.
                        .children((!s.is_narrow()).then(|| {
                            el().key(format!("friend-profile-{}", profile.id))
                                .role("button")
                                .label(tf!("View {name}'s profile", name = name))
                                .h(sc(30.0))
                                .px(sc(8.0))
                                .center()
                                .radius(sc(4.0))
                                .hover(p.hover)
                                .child(text(tr("Profile")).font(style(12.0, 600.0)).color(p.link))
                                .on_press(move |s: &mut State| s.show_profile(profile.clone()))
                        })),
                );
            }
        }
    } else if chans.is_empty() {
        list = list.child(
            text(tr("Nothing here yet."))
                .font(style(14.0, 400.0))
                .color(p.muted)
                .padding(sc(8.0)),
        );
    }
    let dm_page = !friends_page && matches!(s.location.guild.as_deref(), Some(DMS) | None);
    let ordered: Vec<&Channel> = if dm_page || friends_page {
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
            col()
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
                row()
                    .key(format!("cat-{}", ch.id))
                    .role("button")
                    .label(ch.title())
                    .w_full()
                    .h(m.category)
                    .px(sc(6.0))
                    .gap(sc(4.0))
                    .center_y()
                    .hover(p.hover)
                    .radius(sc(4.0))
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
                },
                p,
                row_h,
                None,
                move |s: &mut State, tx: &mut Tx| s.open_channel(&id, tx),
            )
            .on_secondary_press(move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.channel_menu(&menu)));
            list = list.child(el().w_full().pl(sc(20.0)).child(reading::prefetching(item, &t.id)));
        }
    }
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
                .label(tr("Set your status"))
                .focusable(true)
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .gap(sc(1.0))
                .radius(sc(4.0))
                .hover(p.hover)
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
                .on_press(|s: &mut State, tx: &mut Tx| {
                    let at = tx.press_point().map_or(rune::PointerPress { x: 90.0, y: 560.0 }, |p| p.window());
                    s.open_menu(at, s.own_menu())
                }),
        )
        .child(if s.is_narrow() {
            icons::icon_button("settings", tr("Settings"), &icons::SETTINGS, false, p, |s, _| s.location.screen = Screen::Settings)
        } else {
            el().key("settings")
                .role("button")
                .label(tr("Settings"))
                .h(sc(30.0))
                .px(sc(10.0))
                .center()
                .radius(sc(4.0))
                .hover(p.hover)
                .child(text(tr("Settings")).font(style(13.0, 500.0)).color(p.muted))
                .on_press(|s: &mut State| s.location.screen = Screen::Settings)
        });
    let voice_controls = if s.voice_call.is_connected() && s.session.worker.is_some()
    {
        Some(
            row()
                .w_full()
                .px(sc(8.0))
                .gap(sc(6.0))
                .child(
                    el()
                        .key("voice-mute")
                        .role("button")
                        .label(if s.voice_call.muted() { tr("Unmute microphone") } else { tr("Mute microphone") })
                        .grow(1.0)
                        .h(sc(28.0))
                        .center()
                        .radius(sc(4.0))
                        .hover(p.hover)
                        .child(
                            text(if s.voice_call.muted() { tr("Unmute") } else { tr("Mute") })
                                .font(style(12.0, 500.0))
                                .color(p.text),
                        )
                        .on_press(|s: &mut State| s.toggle_voice_mute()),
                )
                .child(
                    el()
                        .key("voice-deafen")
                        .role("button")
                        .label(if s.voice_call.deafened() { tr("Undeafen") } else { tr("Deafen") })
                        .grow(1.0)
                        .h(sc(28.0))
                        .center()
                        .radius(sc(4.0))
                        .hover(p.hover)
                        .child(
                            text(if s.voice_call.deafened() { tr("Undeafen") } else { tr("Deafen") })
                                .font(style(12.0, 500.0))
                                .color(p.text),
                        )
                        .on_press(|s: &mut State| s.toggle_voice_deafen()),
                ),
        )
    } else {
        None
    };
    let mut panel = col().w_full().fill(p.panel).child(user_row).child(
        row().w_full().px(sc(8.0)).pb(sc(8.0)).child(
            el().key("panel-logout")
                .role("button")
                .label(tr("Log out"))
                .grow(1.0)
                .h(sc(28.0))
                .center()
                .radius(sc(4.0))
                .fill(p.danger.alpha(0.18))
                .hover(p.danger.alpha(0.3))
                .child(text(tr("Log out")).font(style(13.0, 600.0)).color(p.danger))
                .on_press(|s: &mut State| s.logout()),
        ),
    );
    if let Some(controls) = voice_controls {
        let (status, tone) = match s.voice_call.status() {
            None | Some(VoiceStatus::Connecting) => (tr("Voice connecting…").to_owned(), p.muted),
            Some(VoiceStatus::Connected | VoiceStatus::Speaking(..) | VoiceStatus::CameraFailed(_)) => (tr("Voice connected").to_owned(), p.green),
            Some(VoiceStatus::Retrying(why)) => (tf!("Voice reconnecting: {why}", why = why), p.danger),
            Some(VoiceStatus::Failed(why)) => (tf!("Voice failed: {why}", why = why), p.danger),
        };
        panel = panel
            .child(
                row()
                    .w_full()
                    .px(sc(8.0))
                    .pb(sc(4.0))
                    .child(
                        el().key("call-show")
                            .role("button")
                            .label(tr("Show the call"))
                            .w_full()
                            .radius(sc(4.0))
                            .hover(p.hover)
                            .child(text(status).font(style(12.0, 500.0)).color(tone).w_full().wrap())
                            .on_press(|s: &mut State| s.show_call(!s.call_shown())),
                    ),
            )
            .child(controls)
            .child(el().w_full().px(sc(8.0)).pb(sc(8.0)).child(video::call_buttons(s, p)));
    }
    col()
        .w(width)
        .h_full()
        .fill(p.side)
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
                .w_full()
                .grow(1.0)
                .shrink()
                .scroll(ScrollSpec::default())
                .child(list),
        )
        .child(panel)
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
        },
        p,
        height,
        lead,
        move |s: &mut State, tx: &mut Tx| s.open_channel(&id, tx),
    )
    .on_secondary_press({
        let id = ch.id.clone();
        move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.channel_menu(&id))
    });
    reading::prefetching(line, &ch.id)
}
