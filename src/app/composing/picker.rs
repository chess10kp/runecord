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

    /// Opens the emoji picker; keyboard dismissal returns focus to the message's reaction
    /// button, or to the message box when composing.
    pub(in crate::app) fn show_emoji_picker(&mut self, message: Option<String>, tx: &mut Tx) {
        let origin = match &message {
            Some(m) => format!("reaction-picker-{m}"),
            None => "composer".into(),
        };
        self.show_emoji_picker_from(message, origin, tx);
    }

    /// Opens the emoji picker for `message` (or the message box), closing any other picker;
    /// dismissing it returns focus to `origin`.
    pub(in crate::app) fn show_emoji_picker_from(&mut self, message: Option<String>, origin: String, tx: &mut Tx) {
        self.begin_picker(origin);
        self.composing.emoji_picker = Some(EmojiPicker {
            message,
            ..EmojiPicker::default()
        });
        self.request_images();
        tx.focus_when_shown("emoji-picker-search", false);
    }

    pub fn close_emoji_picker(&mut self, tx: &mut Tx) {
        if self.composing.emoji_picker.is_some() {
            self.dismiss_picker(tx);
        }
    }

    /// Closes every other picker before one opens, remembering where focus goes back to.
    pub(in crate::app) fn begin_picker(&mut self, origin: String) {
        self.hide_picker();
        self.composing.picker_return = Some(origin);
    }

    /// Closes the open emoji, GIF or sticker picker without moving focus, for a press outside
    /// it that already put focus where it belongs. False when none was open.
    pub(in crate::app) fn hide_picker(&mut self) -> bool {
        self.composing.picker_return = None;
        let emoji = self.composing.emoji_picker.take().is_some();
        let gifs = self.close_gif_picker();
        let stickers = self.close_sticker_picker();
        emoji || gifs || stickers
    }

    /// Closes the open picker (Escape, its toggle, its close button) and returns focus to what
    /// opened it: its button, or the message box for a shortcut. False when none was open.
    pub(in crate::app) fn dismiss_picker(&mut self, tx: &mut Tx) -> bool {
        let origin = self.composing.picker_return.take();
        if !self.hide_picker() {
            return false;
        }
        tx.focus(origin.unwrap_or_else(|| "composer".into()), false);
        true
    }

    pub fn select_picker_emoji(&mut self, emoji: &Emoji, tx: &mut Tx) {
        let Some(picker) = self.composing.emoji_picker.as_ref() else {
            return;
        };
        match picker.message.clone() {
            Some(message) if picker.burst => self.react(&message, emoji, true),
            Some(message) => self.toggle_reaction(&message, emoji),
            None => {
                self.composing.draft_mut().insert(&emoji_markup(emoji));
                // Writing goes on in the box, whichever button opened the picker.
                self.hide_picker();
                tx.focus("composer", false);
                return;
            }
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
