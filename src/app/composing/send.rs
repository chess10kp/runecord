use crate::app::*;

impl State {
    pub fn send_draft(&mut self, tx: &mut Tx) {
        if !self.can_send() || self.is_read_only_channel() {
            return;
        }
        let Some(content) = self.message_or_command(tx) else {
            return;
        };
        let files = self.upload_files();
        self.post_message(content, files, tx);
    }

    /// Posts to the open channel, as a reply when one is being written. With files the box is
    /// kept until the upload succeeds.
    pub(in crate::app) fn upload_files(&self) -> Vec<UploadFile> {
        self.composing
            .attachments()
            .iter()
            .map(|file| UploadFile {
                source: file.source.clone(),
                filename: self.upload_name(file),
                content_type: file.content_type.clone(),
            })
            .collect()
    }

    pub(in crate::app) fn post_message(&mut self, content: String, files: Vec<UploadFile>, tx: &mut Tx) {
        let Some(channel) = self.location.channel.clone() else {
            return;
        };
        self.session.next_nonce += 1;
        let nonce = format!("{}", 1_000_000_000_000_000_000u64 + self.session.next_nonce);
        let caps = self.upload_limits();
        let (max_file_bytes, max_total_bytes) = (caps.file_bytes(), caps.total_bytes());
        let reply_to = self.composing.replying().map(str::to_owned);
        let (content, mut extra) = self.message_options(&content);
        if let Some(described) = self.upload_descriptions().filter(|_| !files.is_empty()) {
            extra["attachments"] = described;
        }
        self.composing.sending(nonce.clone(), !files.is_empty());
        self.cmd(Cmd::Send {
            channel,
            content,
            nonce,
            reply_to,
            files,
            max_file_bytes,
            max_total_bytes,
            extra,
        });
        self.scroll_to_newest(tx);
    }

    pub fn start_reply(&mut self, id: &str, tx: &mut Tx) {
        if self.is_read_only_channel() || self.is_ephemeral(id) {
            return;
        }
        self.composing.reply_to(id.to_owned());
        tx.focus("composer", false);
    }

    pub(in crate::app) fn reply_target(&self) -> Option<&Message> {
        let id = self.composing.replying()?;
        self.location.channel
            .as_ref()
            .and_then(|c| self.timeline.messages.get(c))?
            .iter()
            .find(|m| m.id == id)
    }

    pub(in crate::app) fn message_sent(&mut self, nonce: String, m: Message, tx: &mut Tx) {
        self.start_slowmode(&m.channel_id);
        self.composing.end_upload(&nonce, true);
        let here = self.location.channel.as_deref() == Some(m.channel_id.as_str());
        let is_dm = self.is_dm_message(&m);
        let channel_id = m.channel_id.clone();
        let message_id = m.id.clone();
        if here && self.timeline.viewing_around {
            self.jump_to_present(tx);
        } else {
            self.insert_message(m);
        }
        if is_dm {
            self.note_dm_message(&channel_id, &message_id);
        }
        if here {
            if let Some(channel) = self.location.channel.clone() {
                self.request_ack(&channel);
            }
            self.scroll_to_newest(tx);
        }
    }
}

/// Wrapped lines the message composer shows before it scrolls.
pub(in crate::app) const COMPOSER_MAX_LINES: usize = 8;

/// Buttons at the end of the message box.
pub(in crate::app) fn composer_tools(s: &State, p: &Pal) -> El {
    let emoji = s.composing.emoji_picker.as_ref().is_some_and(|e| e.message.is_none());
    row()
        .gap(sc(2.0))
        .mr(6.0)
        .center_y()
        .child(
            el().key(PickerOrigin::Gifs.key())
                .role("button")
                .label(tr("GIFs"))
                .help(tr("GIFs"))
                .focusable(true)
                .size(sc(32.0), sc(32.0))
                .center()
                .radius(sc(4.0))
                .fill(if s.composing.gifs.is_some() { p.selected } else { Color::TRANSPARENT })
                .reacts(p.selected)
                .child(text("GIF").font(style(11.0, 800.0)).color(p.muted))
                .on_press(|s: &mut State, tx: &mut Tx| s.toggle_gif_picker_from(PickerOrigin::Gifs, tx)),
        )
        .child(icons::icon_button(PickerOrigin::Stickers.key(), tr("Stickers"), &icons::STICKER, s.sticker_picker_open(), p, |s, tx| {
            s.toggle_sticker_picker_from(PickerOrigin::Stickers, tx)
        }))
        .child(icons::icon_button(PickerOrigin::Emoji.key(), tr("Emoji"), &icons::EMOJI, emoji, p, |s, tx| {
            if s.composing.emoji_picker.as_ref().is_some_and(|e| e.message.is_none()) {
                s.dismiss_picker(tx);
            } else if s.composer_available() {
                s.show_emoji_picker_from(None, PickerOrigin::Emoji, tx);
            }
        }))
}
