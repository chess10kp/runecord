//! What we may see and do in a channel: visibility, slowmode, age gates, announcements.

use super::*;

const NEWS: u8 = 5;
/// The message was published to following channels.
const CROSSPOSTED: u64 = 1;

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

impl State {
    /// Whether we may see the channel. A category shows for its visible channels.
    pub(in crate::app) fn visible(&self, c: &Channel) -> bool {
        // DMs have no permissions to check; finding that out by id scans every channel.
        if c.is_dm() {
            return true;
        }
        if !c.is_category() {
            return self.can(&c.id, perm::VIEW_CHANNEL);
        }
        let in_it = self
            .channel_guild(&c.id)
            .and_then(|g| self.channels.get(g))
            .into_iter()
            .flatten()
            .filter(|k| k.parent_id.as_deref() == Some(c.id.as_str()));
        let mut kids = in_it.peekable();
        if kids.peek().is_none() {
            return self.can(&c.id, perm::VIEW_CHANNEL);
        }
        kids.any(|k| self.visible(k))
    }

    /// Why the message box is closed here, if it is.
    pub(in crate::app) fn closed_reason(&self) -> Option<String> {
        let c = self.current_channel()?;
        let guild = self.channel_guild(&c.id);
        if guild.is_some_and(|g| self.servers.pending.contains(g)) {
            return Some(tr("Accept this server's rules to talk here.").into());
        }
        if self.can(&c.id, perm::SEND_MESSAGES) {
            return None;
        }
        let until = guild
            .and_then(|g| self.guilds.info(g))
            .filter(|i| i.timed_out(now()))
            .and_then(|i| i.timeout_until.as_deref())
            .and_then(crate::model::epoch_seconds);
        Some(match until {
            Some(t) => tf!("You're timed out for another {span}.", span = span(t - now())),
            None => tr("You don't have permission to send messages here.").into(),
        })
    }

    /// Whether we may add a reaction of our own in the open channel.
    pub(in crate::app) fn can_react(&self) -> bool {
        let Some(c) = self.current_channel() else { return false };
        !self.is_closed_channel() && self.can(&c.id, perm::ADD_REACTIONS)
    }

    /// Whether we may delete someone else's message in the open channel.
    pub(in crate::app) fn can_moderate(&self) -> bool {
        // Unlike posting, this isn't offered on a guess before our roles arrive.
        self.current_channel().is_some_and(|c| self.roles_known(&c.id) && self.can(&c.id, perm::MANAGE_MESSAGES))
    }

    fn roles_known(&self, channel: &str) -> bool {
        self.channel_guild(channel)
            .and_then(|g| self.guilds.info(g))
            .is_some_and(|i| !i.roles.is_empty())
    }

    /// Seconds until we may post in the open channel.
    pub(in crate::app) fn slow_left(&self) -> i64 {
        let until = self.location.channel.as_ref().and_then(|c| self.servers.slow.get(c));
        until.map_or(0, |t| (t - now()).max(0))
    }

    /// Our message was sent: a slow channel now makes us wait.
    pub(in crate::app) fn start_slowmode(&mut self, channel: &str) {
        let delay = self.channel(channel).map_or(0, |c| c.rate_limit_per_user);
        let exempt = self.can(channel, perm::MANAGE_MESSAGES) || self.can(channel, perm::MANAGE_CHANNELS);
        if delay > 0 && !(self.roles_known(channel) && exempt) {
            self.servers.slow.insert(channel.to_owned(), now() + i64::from(delay));
        }
    }

    /// A refused message that says how long to wait.
    pub(in crate::app) fn note_slowmode_error(&mut self, channel: &str, seconds: f64) {
        self.servers.slow.insert(channel.to_owned(), now() + seconds.ceil() as i64);
    }

    pub(super) fn slow_tick(&mut self, tx: &mut Tx) -> bool {
        if self.servers.slow.is_empty() {
            return false;
        }
        let visible = !self.is_behind() && self.location.channel.as_ref().is_some_and(|c| self.servers.slow.contains_key(c));
        let now = now();
        self.servers.slow.retain(|_, t| *t > now);
        if visible && self.location.channel.as_ref().is_some_and(|c| self.servers.slow.contains_key(c)) {
            tx.wake_after(std::time::Duration::from_secs(1));
        }
        visible
    }

    /// The age-restricted channel that must be confirmed first.
    pub(in crate::app) fn age_gate(&self) -> Option<&Channel> {
        self.unconfirmed(self.current_channel()?)
    }

    /// The age-restricted channel a channel or thread is in, until it is confirmed.
    pub(in crate::app) fn unconfirmed<'a>(&'a self, c: &'a Channel) -> Option<&'a Channel> {
        let parent = c.is_thread().then(|| c.parent_id.as_deref().and_then(|p| self.channel(p))).flatten();
        let c = parent.unwrap_or(c);
        (c.nsfw && !self.local.adult.contains(&c.id)).then_some(c)
    }

    pub(super) fn follow_items(&self, c: &Channel, items: &mut Vec<MenuItem>) {
        if c.kind != NEWS {
            return;
        }
        let source = c.id.clone();
        items.push(MenuItem::new(tr("Follow"), move |s, tx| {
            let choices: Vec<(String, String)> = s
                .guilds
                .list()
                .iter()
                .flat_map(|g| s.channels.get(&g.id).into_iter().flatten().map(move |c| (g, c)))
                .filter(|(_, c)| c.kind == 0 && s.can(&c.id, perm::MANAGE_WEBHOOKS))
                .map(|(g, c)| (c.id.clone(), format!("#{} in {}", c.title(), g.name)))
                .collect();
            let Some(first) = choices.first().map(|c| c.0.clone()) else {
                return s.toast(tr("You need a server where you can manage webhooks"));
            };
            let source = source.clone();
            let fields = vec![Field::choice("to", tr("Post this channel's announcements in"), choices, &first)];
            s.open_dialog(Dialog::new(tr("Follow channel"), tr("Follow"), fields, move |s, v, _| {
                let body = json!({"webhook_channel_id": v.text("to")});
                s.submit_call(Request::post(format!("/channels/{source}/followers"), body), |s, _, _| s.toast(tr("Channel followed")));
            }), tx);
        }));
    }

    pub(super) fn publish_items(&self, m: &Message, items: &mut Vec<MenuItem>) {
        let news = self.channel(&m.channel_id).is_some_and(|c| c.kind == NEWS);
        let allowed = if self.is_mine(m) {
            self.can(&m.channel_id, perm::SEND_MESSAGES)
        } else {
            self.can(&m.channel_id, perm::MANAGE_MESSAGES)
        };
        if !news || !allowed || m.flags & CROSSPOSTED != 0 {
            return;
        }
        let (channel, id) = (m.channel_id.clone(), m.id.clone());
        items.push(MenuItem::new(tr("Publish"), move |s, _| {
            let (c, id) = (channel.clone(), id.clone());
            s.call(Request::post(format!("/channels/{c}/messages/{id}/crosspost"), json!({})), move |s, result, _| match result {
                Ok(_) => {
                    s.timeline.messages.update(&c, &id, |m| m.flags |= CROSSPOSTED);
                    s.toast(tr("Published"));
                }
                Err(e) => s.overlays.notice = Some(tf!("Could not publish: {e}", e = e)),
            });
        }));
    }
}

/// `90` as `1m 30s`.
pub(in crate::app) fn span(seconds: i64) -> String {
    let (d, h, m, s) = (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60, seconds % 60);
    match (d, h, m) {
        (0, 0, 0) => format!("{s}s"),
        (0, 0, _) => format!("{m}m {s}s"),
        (0, _, _) => format!("{h}h {m}m"),
        _ => format!("{d}d {h}h"),
    }
}

/// Asks before showing an age-restricted channel.
pub(in crate::app) fn age_view(c: &Channel, p: &Pal) -> El {
    let id = c.id.clone();
    col()
        .w_full()
        .grow(1.0)
        .center()
        .gap(sc(12.0))
        .child(text(tr("Age-restricted channel")).font(style(22.0, 700.0)).color(p.text))
        .child(text(tr("It may contain adult content. Are you old enough to see it?")).font(style(15.0, 400.0)).color(p.muted).align(rune::Align::Center).max_w_full().wrap())
        .child(
            row()
                .gap(sc(8.0))
                .child(button("age-back", tr("Go back"), Tone::Plain, p, |s, _| s.set_channel(None)))
                .child(button("age-continue", tr("Continue"), Tone::Danger, p, move |s, _| {
                    s.local.adult.insert(id.clone());
                })),
        )
}

pub(in crate::app) fn scene_age_gate(s: &mut State) {
    scene_main(s);
    let mut c = s.channel("20").expect("scene channel").clone();
    c.nsfw = true;
    s.channels.upsert("100", c);
}

pub(in crate::app) fn scene_no_permission(s: &mut State) {
    scene_main(s);
    s.composing.take_reply();
    let everyone = crate::model::GuildRole {
        id: "100".into(),
        permissions: perm::VIEW_CHANNEL,
        ..Default::default()
    };
    s.guilds.set_info("100".into(), GuildInfo { roles: vec![everyone], ..Default::default() });
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;
    use crate::model::{GuildRole, Overwrite};

    fn limit(s: &mut State, permissions: u64) {
        let role = GuildRole { id: "100".into(), permissions, ..Default::default() };
        s.guilds.set_info("100".into(), GuildInfo { roles: vec![role], ..Default::default() });
    }

    #[test]
    fn channels_without_view_disappear_everywhere() {
        let (mut s, _rx) = testing::state();
        limit(&mut s, perm::VIEW_CHANNEL | perm::SEND_MESSAGES);
        let mut c = s.channel("22").unwrap().clone();
        c.permission_overwrites = vec![Overwrite { id: "100".into(), deny: perm::VIEW_CHANNEL, ..Default::default() }];
        s.channels.upsert("100", c);
        let c = s.channel("22").unwrap().clone();
        assert!(!s.visible(&c) && s.visible(&s.channel("20").unwrap().clone()));
        s.unread.set_unread("22");
        s.unread.set_count("22", 3);
        assert!(!s.has_unread(&c) && s.guild_badge("100") == 0);
        assert!(!s.navigable("100", &HashSet::new()).iter().any(|c| c.id == "22"));
        s.location.screen = Screen::Main;
        let mut rt = rune::Runtime::new(s, view, (1040.0, 700.0), rune::Env::new(true, 1.0));
        for _ in 0..3 {
            rt.settle_all();
            rt.frame(1.0 / 60.0);
        }
        assert!(!rt.elements().iter().any(|e| e.key.as_deref() == Some("chan-22")));
        assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("chan-20")));
    }

    #[test]
    fn the_message_box_closes_without_permission_or_while_timed_out() {
        let (mut s, _rx) = testing::state();
        limit(&mut s, perm::VIEW_CHANNEL | perm::ADD_REACTIONS);
        assert!(s.is_read_only_channel() && s.can_react() && !s.can_moderate());
        assert!(s.closed_reason().unwrap().contains("permission"));
        limit(&mut s, perm::VIEW_CHANNEL | perm::SEND_MESSAGES);
        assert!(s.closed_reason().is_none() && !s.can_react());
        let until = chrono::Utc::now() + chrono::Duration::hours(2);
        s.guilds.info_mut("100").unwrap().timeout_until = Some(until.to_rfc3339());
        assert!(s.closed_reason().unwrap().contains("timed out for another"));
    }

    #[test]
    fn only_the_visible_slowmode_countdown_redraws() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        s.note_slowmode_error("22", 60.0);
        assert!(!s.slow_tick(&mut tx));
        s.set_channel(Some("22".into()));
        assert!(s.slow_tick(&mut tx));
        s.note_slowmode_error("22", 0.0);
        assert!(s.slow_tick(&mut tx));
        assert!(!s.slow_tick(&mut tx));
    }

    #[test]
    fn a_slow_channel_counts_down_unless_exempt() {
        let (mut s, _rx) = testing::state();
        let mut c = s.channel("20").unwrap().clone();
        c.rate_limit_per_user = 30;
        s.channels.upsert("100", c);
        limit(&mut s, perm::VIEW_CHANNEL | perm::SEND_MESSAGES | perm::MANAGE_MESSAGES);
        s.start_slowmode("20");
        assert_eq!(s.slow_left(), 0);
        limit(&mut s, perm::VIEW_CHANNEL | perm::SEND_MESSAGES);
        s.start_slowmode("20");
        assert!((29..=30).contains(&s.slow_left()));
        s.composing.draft_mut().text = "hi".into();
        assert!(!s.can_send());
        s.note_slowmode_error("20", 0.0);
        assert!(s.can_send());
    }

    #[test]
    fn publishing_marks_the_message_once() {
        let (mut s, mut rx) = testing::state();
        let mut c = s.channel("20").unwrap().clone();
        c.kind = NEWS;
        s.channels.upsert("100", c);
        let m = s.timeline.messages["20"][0].clone();
        let mut items = Vec::new();
        s.publish_items(&m, &mut items);
        items[0].run(&mut s, &mut Tx::default());
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!(r.path, format!("/channels/20/messages/{}/crosspost", m.id));
        s.answer_call(id, Ok(json!({})), &mut Tx::default());
        items.clear();
        s.publish_items(&s.timeline.messages["20"][0].clone(), &mut items);
        assert!(items.is_empty());
    }
}
