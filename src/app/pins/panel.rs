use crate::app::search::card::MessageCard;
use crate::app::*;

impl State {
    pub fn open_pins(&mut self, tx: &mut Tx) {
        let Some(channel) = self.location.channel.clone() else {
            return;
        };
        self.enter_panel(tx);
        self.show_panel(ChannelPanel::Pins);
        self.load_pins(channel);
        tx.focus_when_shown("pins-close", false);
    }

    fn load_pins(&mut self, channel: String) {
        let request = self.pins.start_load();
        self.cmd(Cmd::Pins { channel, request });
    }

    /// Reloads the open channel's pins: the shown list afresh, else in the background.
    pub(in crate::app) fn refresh_pins(&mut self, channel: String) {
        if self.location.panel == Some(ChannelPanel::Pins) {
            self.load_pins(channel);
        } else {
            let request = self.pins.start_refresh();
            self.cmd(Cmd::Pins { channel, request });
        }
    }

    pub fn set_message_pin(&mut self, channel: &str, message: &str, pinned: bool) {
        if self.is_ephemeral(message) {
            return;
        }
        self.cmd(Cmd::SetPin {
            channel: channel.to_owned(),
            message: message.to_owned(),
            pinned,
        });
    }

    pub(in crate::app) fn is_pinned(&self, m: &Message) -> bool {
        m.pinned.unwrap_or_else(|| {
            self.pins.is_pinned(&m.channel_id, &m.id)
        })
    }

    pub(in crate::app) fn set_pin_state(&mut self, channel: &str, id: &str, pinned: bool) {
        self.timeline.messages.update(channel, id, |message| message.pinned = Some(pinned));
        let shown = self.location.panel == Some(ChannelPanel::Pins)
            && self.location.channel.as_deref() == Some(channel);
        self.pins.set_pinned(channel, id, pinned, shown, || {
            self.timeline.messages.message(channel, id).cloned()
        });
    }
}

pub(in crate::app) fn pins_panel(s: &State, p: &Pal) -> El {
    let mut body = arrow_list(col())
        .key("pins")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .gap(sc(8.0))
        .padding(sc(16.0))
        .scroll(ScrollSpec::default());
    if s.pins.loading() {
        body = body.child(ghost_cards(tr("Loading pinned messages…"), p));
    } else if let Some(error) = s.pins.error() {
        body = body.child(failed("pins-retry", error.to_owned(), p, |s, _| {
            if let Some(channel) = s.location.channel.clone() {
                s.load_pins(channel);
            }
        }));
    } else if s.pins.loaded() && s.pins.list().is_empty() {
        body = body.child(empty_state(&icons::PIN, tr("No pinned messages in this channel."), None, None, p));
    }
    body = body.children(s.pins.list().iter().map(|m| {
        let (channel, id) = (m.channel_id.clone(), m.id.clone());
        let unpin = icons::icon_button(format!("unpin-{}", m.id), tr("Unpin message"), &icons::UNPIN, false, p, move |s, _| {
            s.set_message_pin(&channel, &id, false)
        });
        let card = MessageCard {
            key: format!("pinned-{}", m.id),
            label: tf!("Pinned message from {display}, {time}: {text}", display = m.author.display(), time = m.clock(), text = plain_text(s, m)),
            message: m,
            terms: &[],
            marked: s.location.panel_jump.as_deref() == Some(m.id.as_str()),
            action: Some(unpin.size(sc(24.0), sc(24.0))),
        };
        let (channel, id) = (m.channel_id.clone(), m.id.clone());
        let card = message_card(s, card, p).on_press(move |s: &mut State, tx: &mut Tx| s.jump_from_panel(&channel, &id, tx));
        access::list_row(s, card, &m.id)
    }));
    shell::panel_frame(tr("Pinned messages"), "pins-close", tr("Close pins"), p).child(body.slim_bar(p))
}
