use crate::app::*;

impl State {
    pub fn open_pins(&mut self, tx: &mut Tx) {
        let Some(channel) = self.location.channel.clone() else {
            return;
        };
        self.location.panel = Some(ChannelPanel::Pins);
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
    let mut body = col()
        .w_full()
        .grow(1.0)
        .shrink()
        .gap(sc(6.0))
        .padding(sc(16.0))
        .scroll(ScrollSpec::default());
    if s.pins.loading() {
        body = body.child(
            text(tr("Loading pinned messages…"))
                .font(style(14.0, 500.0))
                .color(p.muted)
                .padding(sc(8.0)),
        );
    } else if let Some(error) = s.pins.error() {
        body = body.child(
            text(error.to_owned())
                .font(style(14.0, 500.0))
                .color(p.danger)
                .w_full()
                .wrap()
                .padding(sc(8.0)),
        );
    } else if s.pins.loaded() && s.pins.list().is_empty() {
        body = body.child(
            text(tr("No pinned messages in this channel."))
                .font(style(14.0, 400.0))
                .color(p.muted)
                .padding(sc(8.0)),
        );
    }
    for m in s.pins.list() {
        let channel = m.channel_id.clone();
        let id = m.id.clone();
        let unpin_channel = m.channel_id.clone();
        let unpin_id = m.id.clone();
        body = body.child(
            col()
                .key(format!("pin-{}", m.id))
                .role("button")
                .label(tf!("Pinned message from {display}", display = m.author.display()))
                .w_full()
                .gap(sc(4.0))
                .padding(sc(12.0))
                .radius(sc(6.0))
                .fill(p.panel)
                .hover(p.hover)
                .child(
                    row()
                        .w_full()
                        .flex_wrap()
                        .gap(sc(8.0))
                        .center_y()
                        .child(
                            text(m.author.display().to_owned())
                                .font(style(14.0, 600.0))
                                .color(p.text)
                                .grow(1.0),
                        )
                        .child(
                            text(format!("{} · {}", m.date_label(), m.clock()))
                                .font(style(11.0, 400.0))
                                .color(p.muted),
                        )
                        .child(
                            el().key(format!("unpin-{}", m.id))
                                .role("button")
                                .label(tr("Unpin message"))
                                .h(sc(26.0))
                                .px(sc(8.0))
                                .center()
                                .radius(sc(4.0))
                                .hover(p.hover)
                                .child(text(tr("Unpin")).font(style(12.0, 600.0)).color(p.danger))
                                .on_press(move |s: &mut State| {
                                    s.set_message_pin(&unpin_channel, &unpin_id, false)
                                }),
                        ),
                )
                .child(
                    text(result_snippet(m))
                        .font(style(14.0, 400.0))
                        .color(p.body)
                        .w_full()
                        .wrap(),
                )
                .on_press(move |s: &mut State, _: &mut Tx| s.jump_to_message(&channel, &id, None)),
        );
    }
    col()
        .w_full()
        .grow(1.0)
        .shrink()
        .child(
            row()
                .w_full()
                .h(sc(48.0))
                .px(sc(16.0))
                .center_y()
                .child(
                    text(tr("Pinned messages"))
                        .font(style(16.0, 700.0))
                        .color(p.text)
                        .grow(1.0),
                )
                .child(
                    el().key("pins-close")
                        .role("button")
                        .label(tr("Close pins"))
                        .h(sc(28.0))
                        .px(sc(10.0))
                        .center()
                        .radius(sc(4.0))
                        .hover(p.hover)
                        .child(text(tr("Close")).font(style(13.0, 500.0)).color(p.muted))
                        .on_press(|s: &mut State| s.close_panel()),
                ),
        )
        .child(divider(p.edge))
        .child(body)
}
