use crate::app::*;

impl State {
    /// "Bob is typing…" for the open channel.
    pub fn typing_line(&self) -> String {
        let names = self
            .location.channel
            .as_deref()
            .map(|c| self.typing.names(c, self.now))
            .unwrap_or_default();
        match names.as_slice() {
            [] => String::new(),
            [a] => tf!("{a} is typing…", a = a),
            [a, b] => tf!("{a} and {b} are typing…", a = a, b = b),
            _ => tr("Several people are typing…").into(),
        }
    }

    pub(in crate::app) fn receive_typing(&mut self, channel: String, user: String, name: Option<String>) {
        if self.session.me.as_ref().is_some_and(|u| u.id == user) || self.is_hidden(&user) {
            return;
        }
        let nick = self
            .channel_guild(&channel)
            .and_then(|g| self.member(g, &user)?.nick.clone());
        let name = nick
            .or(name)
            .or_else(|| {
                self.location.dms
                    .iter()
                    .flat_map(|c| c.recipients.iter())
                    .find(|u| u.id == user)
                    .map(|u| u.display().to_owned())
            })
            .unwrap_or_else(|| tr("Someone").into());
        let until = self.now + 8.0;
        let me = self.session.me.as_ref().map(|u| u.id.as_str());
        self.typing.start(me, channel, user, name, until);
    }
}
