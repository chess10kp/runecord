use super::*;

impl State {
    pub fn cmd(&self, cmd: Cmd) {
        if let Some(w) = &self.session.worker {
            let _ = w.cmds.send(cmd);
        }
    }

    /// Routes one worker event to its feature.
    pub fn apply(&mut self, ev: Event, tx: &mut Tx) {
        if let Some(sw) = &mut self.palette.switcher
            && !matches!(ev, Event::Image { .. } | Event::Dispatch { .. })
        {
            sw.invalidate();
        }
        match ev {
            Event::LoggedIn { user, token } => self.logged_in(user, token),
            Event::LoginFailed { why, rejected } => {
                self.login_refused(rejected);
                self.login.failed(why);
                self.location.screen = Screen::Login;
            }
            Event::Unreachable(why) => self.login_unreachable(why),
            Event::LoggedOut => self.session_ended(),
            Event::Qr(step) => self.note_qr(step),
            Event::SecurityKeySigned { ticket, result } => self.security_key_answered(ticket, result),
            Event::MfaRequired { ticket, totp, sms, backup, webauthn } => {
                self.login.mfa_required(MfaPrompt {
                    ticket,
                    totp,
                    sms,
                    use_sms: !totp && sms,
                    sms_sent: false,
                    use_backup: !totp && !sms && backup,
                    backup,
                    webauthn,
                });
            }
            Event::SmsSent => self.login.sms_sent(),
            Event::Guilds(guilds) => self.guilds.set_list(guilds),
            Event::GuildFolders(layout) => self.guilds.set_folders(layout),
            Event::Guild(update) => self.apply_guild_update(update),
            Event::Dms(c) => {
                self.observe_channels(&c);
                self.location.dms = c;
                self.order_dms();
            }
            Event::DmChannelUpsert(channel) => self.upsert_dm_channel(channel),
            Event::DmChannelDelete { id } => self.remove_dm_channel(&id),
            Event::Friends(request, relationships) => self.people.replace_friends(request, relationships),
            Event::FriendsFailed(request, error) => self.people.friends_failed(request, error),
            Event::RelationshipAdd(relationship) | Event::RelationshipUpdate(relationship) => {
                self.people.apply_relationship(relationship);
            }
            Event::RelationshipRemove(id) => self.people.remove_relationship(&id),
            Event::Profile {
                user_id,
                request,
                user,
            } => {
                if self.people.profile_loaded(&user_id, request, user) {
                    self.load_note(&user_id);
                }
            }
            Event::ProfileFailed {
                user_id,
                request,
                error,
            } => {
                self.people.profile_failed(&user_id, request, error);
            }
            Event::DmCreated { user_id, channel } => self.dm_created(user_id, channel, tx),
            Event::DmFailed { user_id, error } => {
                self.people.dm_settled(&user_id);
                self.overlays.notice = Some(tf!("Could not open DM: {error}", error = error));
            }
            Event::GroupDmCreated(channel) => {
                self.people.group_dm_created();
                let id = channel.id.clone();
                self.upsert_dm_channel(channel);
                self.location.guild = Some(DMS.into());
                self.open_channel(&id, tx);
            }
            Event::GroupDmFailed(error) => {
                self.people.group_dm_failed();
                self.overlays.notice = Some(tf!("Could not create group DM: {error}", error = error))
            }
            Event::FriendRequestAccepted(id) => self.people.friend_request_accepted(&id),
            Event::FriendRequestDeclined(id) => self.people.friend_request_declined(&id),
            Event::FriendRequestFailed { user_id, error } => {
                self.people.friend_update_failed(&user_id);
                self.overlays.notice = Some(tf!("Could not update friend request: {error}", error = error))
            }
            Event::GuildChannels { guild, channels } => {
                self.observe_channels(&channels);
                let waiting = self.location.channel.is_none() && self.location.guild.as_ref() == Some(&guild);
                self.channels.replace(&guild, channels);
                if waiting {
                    self.visit_guild(&guild, tx);
                }
            }
            Event::Ready {
                private_channels,
                read_states,
                guild_channels,
            } => {
                for (guild, channels) in guild_channels {
                    self.channels.replace(&guild, channels);
                }
                self.seed_ready(private_channels, read_states);
                if std::mem::replace(&mut self.session.ready_seen, true) {
                    self.forget_missed();
                }
            }
            Event::GuildChannelUpsert { guild, channel } => {
                self.observe_channels(std::slice::from_ref(&channel));
                self.channels.upsert(&guild, channel);
            }
            Event::GuildChannelDelete { guild, id } => {
                if self.channels.delete(&guild, &id) {
                    self.forget_channel(&id);
                }
            }
            Event::GuildEmojis { guild, result } => self.guilds.answer_emojis(guild, result),
            Event::ForumThreads { forum, threads } => {
                self.thread_tools.load_forum(&forum, threads);
            }
            Event::ForumThreadsFailed { forum, error } => {
                self.thread_tools.forum_load_failed(&forum);
                self.overlays.notice = Some(tf!("Could not load forum posts: {error}", error = error));
            }
            Event::ForumPostCreated { forum, thread } => self.forum_post_created(forum, thread, tx),
            Event::ForumPostFailed { forum, error } => {
                let shown = self.location.channel.as_deref() == Some(forum.as_str());
                self.thread_tools.post_failed(shown.then(|| error.clone()));
                self.overlays.notice = Some(tf!("Could not create forum post: {error}", error = error));
            }
            Event::ThreadCreate(thread) | Event::ThreadUpdate(thread) => self.thread_tools.upsert(thread),
            Event::ThreadDelete { id, parent } => self.remove_thread(&id, parent.as_deref()),
            Event::ThreadListSync {
                guild,
                channel_ids,
                threads,
            } => self.apply_thread_list_sync(&guild, channel_ids, threads),
            Event::HistoryFailed { channel, error } => {
                self.reading.fetching.remove(&channel);
                self.timeline.stale_history.take_if(|c| *c == channel);
                // A channel only hovered over asks again when it is opened.
                if self.location.channel.as_deref() == Some(channel.as_str()) {
                    self.history_failed(error);
                }
            }
            Event::History { channel, messages } => self.receive_history(channel, messages, tx),
            Event::Acked { channel, message } => {
                self.unread.finish_ack(&channel, &message);
                self.request_ack(&channel);
            }
            Event::AckFailed {
                channel,
                message,
                error,
            } => {
                self.unread.fail_ack(&channel, &message);
                self.overlays.notice = Some(tf!("Could not mark channel as read: {error}", error = error));
            }
            Event::Older {
                channel,
                messages,
                done,
            } => {
                // A late page must not recreate an evicted or trimmed history with a gap.
                if self.location.channel.as_ref() != Some(&channel) {
                    return;
                }
                self.timeline.loading_older = false;
                self.older_loaded(tx);
                if done {
                    self.timeline.exhausted.insert(channel.clone());
                }
                for m in messages {
                    self.insert_message(m);
                }
            }
            Event::OlderFailed { channel, error } => self.older_failed(&channel, error),
            Event::SearchResults {
                target,
                request,
                messages,
                total,
            } => {
                if self.location.panel == Some(ChannelPanel::Search)
                    && self.current_search_target().as_ref() == Some(&target)
                {
                    self.search.accept(request, messages, total);
                }
            }
            Event::SearchFailed {
                target,
                request,
                error,
            } => {
                if self.location.panel == Some(ChannelPanel::Search)
                    && self.current_search_target().as_ref() == Some(&target)
                {
                    self.search.fail(request, error);
                }
            }
            Event::Pins {
                channel,
                request,
                messages,
            } => {
                if self.location.channel.as_deref() == Some(channel.as_str())
                    && self.pins.accept(&channel, request, messages)
                {
                    let pinned_ids: HashSet<_> =
                        self.pins.list().iter().map(|message| message.id.as_str()).collect();
                    self.timeline.messages.update_each(&channel, |message| {
                        message.pinned = Some(pinned_ids.contains(message.id.as_str()));
                    });
                }
            }
            Event::PinsChanged(channel) => {
                if self.location.channel.as_deref() == Some(channel.as_str()) {
                    self.refresh_pins(channel);
                }
            }
            Event::PinsFailed {
                channel,
                request,
                error,
            } => {
                if self.location.channel.as_deref() == Some(channel.as_str()) {
                    self.pins.fail(request, error);
                }
            }
            Event::PinUpdated {
                channel,
                message,
                pinned,
            } => {
                self.set_pin_state(&channel, &message, pinned);
                self.overlays.notice = Some(if pinned {
                    tr("Message pinned").into()
                } else {
                    tr("Message unpinned").into()
                });
                if self.location.channel.as_deref() == Some(channel.as_str()) {
                    self.refresh_pins(channel);
                }
            }
            Event::Around {
                channel,
                message,
                request,
                messages,
            } => {
                if self.timeline.jump_request == request && self.location.channel.as_deref() == Some(channel.as_str())
                {
                    self.reserve_history(&channel);
                    self.timeline.messages.take(&channel);
                    for m in messages {
                        self.insert_message(m);
                    }
                    self.timeline.loading_older = false;
                    self.timeline.history_loaded.insert(channel.clone());
                    self.request_ack(&channel);
                    tx.scroll_into_view(format!("msg-{message}"));
                    // The next result beside the chat stays a key away.
                    if !matches!(self.panel_place(), Some(shell::PanelPlace::Beside(_))) {
                        tx.focus("composer", false);
                    }
                }
            }
            Event::AroundFailed {
                channel,
                message: _,
                request,
                error,
            } => {
                if self.timeline.jump_request == request && self.location.channel.as_deref() == Some(channel.as_str())
                {
                    self.history_failed(tf!("Could not open message: {error}", error = error));
                }
            }
            Event::Members { guild, items } => {
                self.guilds.set_members(guild, items);
            }
            Event::FilesInspected(files) => self.files_inspected(files),
            Event::Message(m) => self.receive_message(m, tx),
            Event::Sent { nonce, message: m } => self.message_sent(nonce, m, tx),
            Event::Slowmode { channel, seconds } => self.note_slowmode_error(&channel, seconds),
            Event::SendFailed { nonce, error } => {
                self.composing.end_upload(&nonce, false);
                self.overlays.notice = Some(tf!("Send failed: {error}", error = error));
            }
            Event::MessageUpdate {
                channel,
                id,
                content,
                edited,
                pinned,
                embeds,
                flags,
                attachments,
            } => {
                self.apply_update(&channel, &id, content, edited, pinned, embeds);
                self.timeline.messages.update(&channel, &id, |m| {
                    if let Some(flags) = flags {
                        m.flags = flags;
                    }
                    if let Some(attachments) = attachments {
                        m.attachments = attachments;
                    }
                });
            }
            Event::CallsRestart => self.calls_restart(),
            Event::Session(id) => self.slash.session = Some(id),
            Event::CommandIndex { source, result } => {
                self.apply_command_index(source, result);
            }
            Event::CommandIndexStale(guild) => self.drop_command_index(&guild),
            Event::GuildRoles { guild, result } => self.apply_roles(guild, result),
            Event::Interaction(update) => self.apply_interaction(update),
            Event::Gifs { query, result } => self.apply_gifs(query, result),
            Event::GifPreview { url, bytes } => {
                self.take_gif_picker_preview(&url, bytes.as_ref());
                self.apply_gif_preview(url, bytes)
            }
            Event::MessageDelete { channel, id } => self.remove_message(&channel, &id),
            Event::Reaction {
                channel,
                message,
                emoji,
                user,
                add,
                burst,
            } => self.apply_reaction(&channel, &message, emoji, &user, add, burst),
            Event::Typing {
                channel,
                user,
                name,
            } => self.receive_typing(channel, user, name),
            Event::VoiceState {
                guild,
                channel,
                user,
                session,
                self_mute,
                self_deaf,
                self_stream,
                local,
            } => {
                self.voice_sounds(&user, channel.as_deref(), local);
                if self.session.me.as_ref().is_some_and(|me| me.id == user) {
                    self.voice_call.note_own_state(guild, channel.clone(), self_mute, self_deaf, self_stream, local);
                }
                self.voice_call.note_participant(user, channel, session, self_mute, self_deaf, self_stream);
            }
            // Streamers come from voice states; these carry nothing the UI shows.
            Event::StreamCreate(_) | Event::StreamUpdate(_) | Event::StreamServerUpdate(_) => {}
            Event::StreamDelete(stream) => self.voice_call.stream_ended(stream["stream_key"].as_str()),
            Event::StreamWatchEnded { stream_key, error } => {
                self.voice_call.stream_ended(Some(stream_key.as_str()));
                if let Some(error) = error {
                    self.overlays.notice = Some(tf!("Screen-share watch failed: {error}", error = error));
                }
            }
            Event::VoiceServer { .. } => {}
            Event::VoiceStatus(VoiceStatus::Speaking(user, on)) => self.note_speaking(user, on),
            Event::VoiceStatus(VoiceStatus::CameraFailed(why)) => self.camera_failed(&why),
            Event::VoiceStatus(status) => {
                if status != VoiceStatus::Connected {
                    self.quiet_everyone();
                }
                self.voice_call.set_status(status);
            }
            Event::Download { id, progress } => self.apply_download(id, progress),
            Event::Text { url, result } => self.apply_text(&url, result),
            Event::MfaNeeded { id, request, mfa } => self.confirm_identity(id, request, &mfa, tx),
            Event::Called { id, result } => self.finish_call(id, result.map(|v| v.0), tx),
            Event::SpotifyToken { id, result } => self.spotify_linked(id, result, people::listen::clock()),
            Event::Spotify { id, result } => self.spotify_answered(id, result, people::listen::clock()),
            Event::Dispatch { kind, data } => {
                self.apply_dispatch(&kind, &data, tx);
            }
            Event::Online(on) => {
                self.session.online = on;
            }
            Event::Image { url, bytes } => self.receive_image(url, bytes),
            Event::StreamPreview { stream_key, bytes } => {
                let Some(sharer) = stream_key.rsplit(':').next() else { return };
                let image = bytes.zip(self.assets.cache.as_ref()).map(|(bytes, cache)| cache.load_scaled(bytes, 400.0, 2.0));
                self.voice_call.set_preview(sharer, image);
            }
            Event::Error(e) => self.overlays.notice = Some(e),
            Event::ConfigChanged => {
                self.overlays.notice = crate::config::reload().err();
                i18n::choose(&crate::config::get().language);
                composing::spelling::choose();
                self.notify.mode = crate::config::get().notification_mode;
            }
        }
    }

    /// Per-frame work: events, typing expiry, and announcing our own typing.
    pub fn tick(&mut self, now: f64, tx: &mut Tx) -> bool {
        self.now = now;
        let mut changed = self.follow_cover();
        changed |= self.drain(tx);
        changed |= self.menu_tick(now, tx);
        self.announce_tick(tx);
        self.ack_tick(tx);
        self.refresh_stream_previews(now, tx);
        let (typing_changed, next) = self.typing.expire(now, self.location.channel.as_deref());
        changed |= typing_changed;
        if let Some(until) = next {
            tx.wake_after(std::time::Duration::from_secs_f64(until - now));
        }
        if self
            .notify.current
            .as_ref()
            .is_some_and(|n| n.expires_at <= now)
        {
            self.notify.current = None;
            changed = true;
        }
        if let Some((_, until)) = &self.overlays.toast {
            if *until <= now {
                self.overlays.toast = None;
                changed = true;
            } else {
                tx.wake_after(std::time::Duration::from_secs_f64(until - now));
            }
        }
        changed |= self.assets.players.tick();
        if let Some(n) = &self.notify.current {
            tx.wake_after(std::time::Duration::from_secs_f64(
                (n.expires_at - now).max(0.05),
            ));
        }
        changed |= self.expire_commands(tx);
        self.play_stickers(now, tx);
        changed |= self.feature_tick(tx);
        self.sync_commands(tx);
        // Tell Discord we're typing (at most every 8 s) while the draft is growing.
        if self.composing.typing_due(now)
            && let Some(channel) = self.location.channel.clone()
            && !self.is_read_only_channel()
        {
            self.composing.note_typing(Some(now));
            self.cmd(Cmd::Typing { channel });
        }
        self.composing.note_typing(None);
        changed
    }

    pub fn drain(&mut self, tx: &mut Tx) -> bool {
        let mut events = Vec::new();
        if let Some(w) = &self.session.worker {
            while let Ok(ev) = w.events.try_recv() {
                events.push(ev);
            }
        }
        let mut any = false;
        let mut rescan = false;
        for ev in events {
            match ev {
                // Presence and the like arrive constantly; only what shows redraws the window.
                Event::Dispatch { kind, data } => {
                    let changed = self.apply_dispatch(&kind, &data, tx);
                    #[cfg(target_env = "gnu")]
                    if matches!(kind.as_str(), "READY" | "READY_SUPPLEMENTAL") {
                        drop(data);
                        worker::TRIM_PENDING.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    rescan |= changed;
                    any |= changed;
                }
                ev => {
                    rescan |= !matches!(ev, Event::Image { .. });
                    let ending = (ev == Event::LoggedOut).then(|| self.session.me.as_ref().map(|m| m.id.clone()));
                    self.apply(ev, tx);
                    any = true;
                    // What's left was for the account that ended, not for the one shown now.
                    if ending.is_some_and(|was| was != self.session.me.as_ref().map(|m| m.id.clone())) {
                        break;
                    }
                }
            }
        }
        if rescan || (any && self.assets.images.over_budget()) {
            self.request_images();
        }
        any
    }
}
