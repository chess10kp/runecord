use crate::app::*;

impl State {
    /// Whether a channel is the open one and its chat shows.
    pub(in crate::app) fn in_view(&self, channel: &str) -> bool {
        self.location.channel.as_deref() == Some(channel) && !self.chat_hidden()
    }

    /// Notes a live message in a channel that isn't in view, unless it is our own.
    pub fn mark_unread(&mut self, m: &Message) -> bool {
        if m.is_ephemeral() {
            return false;
        }
        self.unread.note_latest(&m.channel_id, &m.id);
        let mine = self.session.me.as_ref().is_some_and(|u| u.id == m.author.id);
        if mine || self.location.screen == Screen::Main && self.in_view(&m.channel_id) {
            return false;
        }
        let counted = self.counts_mention(m);
        let mentions = self.mentions_me(m);
        self.unread.note_message(&m.channel_id, &m.id, counted, mentions)
    }

    pub(in crate::app) fn mentions_me(&self, m: &Message) -> bool {
        let guild = m.guild_id.as_deref().or_else(|| self.channel_guild(&m.channel_id));
        let settings = guild.and_then(|g| self.notify.settings.get(g));
        let role = |id: &String| {
            guild.and_then(|g| self.guilds.info(g)).is_some_and(|info| info.my_roles.contains(id))
        };
        m.mention_everyone && !settings.is_some_and(|s| s.suppress_everyone)
            || self
                .session.me
                .as_ref()
                .is_some_and(|me| m.mentions.iter().any(|u| u.id == me.id))
            || !settings.is_some_and(|s| s.suppress_roles) && m.mention_roles.iter().any(role)
    }

    pub(in crate::app) fn is_dm_message(&self, m: &Message) -> bool {
        if self.location.dms.iter().any(|c| c.id == m.channel_id) {
            return true;
        }
        if self.channels.locate(&m.channel_id).is_some() {
            return false;
        }
        m.guild_id.is_none()
    }

    pub(in crate::app) fn seed_ready(&mut self, private_channels: Vec<Channel>, read_states: Vec<ReadState>) {
        let mut affected = HashSet::new();
        for channel in private_channels {
            if let Some(latest) = channel.last_message_id {
                self.unread.note_latest(&channel.id, &latest);
            }
            affected.insert(channel.id);
        }
        for read in read_states {
            if read.channel_id.is_empty() {
                continue;
            }
            self.unread.seed(&read.channel_id, read.marker(), read.mention_count);
            affected.insert(read.channel_id);
        }
        let guild_latest: Vec<(String, String)> = self
            .channels
            .all()
            .filter_map(|channel| {
                channel
                    .last_message_id
                    .as_ref()
                    .map(|latest| (channel.id.clone(), latest.clone()))
            })
            .collect();
        for (channel, latest) in guild_latest {
            self.unread.note_latest(&channel, &latest);
            affected.insert(channel);
        }
        for id in affected {
            self.unread.reconcile(&id);
        }
    }

    pub(in crate::app) fn observe_channels(&mut self, channels: &[Channel]) {
        for channel in channels {
            if let Some(latest) = channel.last_message_id.as_deref() {
                self.unread.observe(&channel.id, latest);
            }
        }
    }

    pub(in crate::app) fn channel_unread(&self, id: &str) -> bool {
        self.unread.is_unread(id) && !self.in_view(id)
    }

    /// Marks the open channel read up to its newest message, unless the chat is hidden. One
    /// request at a time: the answer asks again for what came meanwhile.
    pub(in crate::app) fn request_ack(&mut self, channel: &str) {
        if !self.chat_hidden() {
            self.send_ack(channel, false);
        }
    }

    /// `overtake` sends a newer id while an older one is still on its way.
    fn send_ack(&mut self, channel: &str, overtake: bool) {
        if self.location.channel.as_deref() != Some(channel)
            || !self.timeline.history_loaded.contains(channel)
            || self.unread.is_manual(channel)
            || self.unread.window_unfocused
        {
            return;
        }
        let Some(message) = self
            .timeline.messages
            .get(channel)
            // Ephemeral replies aren't stored by Discord, so they can't be acknowledged.
            .and_then(|messages| messages.iter().rev().find(|m| !m.is_ephemeral()))
            .map(|m| m.id.clone())
        else {
            return;
        };
        if self.unread.read_up_to(channel, &message) || !self.unread.begin_ack(channel, &message, overtake) {
            return;
        }
        self.unread.ack_due = None;
        self.cmd(Cmd::Ack {
            channel: channel.to_owned(),
            message,
        });
    }

    /// Acknowledges live messages a second later, so a burst takes one request.
    pub(in crate::app) fn ack_soon(&mut self, tx: &mut Tx) {
        if self.unread.ack_due.is_none() && !self.unread.window_unfocused && !self.chat_hidden() {
            self.unread.ack_due = Some(self.now + ACK_DELAY);
            tx.wake_after(std::time::Duration::from_secs_f64(ACK_DELAY));
        }
    }

    pub(in crate::app) fn ack_tick(&mut self, tx: &mut Tx) {
        let Some(due) = self.unread.ack_due else { return };
        if due > self.now {
            tx.wake_after(std::time::Duration::from_secs_f64(due - self.now));
            return;
        }
        self.unread.ack_due = None;
        if let Some(channel) = self.location.channel.clone() {
            self.request_ack(&channel);
        }
    }

    /// Acknowledges what was seen but not reported yet, before the channel goes out of view.
    pub(in crate::app) fn settle_ack(&mut self) {
        if !self.chat_hidden() {
            self.report_seen();
        }
    }

    fn report_seen(&mut self) {
        let Some(channel) = self.location.channel.clone() else { return };
        if self.unread.ack_due.take().is_some() || self.unread.ack_pending(&channel) {
            self.send_ack(&channel, true);
        }
    }

    /// Follows the chat going out of view, when what was seen is reported, and coming back, when
    /// what arrived meanwhile is read. Runs before new messages are taken in. True when an alert
    /// went away.
    pub(in crate::app) fn follow_cover(&mut self) -> bool {
        let hidden = self.chat_hidden();
        if std::mem::replace(&mut self.unread.covered, hidden) == hidden {
            return false;
        }
        if hidden {
            self.report_seen();
            return false;
        }
        let Some(channel) = self.location.channel.clone() else { return false };
        // Around an older message the newest ones aren't shown yet.
        if !self.timeline.viewing_around {
            self.request_ack(&channel);
        }
        self.notify.current.take_if(|n| n.channel_id == channel).is_some()
    }

    pub fn window_focus(&mut self, on: bool) {
        if !on {
            self.settle_ack();
        }
        self.unread.window_unfocused = !on;
        if on && let Some(channel) = self.location.channel.clone() {
            self.request_ack(&channel);
        }
        if on {
            self.admin_returned();
            self.back_from_checkout();
            self.back_from_gift_page();
            self.shop_refocused();
            self.quests_refocused();
            self.family_refocused();
        }
    }

    pub(in crate::app) fn forum_has_unread(&self, forum: &str) -> bool {
        self.unread.is_unread(forum)
            || self.thread_tools.active(forum).iter().any(|t| self.unread.is_unread(&t.id))
    }

    /// Unread, counting a forum's posts.
    pub(in crate::app) fn has_unread(&self, c: &Channel) -> bool {
        let unread = if c.is_forum() {
            self.forum_has_unread(&c.id)
        } else {
            self.channel_unread(&c.id)
        };
        unread && !self.is_muted_channel(c) && self.visible(c)
    }

    /// Has an unread mention, counting a forum's posts.
    pub(in crate::app) fn has_mention(&self, c: &Channel) -> bool {
        self.unread.is_mentioned(&c.id)
            || (c.is_forum() && self.thread_tools.active(&c.id).iter().any(|t| self.unread.is_mentioned(&t.id)))
    }

    pub fn dms_unread(&self) -> bool {
        self.location.dms.iter().any(|c| self.channel_unread(&c.id) && !self.is_muted_channel(c))
    }
}
