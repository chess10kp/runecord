use crate::app::*;

impl State {
    pub fn start_edit(&mut self, id: &str, tx: &mut Tx) {
        if self.is_read_only_channel() {
            return;
        }
        let Some(m) = self
            .location.channel
            .as_ref()
            .and_then(|c| self.timeline.messages.get(c))
            .and_then(|l| l.iter().find(|m| m.id == id))
        else {
            return;
        };
        if !self.is_mine(m) {
            return;
        }
        self.composing.start_edit(id.to_owned(), &m.content);
        tx.focus_when_shown("edit-input", false);
    }

    pub fn commit_edit(&mut self, tx: &mut Tx) {
        let Some(e) = self.composing.take_edit() else { return };
        let Some(channel) = self.location.channel.clone() else {
            return;
        };
        let content = e.edit.text.trim();
        if let Some(m) = self.current_messages().iter().find(|m| m.id == e.id) {
            let keep: Vec<String> = m
                .attachments
                .iter()
                .filter(|a| !e.removed.contains(&a.id))
                .map(|a| a.id.clone())
                .collect();
            let fewer = keep.len() < m.attachments.len();
            if fewer || m.content != content {
                if content.is_empty() && keep.is_empty() && m.sticker_items.is_empty() {
                    // Discord refuses an empty message. The edit stays in case they decline.
                    let id = e.id.clone();
                    self.composing.resume_edit(e);
                    return self.ask_delete_message(&id, tx);
                }
                self.cmd(Cmd::EditMessage {
                    channel,
                    content: content.to_owned(),
                    id: e.id,
                    keep: fewer.then_some(keep),
                });
            }
        }
        tx.focus("composer", false);
    }

    pub(in crate::app) fn ask_delete_message(&mut self, id: &str, tx: &mut Tx) {
        let id = id.to_owned();
        // Enter answers the question rather than the edit behind it.
        tx.blur();
        self.open_dialog(
            dialog::Dialog::confirm(
                tr("Delete message"),
                tr("Are you sure you want to delete this message?"),
                tr("Delete"),
                move |s, _, tx| {
                    s.close_dialog();
                    if s.composing.stop_editing(&id) {
                        tx.focus("composer", false);
                    }
                    s.composing.arm_delete(id.clone());
                    s.delete_message(&id);
                },
            ),
            tx,
        );
    }

    /// First click arms the delete, the second sends it.
    pub fn delete_message(&mut self, id: &str) {
        if self.is_ephemeral(id) {
            return self.dismiss_message(id);
        }
        if self.is_closed_channel() {
            return;
        }
        if !self.composing.confirm_delete(id) {
            return;
        }
        if let Some(channel) = self.location.channel.clone() {
            self.cmd(Cmd::DeleteMessage {
                channel,
                id: id.to_owned(),
            });
        }
    }
}
