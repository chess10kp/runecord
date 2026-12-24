//! Server folders, from the `PreloadedUserSettings` protobuf Discord sends a user account
//! (`user_settings_proto` in READY, `USER_SETTINGS_PROTO_UPDATE` later). Only the folder
//! subtree is decoded.

use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::model::Guild;

/// One entry of the server list: a folder, or a server outside any (`id` is `None`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GuildFolder {
    pub id: Option<u64>,
    pub name: Option<String>,
    /// 0xRRGGBB.
    pub color: Option<u32>,
    pub guild_ids: Vec<String>,
}

/// A row of the server rail.
#[derive(Debug, PartialEq)]
pub enum RailItem<'a> {
    Server(&'a Guild),
    Folder {
        id: u64,
        folder: &'a GuildFolder,
        /// The folder's servers that the account is still in; never empty.
        members: Vec<&'a Guild>,
    },
}

/// The server list layout in a base64 settings proto. `None` when it is unreadable, or is a
/// partial update that leaves the folders alone.
pub fn from_settings_proto(proto: &str, partial: bool) -> Option<Vec<GuildFolder>> {
    let bytes = STANDARD.decode(proto).ok()?;
    let mut folders = None;
    for_each_field(&bytes, |number, value| {
        // PreloadedUserSettings.guild_folders
        if let (14, Field::Bytes(layout)) = (number, value) {
            folders = Some(decode_layout(layout)?);
        }
        Some(())
    })?;
    match folders {
        Some(folders) => Some(folders),
        None => (!partial).then(Vec::new),
    }
}

/// Puts `guilds` in server-list order, as Discord's client does: servers the layout doesn't
/// know yet (just joined) first, then the layout's order, which keeps folder members together.
pub fn arrange(guilds: &mut [Guild], folders: &[GuildFolder]) {
    let mut position: HashMap<&str, usize> = HashMap::new();
    for (i, id) in folders.iter().flat_map(|f| &f.guild_ids).enumerate() {
        position.entry(id).or_insert(i + 1);
    }
    guilds.sort_by_key(|g| position.get(g.id.as_str()).copied().unwrap_or(0));
}

/// Groups [`arrange`]d guilds into rail rows.
pub fn rail_items<'a>(guilds: &'a [Guild], folders: &'a [GuildFolder]) -> Vec<RailItem<'a>> {
    let mut items: Vec<RailItem> = Vec::with_capacity(guilds.len());
    for guild in guilds {
        let found = folders
            .iter()
            .find(|f| f.id.is_some() && f.guild_ids.contains(&guild.id))
            .and_then(|f| Some((f.id?, f)));
        match (found, items.last_mut()) {
            (
                Some((id, _)),
                Some(RailItem::Folder {
                    id: last, members, ..
                }),
            ) if *last == id => members.push(guild),
            (Some((id, folder)), _) => items.push(RailItem::Folder {
                id,
                folder,
                members: vec![guild],
            }),
            (None, _) => items.push(RailItem::Server(guild)),
        }
    }
    items
}

fn decode_layout(layout: &[u8]) -> Option<Vec<GuildFolder>> {
    let mut folders = Vec::new();
    for_each_field(layout, |number, value| {
        // GuildFolders.folders; the deprecated guild_positions repeats the same order.
        if let (1, Field::Bytes(folder)) = (number, value) {
            folders.push(decode_folder(folder)?);
        }
        Some(())
    })?;
    Some(folders)
}

fn decode_folder(bytes: &[u8]) -> Option<GuildFolder> {
    let mut folder = GuildFolder::default();
    for_each_field(bytes, |number, value| {
        match (number, value) {
            // repeated fixed64, packed by current clients
            (1, Field::Bytes(packed)) => {
                let (ids, rest) = packed.as_chunks::<8>();
                if !rest.is_empty() {
                    return None;
                }
                folder
                    .guild_ids
                    .extend(ids.iter().map(|id| u64::from_le_bytes(*id).to_string()));
            }
            (1, Field::Fixed64(id)) => folder.guild_ids.push(id.to_string()),
            // The rest are google.protobuf wrappers: a message holding field 1.
            (2, Field::Bytes(wrapper)) => folder.id = Some(wrapped_varint(wrapper)?),
            (3, Field::Bytes(wrapper)) => {
                for_each_field(wrapper, |number, value| {
                    if let (1, Field::Bytes(name)) = (number, value) {
                        folder.name =
                            (!name.is_empty()).then(|| String::from_utf8_lossy(name).into_owned());
                    }
                    Some(())
                })?;
            }
            (4, Field::Bytes(wrapper)) => {
                folder.color = u32::try_from(wrapped_varint(wrapper)?).ok()
            }
            _ => {}
        }
        Some(())
    })?;
    Some(folder)
}

fn wrapped_varint(wrapper: &[u8]) -> Option<u64> {
    // An absent field 1 is the default, zero.
    let mut out = 0;
    for_each_field(wrapper, |number, value| {
        if let (1, Field::Varint(v)) = (number, value) {
            out = v;
        }
        Some(())
    })?;
    Some(out)
}

enum Field<'a> {
    Varint(u64),
    Fixed64(u64),
    Bytes(&'a [u8]),
}

/// Calls `f` with each field of a protobuf message; `None` if the wire data is malformed.
fn for_each_field<'a>(
    mut input: &'a [u8],
    mut f: impl FnMut(u64, Field<'a>) -> Option<()>,
) -> Option<()> {
    while !input.is_empty() {
        let tag = varint(&mut input)?;
        let value = match tag & 7 {
            0 => Field::Varint(varint(&mut input)?),
            1 => {
                let (head, rest) = input.split_first_chunk::<8>()?;
                input = rest;
                Field::Fixed64(u64::from_le_bytes(*head))
            }
            2 => {
                let len = usize::try_from(varint(&mut input)?).ok()?;
                let (head, rest) = input.split_at_checked(len)?;
                input = rest;
                Field::Bytes(head)
            }
            // fixed32: nothing in the folder subtree uses it
            5 => {
                input = input.get(4..)?;
                continue;
            }
            _ => return None,
        };
        f(tag >> 3, value)?;
    }
    Some(())
}

fn varint(input: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = input.split_first()?;
        *input = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Serialized with the `discord-protos` package: data_version, status and appearance
    /// settings, a lone server (…102), folder "Games" (…101, …100) and guild_positions.
    pub(crate) const SETTINGS: &str = "CgIYB1oKCggKBm9ubGluZWoCEAFyUQoKCghmAOaGmMQnDgopChBlAOaGmMQnDmQA5oaYxCcOEgUI3bybARoHCgVHYW1lcyIFCPLL4QISGGYA5oaYxCcOZQDmhpjEJw5kAOaGmMQnDg==";
    /// A partial update that only changes the status.
    pub(crate) const STATUS_ONLY: &str = "WggKBgoEaWRsZQ==";

    const A: &str = "1020000000000000100";
    const B: &str = "1020000000000000101";
    const C: &str = "1020000000000000102";

    fn guild(id: &str) -> Guild {
        Guild {
            id: id.into(),
            name: id.into(),
            icon: None,
        }
    }

    #[test]
    fn a_real_settings_proto_yields_folders_in_order() {
        let folders = from_settings_proto(SETTINGS, false).expect("decodes");
        assert_eq!(
            folders,
            [
                GuildFolder {
                    guild_ids: vec![C.into()],
                    ..Default::default()
                },
                GuildFolder {
                    id: Some(2_547_293),
                    name: Some("Games".into()),
                    color: Some(0x5865f2),
                    guild_ids: vec![B.into(), A.into()],
                },
            ]
        );
    }

    #[test]
    fn partial_updates_without_folders_and_bad_data_change_nothing() {
        assert_eq!(from_settings_proto(STATUS_ONLY, true), None);
        assert_eq!(from_settings_proto(STATUS_ONLY, false), Some(vec![]));
        assert_eq!(from_settings_proto("not base64!", false), None);
        // The folder subtree cut short.
        let bytes = STANDARD.decode(SETTINGS).unwrap();
        let cut = STANDARD.encode(&bytes[..bytes.len() - 3]);
        assert_eq!(from_settings_proto(&cut, false), None);
    }

    #[test]
    fn rail_follows_the_layout_with_new_servers_on_top() {
        let folders = from_settings_proto(SETTINGS, false).unwrap();
        // REST order is by id; "999" was joined after the layout was saved.
        let mut guilds = vec![guild(A), guild(B), guild(C), guild("999")];
        arrange(&mut guilds, &folders);
        let order: Vec<&str> = guilds.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(order, ["999", C, B, A]);
        assert_eq!(
            rail_items(&guilds, &folders),
            [
                RailItem::Server(&guilds[0]),
                RailItem::Server(&guilds[1]),
                RailItem::Folder {
                    id: 2_547_293,
                    folder: &folders[1],
                    members: vec![&guilds[2], &guilds[3]],
                },
            ]
        );
    }
}
