use super::NavMetrics;
use crate::app::*;

impl State {
    pub fn toggle_folder(&mut self, id: u64) {
        self.guilds.toggle_folder(id);
    }
}

/// A rail tile beside its pill: tall when selected, short when unread.
fn rail_row(tile: El, selected: bool, unread: bool, badge: u64, p: &Pal) -> El {
    let mark = el()
        .w(sc(4.0))
        .h(sc(if selected {
            40.0
        } else if unread {
            8.0
        } else {
            0.0
        }))
        .radius(sc(2.0))
        .fill(p.text);
    // Pictures cover a fill, so the pill answers the pointer for every tile.
    let pointed = (!selected).then(|| {
        el().pin(Some(0.0), Some(sc(if unread { -6.0 } else { -10.0 })), None, None)
            .size(sc(4.0), sc(20.0))
            .radius(sc(2.0))
            .fill(p.text)
            .group_opacity(0.0, 1.0)
    });
    let mark = mark.children(pointed);
    row()
        .hover_group()
        .w_full()
        .center_y()
        .gap(sc(12.0))
        .child(mark)
        .child(el().child(tile).children(notify::badge_view(badge).map(|b| {
            el().pin(None, None, Some(-sc(4.0)), Some(-sc(4.0))).child(b)
        })))
}

fn ready_icon<'a>(s: &'a State, g: &Guild) -> Option<&'a Image> {
    g.icon_url()
        .and_then(|url| s.assets.images.get(&url))
        .filter(|img| img.is_ready() && img.error().is_none())
}

/// Has a server's icon fetched when its tile comes into view.
fn wanting_icon(tile: El, guild: &str) -> El {
    let guild = guild.to_owned();
    tile.on_visible(move |s: &mut State, on, _: &mut Tx| {
        if on {
            s.guilds.set_visible(&guild, true);
            s.request_images();
        } else {
            s.guilds.set_visible(&guild, false);
        }
    })
}

/// A 16 px server icon inside a closed folder.
fn mini_icon(s: &State, g: &Guild, p: &Pal) -> El {
    let tile = el().size(sc(16.0), sc(16.0)).radius(sc(5.0)).fill(p.chat);
    let tile = match ready_icon(s, g) {
        Some(img) => tile.pixels_fit(img.pixels(), SurfaceFit::Fill),
        None => tile.center().child(
            text(g.name.chars().take(1).collect::<String>())
                .font(style(10.0, 700.0))
                .color(p.text),
        ),
    };
    wanting_icon(tile, &g.id)
}

/// A server folder: closed, a tile of its first four icons that carries their unread state;
/// open, a tinted column with a folder tile over each server.
fn folder_view(
    s: &State,
    p: &Pal,
    id: u64,
    folder: &GuildFolder,
    members: &[&Guild],
    server: impl Fn(&Guild) -> El,
    m: NavMetrics,
) -> El {
    let open = s.guilds.open_folders().contains(&id);
    let color = folder.color.map_or(p.blurple, rgb);
    let name = match &folder.name {
        Some(name) => name.clone(),
        None => members
            .iter()
            .map(|g| g.name.as_str())
            .collect::<Vec<_>>()
            .join(", "),
    };
    let glyph = if open {
        col()
            .child(el().w(sc(10.0)).h(sc(4.0)).radius(sc(1.0)).fill(color))
            .child(el().w(sc(24.0)).h(sc(16.0)).radius(sc(3.0)).fill(color))
    } else {
        col()
            .gap(sc(2.0))
            .children(members.chunks(2).take(2).map(|pair| {
                row()
                    .gap(sc(2.0))
                    .children(pair.iter().map(|g| mini_icon(s, g, p)))
            }))
    };
    let channels = || {
        members
            .iter()
            .flat_map(|g| s.channels.get(&g.id).into_iter().flatten())
    };
    let here = !open && members.iter().any(|g| s.location.guild.as_deref() == Some(g.id.as_str()));
    let unread = !open && channels().any(|c| s.has_unread(c));
    let badge = if open { 0 } else { members.iter().map(|g| s.guild_badge(&g.id)).sum() };
    let tile = keyed(el())
        .key(format!("folder-{id}"))
        .role("button")
        .label(access::state_label(&tf!("Folder {name}", name = name), unread, badge, false))
        .focus_selected(here)
        .expanded(open)
        .size(sc(40.0), sc(40.0))
        .radius(sc(12.0))
        .center()
        .fill(color.alpha(0.3))
        .reacts(color.alpha(0.3))
        .on_press(move |s: &mut State| s.toggle_folder(id))
        .on_secondary_press(move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.folder_menu(id)))
        .on_drag_payload(move |_: &State| Some(rune::DragPayload::new(servers::RailDrag::Folder(id))))
        .drag_preview_label(tr("Folder"))
        .on_payload_drop(move |s: &mut State, payload, _, _| {
            if let Some(d) = payload.downcast_ref::<servers::RailDrag>() {
                s.drop_on_rail(d, &servers::RailDrag::Folder(id));
            }
        })
        .child(glyph);
    let header = rail_row(tile, here, unread, badge, p);
    if !open {
        return header;
    }
    col()
        .w_full()
        .py(m.folder_pad)
        .gap(m.rail_gap)
        .radius(sc(12.0))
        .fill(color.alpha(0.12))
        .child(header)
        .children(members.iter().map(|g| server(g)))
}

pub(in crate::app) fn rail_view(s: &State, p: &Pal, width: f32) -> El {
    // Where the chat and rail colours match (AMOLED), tiles need their own shade to show.
    let tile_fill = if p.chat == p.rail { p.composer } else { p.chat };
    let btn = |id: &str,
               label: &str,
               icon: Option<&Image>,
               selected: bool,
               unread: bool,
               badge: u64| {
        let picked = id.to_owned();
        let tile = keyed(el())
            .key(format!("guild-{id}"))
            .role("button")
            .label(access::state_label(label, unread, badge, s.is_muted(id)))
            .a11y_selected(selected)
            .focus_selected(selected)
            .size(sc(40.0), sc(40.0))
            .radius(sc(12.0))
            .press_scale(0.95)
            .on_press(move |s: &mut State, tx: &mut Tx| s.pick_guild(&picked, tx));
        let tile = if id == DMS {
            tile
        } else {
            let id = id.to_owned();
            let here = servers::RailDrag::Server(id.clone());
            let dragged = here.clone();
            tile.on_secondary_press(move |s: &mut State, at, _: &mut Tx| {
                s.open_menu(at, s.guild_menu(&id))
            })
            .on_drag_payload(move |_: &State| Some(rune::DragPayload::new(dragged.clone())))
            .drag_preview_label(label.to_owned())
            .on_payload_drop(move |s: &mut State, payload, _, _| {
                if let Some(d) = payload.downcast_ref::<servers::RailDrag>() {
                    s.drop_on_rail(d, &here);
                }
            })
        };
        let tile = if id == DMS { tile } else { wanting_icon(tile, id) };
        let tile = match icon {
            Some(img) => tile.fill(tile_fill).pixels_fit(img.pixels(), SurfaceFit::Fill),
            None => {
                let initial = match id {
                    DMS => "DM".to_owned(),
                    _ => initials(label),
                };
                tile.center()
                    .fill(if selected { p.blurple } else { tile_fill })
                    .reacts_deep(p.blurple)
                    .hover_group_pointer()
                    .child(
                        text(initial)
                            .font(style(if id == DMS { 14.0 } else { 16.0 }, 600.0))
                            .color(if selected { Color::WHITE } else { p.text })
                            .group_color(Color::WHITE),
                    )
            }
        };
        rail_row(tile, selected, unread, badge, p)
    };
    let server = |g: &Guild| {
        let chans = s.channels.get(&g.id).unwrap_or_default();
        btn(
            &g.id,
            &g.name,
            ready_icon(s, g),
            s.location.guild.as_deref() == Some(g.id.as_str()),
            chans.iter().any(|c| s.has_unread(c)),
            s.guild_badge(&g.id),
        )
    };
    let m = NavMetrics::current();
    let mut rail = arrow_list(col())
        .key("rail")
        .role("navigation")
        .label(tr("Servers"))
        .w(width)
        .h_full()
        .py(m.rail_pad)
        .gap(m.rail_gap)
        .fill(p.rail)
        .scroll(ScrollSpec::default());
    rail = rail.child(btn(
        DMS,
        tr("Direct Messages"),
        None,
        matches!(s.location.guild.as_deref(), Some(DMS | FRIENDS)),
        s.dms_unread(),
        s.dms_badge(),
    ));
    rail = rail.child(
        row()
            .w_full()
            .center()
            .child(el().w(sc(32.0)).h(sc(2.0)).radius(sc(1.0)).fill(p.hover)),
    );
    for item in folders::rail_items(s.guilds.list(), s.guilds.folders()) {
        rail = rail.child(match item {
            RailItem::Server(g) => server(g),
            RailItem::Folder {
                id,
                folder,
                members,
            } => folder_view(s, p, id, folder, &members, server, m),
        });
    }
    if s.session.me.is_some() {
        let tile = el()
            .key("add-server")
            .role("button")
            .label(tr("Join or create a server"))
            .help(tr("Join or create a server"))
            .has_popup(rune::HasPopup::Menu)
            .focusable(true)
            .keyboard_focus_only()
            .size(sc(40.0), sc(40.0))
            .center()
            .radius(sc(12.0))
            .fill(tile_fill)
            .reacts(p.selected)
            .child(rune::icon(&icons::PLUS, sc(20.0)).color(p.green))
            .on_press(|s: &mut State, tx: &mut Tx| s.open_menu_from("add-server", s.add_server_menu(), tx));
        rail = rail.child(rail_row(tile, false, false, 0, p));
    }
    rail
}
