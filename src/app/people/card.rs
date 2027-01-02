//! Someone's profile: a popout beside what was pressed, or the full card in the middle of the window.

use super::*;
use crate::app::dialog::{Tone, button};

/// Sizes before scale.
struct Look {
    width: f32,
    banner: f32,
    face: f32,
}

const POPOUT: Look = Look { width: 300.0, banner: 84.0, face: 72.0 };
const FULL: Look = Look { width: 480.0, banner: 132.0, face: 92.0 };
/// Kept clear around the card.
const EDGE: f32 = 8.0;

impl State {
    /// Opens the popout beside the press, or the full card when a key was used.
    pub(in crate::app) fn show_profile_at(&mut self, user: User, tx: &mut Tx) {
        self.show_profile(user);
        self.people.profile_at = tx.press_point().map(|e| e.window());
        if self.people.profile_at.is_none() {
            tx.focus_when_shown("profile-close", true);
        }
    }

    pub(in crate::app) fn expand_profile(&mut self) {
        self.people.profile_at = None;
    }
}

pub(in crate::app) fn profile_view(s: &State, dark: bool, [width, height]: [f32; 2]) -> El {
    let p = pal(crate::config::get().theme, dark);
    let Some(user) = s.people.profile() else {
        return el();
    };
    let at = s.people.profile_at;
    let look = if at.is_some() { POPOUT } else { FULL };
    let margin = sc(EDGE) * 2.0;
    let card = col()
        .key("profile-card")
        .role("group")
        .w(sc(look.width).min(width - margin))
        .max_h(height - margin)
        .radius(sc(10.0))
        .fill(p.side)
        .border(1.0, p.hover)
        .child(
            col()
                .w_full()
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(header(s, user, &look, at.is_some(), &p))
                .child(details(s, user, at.is_some(), &p))
                .slim_bar(&p),
        )
        .on_background_press(|_: &mut State| {});
    let overlay = col()
        .key("profile-overlay")
        .role("dialog")
        .label(tf!("{name}'s profile", name = user.display()))
        .modal_trap()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .on_press(|s: &mut State| s.close_profile());
    match at {
        Some(at) => popup(overlay).child(card.anchored_rect_fit([at.x, at.y, 0.0, 0.0], rune::Side::Right, rune::Align::Start, sc(EDGE))),
        None => fading(overlay).center().fill(Color::BLACK.alpha(0.58)).child(dialog_card(card)),
    }
}

/// The banner with the avatar over its lower edge, and the actions on it.
fn header(s: &State, user: &User, look: &Look, popout: bool, p: &Pal) -> El {
    let banner = el().w_full().h(sc(look.banner)).radius(sc(10.0)).pin(Some(0.0), Some(0.0), Some(0.0), None);
    let banner = match user.banner_url().and_then(|url| s.assets.images.get(&url)) {
        Some(img) => banner.pixels_fit(img.pixels(), SurfaceFit::Fill),
        None => banner.fill(user.accent_color.map_or(p.blurple, rgb)),
    };
    let ring = look.face + 12.0;
    let face = el()
        .pin(Some(sc(12.0)), Some(sc(look.banner - ring / 2.0)), None, None)
        .size(sc(ring), sc(ring))
        .radius(sc(ring / 2.0))
        .fill(p.side)
        .center()
        .child(status::face(s, user, look.face, p));
    let face = if popout {
        face.key("profile-expand")
            .swells()
            .role("button")
            .label(tr("View full profile"))
            .help(tr("View full profile"))
            .focusable(true)
            .on_press(|s: &mut State| s.expand_profile())
    } else {
        face
    };
    let round = |key: &str, label: &str, glyph: &'static rune::Icon| {
        el().key(key.to_owned())
            .role("button")
            .label(label.to_owned())
            .help(label.to_owned())
            .focusable(true)
            .focus_ring(sc(2.0), -sc(2.0), Color::WHITE)
            .size(sc(32.0), sc(32.0))
            .center()
            .radius(sc(16.0))
            .over_picture(0.55)
            .child(rune::icon(glyph, sc(18.0)).color(Color::WHITE))
    };
    let more = user.clone();
    let top = row()
        .pin(None, Some(sc(12.0)), Some(sc(12.0)), None)
        .gap(sc(8.0))
        .child(round("profile-more", tr("More"), &icons::MORE).on_press(move |s: &mut State, tx: &mut Tx| {
            s.open_menu_from("profile-more", s.user_menu(&more), tx)
        }))
        .child(round("profile-close", tr("Close profile"), &icons::CLOSE).on_press(|s: &mut State| s.close_profile()));
    el().w_full().h(sc(look.banner + ring / 2.0)).child(banner).child(face).child(top)
}

fn details(s: &State, user: &User, popout: bool, p: &Pal) -> El {
    let profile = user.profile.as_deref();
    let tag = user.discriminator.as_deref().filter(|d| !d.is_empty() && *d != "0").map(|d| format!("#{d}")).unwrap_or_default();
    let pronouns = profile.map(|d| d.pronouns.as_str()).filter(|t| !t.is_empty()).map(|t| format!(" • {t}")).unwrap_or_default();
    let small = |t: String| text(t).font(style(13.0, 400.0)).color(p.muted).w_full().wrap();
    let mut out = col()
        .w_full()
        .px(sc(16.0))
        .pt(sc(8.0))
        .pb(sc(16.0))
        .gap(sc(12.0))
        .child(
            col()
                .w_full()
                .gap(sc(2.0))
                .child(text(user.display().to_owned()).font(style(20.0, 700.0)).color(p.text).w_full().wrap())
                .child(text(format!("{}{tag}{pronouns}", user.username)).font(style(14.0, 400.0)).color(p.body).w_full().wrap())
                .children(flair::tag(s, user, p).map(|tag| row().pt(sc(4.0)).child(tag))),
        );
    if let Some(shared) = profile.and_then(shared_line) {
        out = out.child(if popout {
            small(shared)
                .radius(sc(3.0))
                .reacts(p.hover)
                .key("profile-mutual")
                .role("button")
                .label(tr("View full profile"))
                .focusable(true)
                .on_press(|s: &mut State| s.expand_profile())
        } else {
            small(shared)
        });
    }
    if !popout {
        out = out.child(row().child(main_action(s, user, p)));
    }
    if let Some(bio) = user.bio.as_deref().filter(|b| !b.trim().is_empty()) {
        out = out.child(text(bio.to_owned()).font(style(14.0, 400.0)).color(p.body).w_full().wrap());
    }
    if s.people.profile_loading() {
        out = out.child(ghost_section(tr("Loading profile details…"), p));
    } else if let Some(error) = s.people.profile_error() {
        let user = user.clone();
        out = out.child(failed("profile-retry", tf!("Profile details unavailable: {error}", error = error), p, move |s, _| {
            let at = s.people.profile_at;
            s.show_profile(user.clone());
            s.people.profile_at = at;
        }));
    }
    let join = party::profile_actions(s, user, p);
    let lines: Vec<&String> = s.presence(&user.id).into_iter().flat_map(|presence| presence.lines_beside_song()).collect();
    if !lines.is_empty() || !join.is_empty() {
        out = out.child(
            col()
                .w_full()
                .padding(sc(10.0))
                .gap(sc(4.0))
                .radius(sc(8.0))
                .fill(p.panel)
                .children(lines.into_iter().map(|l| text(l.clone()).font(style(13.0, 500.0)).color(p.body).w_full().wrap()))
                .children(join),
        );
    }
    out = out.children(listen::song_view(s, user, p));
    if !popout && let Some(day) = profile::created(&user.id) {
        out = out.child(section(tr("Member since"), small(day), p));
    }
    if let Some(d) = profile {
        if !d.roles.is_empty() {
            let mut roles: Vec<_> = d.roles.iter().collect();
            roles.sort_by_key(|r| std::cmp::Reverse(r.position));
            out = out.child(section(tr("Roles"), chips(roles.into_iter().map(|r| role_chip(r, p))), p));
        }
        if !popout {
            out = out.children(more_details(s, d, p));
        }
    }
    if popout {
        return out.child(main_action(s, user, p).w_full());
    }
    out.children(profile::note_view(s, user, p).map(|note| section(tr("Note (only visible to you)"), note, p)))
}

/// What the full card adds to the popout.
fn more_details(s: &State, d: &crate::model::ProfileDetails, p: &Pal) -> Vec<El> {
    let small = |t: String| text(t).font(style(13.0, 400.0)).color(p.muted).w_full().wrap();
    let mut out = Vec::new();
    if !d.badges.is_empty() {
        out.push(section(tr("Badges"), small(d.badges.join(", ")), p));
    }
    if !d.connections.is_empty() {
        let lines = d.connections.iter().map(|(kind, name)| small(format!("{kind}: {name}")));
        out.push(section(tr("Connections"), col().w_full().gap(sc(4.0)).children(lines), p));
    }
    // A server we have since left has no name to show.
    let servers: Vec<&Guild> = d.mutual_guilds.iter().filter_map(|id| s.guilds.get(id)).collect();
    if !servers.is_empty() {
        let list = chips(servers.into_iter().map(|g| {
            let id = g.id.clone();
            button(format!("mutual-server-{id}"), &g.name, Tone::Plain, p, move |s, tx| {
                s.close_profile();
                s.visit_guild(&id, tx)
            })
        }));
        out.push(section(tr("Mutual servers"), list, p));
    }
    if !d.mutual_friends.is_empty() {
        let list = chips(d.mutual_friends.iter().map(|u| {
            let friend = u.clone();
            button(format!("mutual-{}", u.id), u.display(), Tone::Plain, p, move |s, _| s.show_profile(friend.clone()))
        }));
        out.push(section(tr("Mutual friends"), list, p));
    }
    out
}

fn section(title: &str, body: El, p: &Pal) -> El {
    col().w_full().gap(sc(6.0)).child(text(title.to_owned()).font(style(12.0, 600.0)).color(p.text)).child(body)
}

fn chips(items: impl Iterator<Item = El>) -> El {
    row().w_full().flex_wrap().gap(sc(4.0)).children(items.map(|chip| chip.max_w_full()))
}

fn role_chip(role: &crate::model::GuildRole, p: &Pal) -> El {
    row()
        .h(sc(24.0))
        .px(sc(8.0))
        .gap(sc(6.0))
        .center_y()
        .radius(sc(4.0))
        .fill(p.panel)
        .child(el().size(sc(10.0), sc(10.0)).radius(sc(5.0)).fill(if role.color == 0 { p.muted } else { rgb(role.color) }))
        .child(text(role.name.clone()).font(style(12.0, 500.0)).color(p.text).shrink().min_w(0.0).max_lines(1))
}

/// "7 mutual friends • 3 mutual servers".
fn shared_line(d: &crate::model::ProfileDetails) -> Option<String> {
    let friends = match d.mutual_friends.len() {
        0 => None,
        1 => Some(tr("1 mutual friend").to_owned()),
        count => Some(tf!("{count} mutual friends", count = count)),
    };
    let servers = match d.mutual_guilds.len() {
        0 => None,
        1 => Some(tr("1 mutual server").to_owned()),
        count => Some(tf!("{count} mutual servers", count = count)),
    };
    let both: Vec<String> = friends.into_iter().chain(servers).collect();
    (!both.is_empty()).then(|| both.join(" • "))
}

fn main_action(s: &State, user: &User, p: &Pal) -> El {
    if s.is_me(&user.id) {
        return button("profile-edit", tr("Edit profile"), Tone::Primary, p, |s, _| {
            s.close_profile();
            s.edit_profile(None)
        });
    }
    let target = user.clone();
    button("profile-message", tr("Message"), Tone::Primary, p, move |s, tx| {
        s.close_profile();
        s.open_dm_for(&target, tx)
    })
}

/// A profile with everything on it, and names too long for one line.
pub(in crate::app) fn scene_profile_full(s: &mut State) {
    scene_profile(s);
    let mut user = s.people.profile().expect("scene profile").clone();
    user.global_name = Some("Bobby Featherstonehaugh-Cholmondeley of the Northern Reaches".into());
    let role = |name: &str, color, position| crate::model::GuildRole { name: name.into(), color, position, ..Default::default() };
    user.profile = Some(Box::new(crate::model::ProfileDetails {
        roles: vec![
            role("tea time", 0x9b59b6, 1),
            role("admin", 0xe91e63, 9),
            role("moderators", 0x2ecc71, 5),
            role("A role whose name is far longer than any card could ever show on one line", 0, 2),
        ],
        mutual_guilds: vec!["100".into(), "200".into()],
        pronouns: "he/him".into(),
        badges: vec!["Early Supporter".into()],
        connections: vec![("github".into(), "bob_builds".into())],
        mutual_friends: vec![demo_user("8", "Cleo"), demo_user("31", "Dana")],
    }));
    s.people.notes.insert(user.id.clone(), String::new());
    let id = user.id.clone();
    let request = s.people.open_profile(user.clone());
    s.people.profile_loaded(&id, request, user);
    let busy = status::Presence { status: "dnd".into(), lines: vec!["Playing Minecraft".into()], ..Default::default() };
    s.people.presences.insert(id, busy);
}

pub(in crate::app) fn scene_profile_popout(s: &mut State) {
    scene_profile_full(s);
    s.people.profile_at = Some(rune::PointerPress { x: 330.0, y: 90.0 });
}
