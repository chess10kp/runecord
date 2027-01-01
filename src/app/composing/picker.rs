use crate::app::*;

impl State {
    pub(in crate::app) fn request_guild_emojis(&mut self, guild: &str) {
        if !self.guilds.ask_emojis(guild) {
            return;
        }
        self.cmd(Cmd::FetchGuildEmojis {
            guild: guild.to_owned(),
        });
    }

    pub fn retry_guild_emojis(&mut self, guild: &str) {
        self.guilds.forget_ask(guild);
        self.request_guild_emojis(guild);
    }

    pub fn toggle_emoji_picker(&mut self, message: &str, tx: &mut Tx) {
        if self.is_ephemeral(message) {
            return;
        }
        if self
            .composing.emoji_picker
            .as_ref()
            .is_some_and(|p| p.message.as_deref() == Some(message))
        {
            self.close_emoji_picker(tx);
            return;
        }
        self.show_emoji_picker(Some(message.to_owned()), tx);
    }

    pub(in crate::app) fn show_emoji_picker(&mut self, message: Option<String>, tx: &mut Tx) {
        self.composing.emoji_picker = Some(EmojiPicker {
            message,
            ..EmojiPicker::default()
        });
        self.request_images();
        tx.focus_when_shown("emoji-picker-search", false);
    }

    pub fn close_emoji_picker(&mut self, tx: &mut Tx) {
        let Some(picker) = self.composing.emoji_picker.take() else {
            return;
        };
        match picker.message {
            Some(message) => tx.focus(format!("reaction-picker-{message}"), false),
            None => tx.focus("composer", false),
        }
    }

    pub fn select_picker_emoji(&mut self, emoji: &Emoji, tx: &mut Tx) {
        let Some(picker) = self.composing.emoji_picker.as_ref() else {
            return;
        };
        match picker.message.clone() {
            Some(message) if picker.burst => self.react(&message, emoji, true),
            Some(message) => self.toggle_reaction(&message, emoji),
            None => self.composing.draft_mut().insert(&emoji_markup(emoji)),
        }
        self.close_emoji_picker(tx);
    }
}

/// How an emoji is written in message content.
pub(in crate::app) fn emoji_markup(e: &Emoji) -> String {
    let name = e.name.as_deref().unwrap_or("_");
    match &e.id {
        Some(id) => format!("<{}:{name}:{id}>", if e.animated { "a" } else { "" }),
        None => name.to_owned(),
    }
}
