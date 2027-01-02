use crate::app::*;

impl State {
    pub fn open_notification(&mut self, id: &str, guild_id: Option<&str>, tx: &mut Tx) {
        let guild = if self.location.dms.iter().any(|c| c.id == id) {
            Some(DMS.to_owned())
        } else if let Some((guild, _)) = self.channels.locate(id) {
            Some(guild.to_owned())
        } else {
            guild_id.map(str::to_owned)
        };
        if let Some(guild) = guild {
            self.open_guild(&guild);
        }
        self.location.screen = Screen::Main;
        self.open_channel(id, tx);
    }

    /// Streamer mode: whether email, invite links and what notifications say stay off the screen.
    pub(crate) fn hides_personal(&self) -> bool {
        let cfg = crate::config::get();
        cfg.streamer_mode || (cfg.streamer_auto && self.voice_call.sharing())
    }

    /// Title and text of a notification outside the window.
    pub(in crate::app) fn notification_text(&self, notification: &IncomingNotification) -> (String, String) {
        if self.hides_personal() {
            return (tr("New message").to_owned(), tr("Hidden by streamer mode").to_owned());
        }
        let place = if notification.is_dm {
            format!("@{}", notification.channel_name)
        } else {
            format!("#{}", notification.channel_name)
        };
        let title = if notification.is_mention {
            tf!("Mention in {place}", place = place)
        } else if notification.is_dm {
            tf!("Direct message from {author}", author = notification.author)
        } else {
            tf!("New message in {place}", place = place)
        };
        let title = match notification.account.as_ref().map(|a| a.1.as_str()).or(self.account_tag()) {
            Some(name) => format!("{title} ({name})"),
            None => title,
        };
        (title, format!("{}: {}", notification.author, notification.preview))
    }

    pub(in crate::app) fn post_system_notification(&self, notification: &IncomingNotification) {
        if !self.notify.system_enabled {
            return;
        }
        let (title, body) = self.notification_text(notification);
        let mut note =
            rune_notify::Notification::new(format!("runecord-{}", notification.message_id), title)
                .body(body)
                .info("channel", notification.channel_id.clone());
        if let Some(guild) = &notification.guild_id {
            note = note.info("guild", guild.clone());
        }
        if let Some(me) = &self.session.me {
            note = note.info("account", me.id.clone());
        }
        let _ = rune_notify::post(&note);
    }

    /// Blocks (or allows) notifications for every joined server. Channel and DM entries are untouched.
    pub fn set_all_servers_muted(&mut self, mute: bool) {
        let ids: Vec<String> = self.guilds.list().iter().map(|g| g.id.clone()).collect();
        let changing: Vec<String> = ids.into_iter().filter(|id| self.is_muted(id) != mute).collect();
        for id in &changing {
            self.set_muted(id, mute, None);
        }
        self.toast(match (mute, changing.len()) {
            (true, 1) => tr("Muted 1 server").to_owned(),
            (true, n) => tf!("Muted {n} servers", n = n),
            (false, 1) => tr("Unmuted 1 server").to_owned(),
            (false, n) => tf!("Unmuted {n} servers", n = n),
        });
    }
}

pub(in crate::app) fn notification_preview(m: &Message) -> String {
    if let Some(summary) = content::summary(m) {
        return summary;
    }
    let clean = m.content.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        if m.attachments.is_empty() {
            tr("New message").into()
        } else {
            tr("Sent an attachment").into()
        }
    } else if clean.chars().count() > 100 {
        format!("{}…", clean.chars().take(99).collect::<String>())
    } else {
        clean
    }
}

pub(in crate::app) fn notification_banner(s: &State, p: &Pal) -> Option<El> {
    let n = s.notify.current.as_ref().filter(|_| !s.hides_personal())?;
    let channel = s.channel(&n.channel_id);
    let title = channel
        .map(Channel::title)
        .unwrap_or_else(|| n.channel_name.clone());
    let place = if n.is_dm {
        format!("@{title}")
    } else {
        format!("#{title}")
    };
    let kind = if n.is_mention {
        tr("Mention")
    } else if n.is_dm {
        tr("Direct message")
    } else {
        tr("New message")
    };
    let channel_id = n.channel_id.clone();
    let guild_id = n.guild_id.clone();
    let to = n.account.as_ref().map_or(String::new(), |a| format!(" ({})", a.1));
    let account = n.account.as_ref().map(|a| a.0.clone());
    Some(
        el().key("incoming-notification")
            .role("button")
            .label(tf!("Open {place}", place = place))
            .w_full()
            .padding(sc(10.0))
            .radius(sc(6.0))
            .fill(p.blurple.alpha(0.14))
            .hover(p.blurple.alpha(0.24))
            .child(
                col()
                    .w_full()
                    .gap(sc(2.0))
                    .child(
                        text(tf!("{kind} · {author} in {place}{to}", kind = kind, author = n.author, place = place, to = to))
                            .font(style(13.0, 700.0))
                            .color(if n.is_mention { p.blurple } else { p.text }),
                    )
                    .child(
                        text(n.preview.clone())
                            .font(style(13.0, 400.0))
                            .color(p.muted)
                            .w_full()
                            .wrap(),
                    ),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| {
                if account.as_deref().is_none_or(|a| s.switch_to(a, tx)) {
                    s.open_notification(&channel_id, guild_id.as_deref(), tx)
                }
            }),
    )
}
