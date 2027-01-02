use crate::app::*;

pub(in crate::app) fn status_color(status: &str, p: &Pal) -> Color {
    match status {
        "online" => p.green,
        "idle" => c("#f0b232"),
        "dnd" => c("#f23f42"),
        _ => p.muted,
    }
}

/// The online-members panel: group headers and members, stopping at the offline group.
// Kept out of line so `benches/view_instructions.rs` can count its instructions alone.
#[inline(never)]
pub(in crate::app) fn members_view(s: &State, p: &Pal, width: f32) -> Option<El> {
    let guild = s.location.guild.as_deref().filter(|g| *g != DMS && *g != FRIENDS)?;
    // Members are asked for by channel, so none come before one is open.
    if s.location.channel.is_none() || !crate::config::get().show_members {
        return None;
    }
    let list = match s.guilds.members(guild) {
        // A heading's height and the gap under it, then rows as they will be.
        None => col().w_full().padding(sc(8.0)).pt(sc(30.0) + style(12.0, 600.0).line_px()).child(ghost_people(tr("Loading members…"), 42.0, 2.0, p)),
        Some(items) => {
            let shown = items
                .iter()
                .position(|item| matches!(item, MemberItem::Group { id, .. } if id == "offline"))
                .filter(|_| !s.local.show_offline)
                .unwrap_or(items.len());
            let (keys, rows, colors) = (guild.to_owned(), guild.to_owned(), p.clone());
            // Only rows near the viewport are built; big servers list thousands online.
            arrow_list(col())
                .key("member-rows")
                .w_full()
                .padding(sc(8.0))
                .gap(sc(2.0))
                .growth(rune::GrowthSpec::default())
                .virtual_rows(
                    shown,
                    sc(44.0),
                    move |s: &State, i| match s.guilds.members(&keys).and_then(|items| items.get(i)) {
                        Some(MemberItem::Member { user, .. }) => user.id.as_str().into(),
                        Some(MemberItem::Group { id, .. }) => format!("group-{id}").into(),
                        None => format!("gone-{i}").into(),
                    },
                    move |s: &State, i| match s.guilds.members(&rows).and_then(|items| items.get(i)) {
                        Some(item) => member_row(s, &rows, item, &colors),
                        None => el(),
                    },
                )
        }
    };
    Some(
        col()
            .role("complementary")
            .label(tr("Members"))
            .w(width)
            .h_full()
            .fill(p.side)
            .child(
                row()
                    .w_full()
                    .h(sc(48.0))
                    .px(sc(16.0))
                    .center_y()
                    .child(text(tr("Members")).font(style(16.0, 700.0)).color(p.text).grow(1.0))
                    .child(icons::icon_button(
                        "show-offline",
                        tr("Show offline members"),
                        &icons::PEOPLE,
                        s.local.show_offline,
                        p,
                        |s, _| s.local.show_offline = !s.local.show_offline,
                    )),
            )
            .child(divider(p.edge))
            .child(
                col()
                    .key("member-list")
                    .w_full()
                    .grow(1.0)
                    .shrink()
                    .scroll(ScrollSpec::default())
                    .child(list)
                    .slim_bar(p),
            ),
    )
}

/// One line of the members panel: a group header or a member.
// Out of line for `benches/view_instructions.rs`: rows build during layout, outside `view`.
#[inline(never)]
fn member_row(s: &State, guild: &str, item: &MemberItem, p: &Pal) -> El {
    match item {
        MemberItem::Group { id, count } => {
            let name = match id.as_str() {
                "online" => tr("Online").to_owned(),
                "offline" => tr("Offline").to_owned(),
                role => s.role(role).map_or_else(|| tr("Members").to_owned(), |r| r.name.clone()),
            };
            text(format!("{name} — {count}"))
                .font(style(12.0, 600.0))
                .color(p.muted)
                .px(sc(8.0))
                .pt(sc(16.0))
                .pb(sc(4.0))
        }
        MemberItem::Member { user, .. } => {
            let profile = user.clone();
            keyed(row())
                .role("button")
                .label(tf!("View {display}'s profile", display = user.display()))
                .description(s.doing(&user.id).unwrap_or_else(|| people::status::label(s.status_of(&user.id))))
                .w_full()
                .h(sc(42.0))
                .px(sc(8.0))
                .gap(sc(12.0))
                .center_y()
                .radius(sc(8.0))
                .reacts(p.hover)
                .children(people::flair::nameplate(s, user))
                .child(people::status::face(s, user, 32.0, p))
                .child(people::status::name_and_doing(
                    user.display(),
                    s.doing(&user.id),
                    s.role_color(guild, &user.id).map_or(p.muted, |c| p.legible(c)),
                    p,
                ))
                .children(people::flair::tag(s, user, p))
                .on_press(move |s: &mut State, tx: &mut Tx| s.show_profile_at(profile.clone(), tx))
                .on_secondary_press({
                    let user = user.clone();
                    move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.user_menu(&user))
                })
        }
    }
}
