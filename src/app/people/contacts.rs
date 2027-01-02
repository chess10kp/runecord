use crate::app::*;

impl State {
    pub fn load_friends(&mut self) {
        if let Some(request) = self.people.start_friends_load() {
            self.cmd(Cmd::LoadFriends { request });
        }
    }

    pub fn open_dm_for(&mut self, user: &User, tx: &mut Tx) {
        if let Some(channel) = self
            .location.dms
            .iter()
            .find(|c| c.kind == 1 && c.recipients.iter().any(|u| u.id == user.id))
            .map(|c| c.id.clone())
        {
            self.location.guild = Some(DMS.into());
            self.open_channel(&channel, tx);
        } else if self.people.begin_dm(&user.id) {
            self.cmd(Cmd::CreateDm {
                user_id: user.id.clone(),
            });
        }
    }

    pub fn toggle_group_dm_member(&mut self, user: &User) {
        if !self.is_me(&user.id) {
            self.people.toggle_group_dm_member(user);
        }
    }

    pub fn create_group_dm(&mut self) {
        if let Some(user_ids) = self.people.begin_group_dm() {
            self.cmd(Cmd::CreateGroupDm { user_ids });
        }
    }

    pub fn respond_friend_request(&mut self, user_id: &str, accept: bool) {
        if !self.people.begin_friend_update(user_id) {
            return;
        }
        self.cmd(if accept {
            Cmd::AcceptFriendRequest {
                user_id: user_id.to_owned(),
            }
        } else {
            Cmd::DeclineFriendRequest {
                user_id: user_id.to_owned(),
            }
        });
    }

    pub fn show_profile(&mut self, user: User) {
        let user_id = user.id.clone();
        let request = self.people.open_profile(user);
        let guild_id = self
            .location.guild
            .as_deref()
            .filter(|id| self.guilds.list().iter().any(|guild| guild.id == *id))
            .map(str::to_owned);
        self.cmd(Cmd::Profile {
            user_id,
            guild_id,
            request,
        });
    }

    pub fn close_profile(&mut self) {
        self.people.close_profile();
    }
}
