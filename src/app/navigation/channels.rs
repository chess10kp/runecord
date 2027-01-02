use crate::app::*;

impl State {
    pub fn open_guild(&mut self, id: &str) {
        self.close_panel();
        self.timeline.jump_request = self.timeline.jump_request.wrapping_add(1);
        self.location.guild = Some(id.to_owned());
        self.set_channel(None);
        self.assets.players.clear();
        self.timeline.selected_message = None;
        if id != DMS && id != FRIENDS && self.channels.get(id).is_none() {
            self.cmd(Cmd::OpenGuild(id.to_owned()));
        }
        if id != DMS {
            self.request_guild_emojis(id);
        }
    }

    /// Opens a server (or DMs, or Friends) where you left it: on its last visited channel.
    pub fn visit_guild(&mut self, id: &str, tx: &mut Tx) {
        if self.location.guild.as_deref() == Some(id) && self.location.channel.is_some() {
            return self.return_to_chat(tx);
        }
        self.open_guild(id);
        let last = self
            .navigation
            .recents()
            .iter()
            .find(|v| v.guild == id && self.channel(&v.channel).is_some())
            .map(|v| v.channel.clone())
            .or_else(|| self.first_channel(id));
        if let Some(channel) = last {
            self.open_channel(&channel, tx);
        }
    }

    /// Opens a server from the rail. Where the channels have the window to themselves it's them
    /// that open, not one of them.
    pub(in crate::app) fn pick_guild(&mut self, id: &str, tx: &mut Tx) {
        if !self.is_single_pane() {
            self.visit_guild(id, tx);
        } else if self.location.guild.as_deref() != Some(id) {
            self.open_guild(id);
        }
    }

    /// Opens a channel from the list, or goes back to it where it was left.
    pub(in crate::app) fn pick_channel(&mut self, id: &str, tx: &mut Tx) {
        if self.location.channel.as_deref() == Some(id) && self.chat_behind() {
            return self.return_to_chat(tx);
        }
        self.open_channel(id, tx);
        self.follow_to_chat(tx);
    }

    /// Shows the navigation in place of the open channel, which stays as it is.
    pub(in crate::app) fn show_navigation(&mut self, tx: &mut Tx) {
        let Some(channel) = &self.location.channel else { return };
        if tx.by_keys() {
            tx.focus_when_shown(format!("chan-{channel}"), true);
        }
        self.location.behind = Some(Behind::default());
        self.timeline.selected_message = None;
        tx.read_anchors("rows", 1, |s: &mut State, anchors, _| {
            if let Some(behind) = &mut s.location.behind {
                behind.place = anchors.into_iter().next();
            }
        });
        tx.read_scroll_offset(self.list_key(), |s: &mut State, pos, _| {
            if let (Some(behind), Some(pos)) = (&mut s.location.behind, pos) {
                behind.at_end = pos.max[1] - pos.offset[1] < 1.0;
            }
        });
    }

    /// Shows the open channel again where the navigation was.
    pub(in crate::app) fn return_to_chat(&mut self, tx: &mut Tx) {
        let Some(behind) = self.location.behind.take() else { return };
        if let Some(place) = behind.place.filter(|_| !behind.at_end) {
            tx.scroll_to_anchor(place);
        }
        self.follow_to_chat(tx);
    }

    /// The row that was pressed is gone with the list, so the keyboard goes on to the message box.
    fn follow_to_chat(&self, tx: &mut Tx) {
        if tx.by_keys() && self.is_single_pane() && self.composer_available() {
            tx.focus_when_shown("composer", true);
        }
    }

    /// The channel a server opens on before any was visited there.
    fn first_channel(&self, guild: &str) -> Option<String> {
        if guild == DMS || guild == FRIENDS {
            return None;
        }
        self.navigable(guild, &HashSet::new()).into_iter().find(|c| !c.is_forum()).map(|c| c.id.clone())
    }

    /// Asks for a server's member list and live events around `channel`, unless they come already.
    pub(in crate::app) fn subscribe(&mut self, guild: String, channel: String) {
        let wanted = (guild, channel);
        if self.session.subscribed.as_ref() == Some(&wanted) && self.guilds.has_members(&wanted.0) {
            return;
        }
        self.session.subscribed = Some(wanted.clone());
        let (guild, channel) = wanted;
        self.cmd(Cmd::Members { guild, channel });
    }

    pub(in crate::app) fn is_read_only_channel(&self) -> bool {
        self.is_closed_channel() || self.closed_reason().is_some()
    }

    /// A forum, which only takes posts, or an archived or locked thread.
    pub(in crate::app) fn is_closed_channel(&self) -> bool {
        self.current_channel().is_some_and(|channel| {
            channel.is_forum()
                || channel.is_thread()
                    && channel
                        .thread_metadata
                        .as_ref()
                        .is_some_and(|metadata| metadata.archived || metadata.locked)
        })
    }

    pub(in crate::app) fn channel(&self, id: &str) -> Option<&Channel> {
        if let Some((_, channel)) = self.channels.locate(id) {
            return Some(channel);
        }
        self.location.dms.iter().find(|c| c.id == id).or_else(|| self.thread_tools.thread(id))
    }

    pub fn open_channel(&mut self, id: &str, tx: &mut Tx) {
        let channel_changed = self.location.channel.as_deref() != Some(id);
        if channel_changed {
            self.settle_ack();
        } else if self.timeline.viewing_around {
            self.forget_history(id);
        }
        if self
            .notify.current
            .as_ref()
            .is_some_and(|n| n.channel_id == id)
        {
            self.notify.current = None;
        }
        self.game_overlay.forget(id);
        self.close_panel();
        if channel_changed {
            self.pins.cancel();
            self.timeline.unread_from = self.unread.unread_from(id);
            self.assets.players.clear();
        }
        self.timeline.jump_request = self.timeline.jump_request.wrapping_add(1);
        self.hide_picker();
        self.timeline.selected_message = None;
        self.unread.clear_manual();
        self.timeline.loading_older = false;
        self.reset_scroll_state();
        self.set_channel(Some(id.to_owned()));
        self.timeline.viewing_around = false;
        self.record_visit();
        if self.fills_screen() {
            self.leave_picture(tx);
        }
        self.show_call(false);
        if self.channel(id).is_some_and(Channel::is_forum) {
            // Threads of servers not opened yet change unseen, so a list isn't kept for long.
            let recent = self.thread_tools.forum_fresh(id, self.now, FORUM_KEEP);
            if !recent && !self.thread_tools.forum_loading(id) {
                self.fetch_forum(id);
            }
            return;
        }
        if let Some(g) = self.location.guild.clone()
            && g != DMS
            && g != FRIENDS
        {
            let member_channel = self
                .channel(id)
                .filter(|c| c.is_thread())
                .and_then(|c| c.parent_id.as_deref())
                .unwrap_or(id)
                .to_owned();
            self.subscribe(g, member_channel);
        }
        if !self.history_current(id) {
            self.fetch_history(id);
        }
        self.request_ack(id);
        self.scroll_to_newest(tx);
    }

    /// Remembers the open channel for the switcher, "return to channel" and back/forward.
    pub(in crate::app) fn record_visit(&mut self) {
        let (Some(guild), Some(channel)) = (&self.location.guild, &self.location.channel) else {
            return;
        };
        if guild == FRIENDS {
            return;
        }
        let visit = Visit {
            guild: guild.clone(),
            channel: channel.clone(),
        };
        if let Err(e) = self.navigation.visit(visit) {
            self.overlays.notice = Some(tf!("Could not save history: {e}", e = e));
        }
    }

    /// Visits are remembered for each account apart.
    pub(in crate::app) fn load_history(&mut self) {
        if let Some(me) = &self.session.me {
            self.navigation.load_account(&me.id);
        }
    }

    pub fn current_channel(&self) -> Option<&Channel> {
        let id = self.location.channel.as_deref()?;
        self.channel(id)
    }
}
