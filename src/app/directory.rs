//! Guild channels have globally unique IDs. Snapshots establish list order;
//! live changes maintain it without rebuilding the index for other guilds.

use crate::model::Channel;
use std::{collections::HashMap, rc::Rc};

#[derive(Default)]
pub(super) struct Directory {
    lists: HashMap<Rc<str>, Vec<Channel>>,
    positions: HashMap<String, (Rc<str>, usize)>,
}

impl Directory {
    /// None means not loaded, distinct from a loaded empty guild.
    pub(super) fn get(&self, guild: &str) -> Option<&[Channel]> {
        self.lists.get(guild).map(Vec::as_slice)
    }

    pub(super) fn all(&self) -> impl Iterator<Item = &Channel> {
        self.lists.values().flatten()
    }

    pub(super) fn locate(&self, id: &str) -> Option<(&str, &Channel)> {
        let (guild, i) = self.positions.get(id)?;
        Some((guild, &self.lists[guild][*i]))
    }

    pub(super) fn replace(&mut self, guild: &str, channels: Vec<Channel>) {
        self.remove(guild);
        let guild = Rc::<str>::from(guild);
        self.positions.reserve(channels.len());
        for (i, c) in channels.iter().enumerate() {
            self.positions.insert(c.id.clone(), (guild.clone(), i));
        }
        self.lists.insert(guild, channels);
    }

    pub(super) fn remove(&mut self, guild: &str) -> Option<Vec<Channel>> {
        let channels = self.lists.remove(guild)?;
        for c in &channels {
            self.positions.remove(&c.id);
        }
        Some(channels)
    }

    /// A single gateway change cannot establish a missing guild snapshot.
    pub(super) fn upsert(&mut self, guild: &str, mut channel: Channel) {
        let Some((owner, _)) = self.lists.get_key_value(guild) else { return };
        let owner = owner.clone();
        let list = self.lists.get_mut(guild).unwrap();
        if let Some((existing, at)) = self.positions.get(&channel.id) {
            if existing != &owner {
                return;
            }
            let old = &mut list[*at];
            if channel.last_message_id.is_none() {
                channel.last_message_id = old.last_message_id.take();
            }
            let moved = old.position != channel.position;
            *old = channel;
            if !moved {
                return;
            }
        } else {
            self.positions.insert(channel.id.clone(), (owner, list.len()));
            list.push(channel);
        }
        list.sort_by_key(|c| c.position);
        for (i, c) in list.iter().enumerate() {
            self.positions.get_mut(&c.id).unwrap().1 = i;
        }
    }

    /// A loaded guild still needs unread/history cleanup for an already absent ID.
    pub(super) fn delete(&mut self, guild: &str, id: &str) -> bool {
        let Some(list) = self.lists.get_mut(guild) else { return false };
        if let Some((owner, at)) = self.positions.get(id)
            && owner.as_ref() == guild
        {
            let at = *at;
            self.positions.remove(id);
            list.remove(at);
            for c in &list[at..] {
                self.positions.get_mut(&c.id).unwrap().1 -= 1;
            }
        }
        true
    }
}

#[cfg(test)]
impl From<HashMap<String, Vec<Channel>>> for Directory {
    fn from(lists: HashMap<String, Vec<Channel>>) -> Self {
        let mut directory = Self::default();
        for (guild, channels) in lists {
            directory.replace(&guild, channels);
        }
        directory
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_reorder_preserves_latest_message_and_replacement_removes_old_ids() {
        let channel = |id: &str, position| Channel {
            id: id.into(), position, ..Channel::default()
        };
        let mut d = Directory::default();
        d.upsert("g", channel("a", 1));
        assert!(d.get("g").is_none());
        let mut a = channel("a", 1);
        a.last_message_id = Some("42".into());
        d.replace("g", vec![a, channel("b", 2)]);
        d.replace("other", vec![channel("c", 0)]);
        d.upsert("g", channel("a", 3));
        assert_eq!(d.get("g").unwrap()[0].id, "b");
        assert_eq!(d.locate("a").unwrap().1.last_message_id.as_deref(), Some("42"));
        d.delete("g", "b");
        assert_eq!(d.locate("a").unwrap().1.id, "a");
        assert!(d.locate("b").is_none());
        d.replace("g", vec![]);
        assert!(d.get("g").unwrap().is_empty());
        assert!(d.locate("a").is_none());
        assert_eq!(d.locate("c").unwrap().0, "other");
        d.remove("other");
        assert!(d.locate("c").is_none());
    }
}
