use crate::app::*;

impl State {
    pub(in crate::app) fn apply_reaction(
        &mut self,
        channel: &str,
        message: &str,
        emoji: Emoji,
        user: &str,
        add: bool,
        burst: Option<Vec<String>>,
    ) {
        let mine = self.session.me.as_ref().is_some_and(|u| u.id == user);
        self.timeline.messages.update(channel, message, |m| {
            let same = |e: &Emoji| e.id == emoji.id && e.name == emoji.name;
            let at = m.reactions.iter().position(|r| same(&r.emoji));
            if add {
                let i = at.unwrap_or_else(|| {
                    m.reactions.push(Reaction { emoji, ..Default::default() });
                    m.reactions.len() - 1
                });
                let r = &mut m.reactions[i];
                r.count += 1;
                if let Some(colors) = burst {
                    r.count_details.burst += 1;
                    r.me_burst |= mine;
                    if !colors.is_empty() {
                        r.burst_colors = colors;
                    }
                } else {
                    r.me |= mine;
                }
            } else if let Some(i) = at {
                let r = &mut m.reactions[i];
                r.count = r.count.saturating_sub(1);
                if burst.is_some() {
                    r.count_details.burst = r.count_details.burst.saturating_sub(1);
                    r.me_burst &= !mine;
                } else {
                    r.me &= !mine;
                }
                if r.count == 0 {
                    m.reactions.remove(i);
                }
            }
        });
    }

    /// Adds our reaction, or removes it when we already reacted. The gateway echo updates the list.
    pub fn toggle_reaction(&mut self, message: &str, emoji: &Emoji) {
        // Ours may be a super reaction: pressing it takes that one back.
        let only_super = self.message_reactions(message).iter().any(|r| r.me_burst && !r.me && r.emoji.id == emoji.id && r.emoji.name == emoji.name);
        self.react(message, emoji, only_super);
    }

    pub(crate) fn react(&mut self, message: &str, emoji: &Emoji, burst: bool) {
        if self.is_closed_channel() {
            return;
        }
        let Some(channel) = self.location.channel.clone() else {
            return;
        };
        let had = self
            .timeline.messages
            .message(&channel, message)
            .is_some_and(|m| {
                m.reactions
                    .iter()
                    .any(|r| if burst { r.me_burst } else { r.me } && r.emoji.id == emoji.id && r.emoji.name == emoji.name)
            });
        self.cmd(Cmd::React {
            channel,
            message: message.to_owned(),
            emoji_key: emoji.api_key(),
            add: !had,
            burst,
        });
    }
}
