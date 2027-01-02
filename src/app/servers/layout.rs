//! Arranging the server list: order and folders, saved to the account.

use super::*;
use crate::proto::{Msg, Wire};
use settings_proto::Kind;

/// The server folders field of the general settings.
const FOLDERS: u32 = 14;

/// What is dragged in the server list.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) enum RailDrag {
    Server(String),
    Folder(u64),
}

fn encode(m: &mut Msg, folders: &[GuildFolder]) {
    m.clear(1);
    m.clear(2);
    let packed = |ids: &mut dyn Iterator<Item = &String>| -> Vec<u8> {
        ids.filter_map(|id| id.parse::<u64>().ok()).flat_map(u64::to_le_bytes).collect()
    };
    for f in folders {
        let mut v = Msg::default();
        v.set(1, Wire::Bytes(packed(&mut f.guild_ids.iter())));
        if let Some(id) = f.id {
            v.set_wrapped(2, Wire::Varint(id));
        }
        if let Some(name) = &f.name {
            v.set_wrapped(3, Wire::Bytes(name.clone().into_bytes()));
        }
        if let Some(color) = f.color {
            v.set_wrapped(4, Wire::Varint(color.into()));
        }
        m.push(1, Wire::Bytes(v.encode()));
    }
    // Older clients read the order from here.
    m.push(2, Wire::Bytes(packed(&mut folders.iter().flat_map(|f| &f.guild_ids))));
}

impl State {
    /// The layout with every server in it, as shown.
    fn full_layout(&self) -> Vec<GuildFolder> {
        folders::rail_items(self.guilds.list(), self.guilds.folders())
            .into_iter()
            .map(|item| match item {
                RailItem::Server(g) => GuildFolder { guild_ids: vec![g.id.clone()], ..Default::default() },
                RailItem::Folder { folder, members, .. } => GuildFolder {
                    guild_ids: members.iter().map(|g| g.id.clone()).collect(),
                    ..folder.clone()
                },
            })
            .collect()
    }

    fn save_layout(&mut self, change: impl FnOnce(&mut Vec<GuildFolder>)) {
        let mut layout = self.full_layout();
        change(&mut layout);
        layout.retain(|f| !f.guild_ids.is_empty());
        if self.change_synced(Kind::General, FOLDERS, |m| encode(m, &layout)) {
            self.set_guild_folders(layout);
        }
    }

    /// Takes a server out of wherever it is.
    fn pull(layout: &mut [GuildFolder], guild: &str) {
        for f in layout {
            f.guild_ids.retain(|g| g != guild);
        }
    }

    /// Moves a server or folder one place, a server in a folder only inside it.
    fn step_on_rail(&mut self, what: &RailDrag, down: bool) {
        let next = |at: usize| if down { at + 1 } else { at.wrapping_sub(1) };
        self.save_layout(|layout| {
            if let RailDrag::Server(g) = what
                && let Some(f) = layout.iter_mut().find(|f| f.id.is_some() && f.guild_ids.contains(g))
            {
                let at = f.guild_ids.iter().position(|x| x == g).unwrap_or(0);
                if next(at) < f.guild_ids.len() {
                    f.guild_ids.swap(at, next(at));
                }
                return;
            }
            let at = layout.iter().position(|f| match what {
                RailDrag::Folder(id) => f.id == Some(*id),
                RailDrag::Server(g) => f.guild_ids.contains(g),
            });
            if let Some(at) = at.filter(|at| next(*at) < layout.len()) {
                layout.swap(at, next(at));
            }
        });
    }

    fn step_items(what: RailDrag) -> [MenuItem; 2] {
        [(tr("Move up"), false), (tr("Move down"), true)].map(|(name, down)| {
            let what = what.clone();
            MenuItem::new(name, move |s, _| s.step_on_rail(&what, down))
        })
    }

    fn move_to_folder(&mut self, guild: &str, folder: Option<u64>) {
        self.save_layout(|layout| {
            let at = layout.iter().position(|f| f.guild_ids.iter().any(|g| g == guild)).unwrap_or(0);
            Self::pull(layout, guild);
            match folder.and_then(|id| layout.iter_mut().find(|f| f.id == Some(id))) {
                Some(f) => f.guild_ids.push(guild.to_owned()),
                None => layout.insert(at + 1, GuildFolder { guild_ids: vec![guild.to_owned()], ..Default::default() }),
            }
        });
    }

    fn edit_folder(&mut self, id: Option<u64>, guild: Option<String>, tx: &mut Tx) {
        let now = id.and_then(|id| self.guilds.folders().iter().find(|f| f.id == Some(id))).cloned().unwrap_or_default();
        let color = now.color.map(|c| format!("#{c:06x}")).unwrap_or_default();
        let fields = vec![
            Field::text("name", tr("Folder name"), now.name.as_deref().unwrap_or_default()),
            Field::text("color", tr("Colour, like #5865f2"), &color),
        ];
        let title = if id.is_some() { tr("Edit folder") } else { tr("New folder") };
        self.open_dialog(Dialog::new(title, tr("Save"), fields, move |s, v, _| {
            let typed = v.text("color").trim();
            let color = people::profile::parse_color(typed);
            if color.is_none() && !typed.is_empty() {
                return s.dialog_error(tr("Write the colour as # and six hex digits."));
            }
            let name = Some(v.text("name").trim().to_owned()).filter(|n| !n.is_empty());
            let guild = guild.clone();
            s.close_dialog();
            s.save_layout(|layout| {
                if let Some(guild) = guild {
                    let at = layout.iter().position(|f| f.guild_ids.contains(&guild)).unwrap_or(0);
                    Self::pull(layout, &guild);
                    // Ids only need to differ from the other folders' ids.
                    let new = u64::from(chrono::Utc::now().timestamp_subsec_nanos()) + 1;
                    layout.insert(at, GuildFolder { id: Some(new), name, color, guild_ids: vec![guild] });
                } else if let Some(f) = layout.iter_mut().find(|f| f.id == id) {
                    f.name = name;
                    f.color = color;
                }
            });
        }), tx);
    }

    pub(super) fn layout_items(&self, guild: &str, items: &mut Vec<MenuItem>) {
        let inside = self.guilds.folders().iter().find(|f| f.id.is_some() && f.guild_ids.iter().any(|g| g == guild));
        let g = guild.to_owned();
        let mut sub = vec![MenuItem::new(tr("New folder"), move |s, tx| s.edit_folder(None, Some(g.clone()), tx))];
        for f in self.guilds.folders().iter().filter(|f| f.id.is_some() && inside.is_none_or(|i| i.id != f.id)) {
            let (g, id) = (guild.to_owned(), f.id);
            let name = f.name.clone().unwrap_or_else(|| tr("Unnamed folder").into());
            sub.push(MenuItem::new(name, move |s, _| s.move_to_folder(&g, id)));
        }
        if inside.is_some() {
            let g = guild.to_owned();
            sub.push(MenuItem::new(tr("Out of the folder"), move |s, _| s.move_to_folder(&g, None)));
        }
        items.extend(Self::step_items(RailDrag::Server(guild.to_owned())));
        items.push(MenuItem::sub(tr("Move to folder"), sub));
    }

    pub(in crate::app) fn folder_menu(&self, id: u64) -> Vec<MenuItem> {
        let [up, down] = Self::step_items(RailDrag::Folder(id));
        vec![
            MenuItem::new(tr("Edit folder"), move |s, tx| s.edit_folder(Some(id), None, tx)),
            up,
            down,
            MenuItem::danger(tr("Delete folder"), move |s, _| {
                s.save_layout(|layout| {
                    let Some(at) = layout.iter().position(|f| f.id == Some(id)) else { return };
                    let alone = |g| GuildFolder { guild_ids: vec![g], ..Default::default() };
                    let members = layout.remove(at).guild_ids.into_iter().map(alone);
                    layout.splice(at..at, members);
                })
            }),
        ]
    }

    /// Puts what was dragged before `target`, or a server into a folder dropped on.
    pub(in crate::app) fn drop_on_rail(&mut self, dragged: &RailDrag, target: &RailDrag) {
        if dragged == target {
            return;
        }
        self.save_layout(|layout| match (dragged, target) {
            (RailDrag::Server(g), RailDrag::Folder(id)) => {
                Self::pull(layout, g);
                if let Some(f) = layout.iter_mut().find(|f| f.id == Some(*id)) {
                    f.guild_ids.push(g.clone());
                }
            }
            (RailDrag::Server(g), RailDrag::Server(before)) => {
                Self::pull(layout, g);
                let Some(at) = layout.iter().position(|f| f.guild_ids.contains(before)) else { return };
                if layout[at].id.is_some() {
                    let i = layout[at].guild_ids.iter().position(|x| x == before).unwrap_or(0);
                    layout[at].guild_ids.insert(i, g.clone());
                } else {
                    layout.insert(at, GuildFolder { guild_ids: vec![g.clone()], ..Default::default() });
                }
            }
            (RailDrag::Folder(id), target) => {
                let Some(from) = layout.iter().position(|f| f.id == Some(*id)) else { return };
                let folder = layout.remove(from);
                let at = layout.iter().position(|f| match target {
                    RailDrag::Folder(t) => f.id == Some(*t),
                    RailDrag::Server(g) => f.guild_ids.contains(g),
                });
                layout.insert(at.unwrap_or(layout.len()), folder);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    fn shape(s: &State) -> Vec<(Option<String>, Vec<String>)> {
        s.full_layout().into_iter().map(|f| (f.name, f.guild_ids)).collect()
    }

    #[test]
    fn folders_are_made_filled_reordered_and_deleted_on_the_account() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        settings_proto::set_for_test(&mut s, Kind::General, Msg::default());
        s.set_guild_folders(Vec::new());
        let ids: Vec<String> = s.guilds.list().iter().map(|g| g.id.clone()).collect();
        assert!(ids.len() >= 3);
        s.edit_folder(None, Some(ids[0].clone()), &mut tx);
        s.submit_dialog(&mut tx);
        let id = s.guilds.folders()[0].id.unwrap();
        s.drop_on_rail(&RailDrag::Server(ids[2].clone()), &RailDrag::Folder(id));
        assert_eq!(shape(&s)[0].1, [ids[0].clone(), ids[2].clone()]);
        // What was sent decodes to the same layout.
        let mut sent = None;
        while let Some((_, r)) = testing::next_call(&mut rx) {
            sent = r.body.unwrap()["settings"].as_str().map(str::to_owned);
        }
        assert_eq!(folders::from_settings_proto(&sent.unwrap(), true).unwrap(), s.guilds.folders());
        s.drop_on_rail(&RailDrag::Folder(id), &RailDrag::Server(ids[1].clone()));
        s.drop_on_rail(&RailDrag::Server(ids[1].clone()), &RailDrag::Server(ids[2].clone()));
        assert_eq!(shape(&s)[0].1, [ids[0].clone(), ids[1].clone(), ids[2].clone()]);
        // The menu moves without dragging, and stops at the ends.
        s.step_on_rail(&RailDrag::Server(ids[1].clone()), false);
        assert_eq!(shape(&s)[0].1, [ids[1].clone(), ids[0].clone(), ids[2].clone()]);
        s.step_on_rail(&RailDrag::Server(ids[1].clone()), false);
        assert_eq!(shape(&s)[0].1[0], ids[1]);
        s.move_to_folder(&ids[1], None);
        assert_eq!(shape(&s)[1].1, [ids[1].clone()]);
        s.step_on_rail(&RailDrag::Folder(id), true);
        assert_eq!(shape(&s)[0].1, [ids[1].clone()]);
        s.folder_menu(id)[3].run(&mut s, &mut tx);
        assert!(s.guilds.folders().iter().all(|f| f.id.is_none()));
        assert_eq!(shape(&s).len(), s.guilds.list().len());
    }
}
