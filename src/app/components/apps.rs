//! App commands on people and messages.

use super::*;

impl State {
    /// "Apps" in the menu of a person or message, when apps offer something for it.
    pub(super) fn app_items(&self, kind: u8, target: &str, items: &mut Vec<MenuItem>) {
        let commands: Vec<MenuItem> = self
            .context_commands(kind)
            .into_iter()
            .map(|c| {
                let (command, target) = (c.clone(), target.to_owned());
                MenuItem::new(format!("{} — {}", c.path, c.app_name), move |s, _| s.run_context_command(&command, &target))
            })
            .collect();
        if !commands.is_empty() {
            items.push(MenuItem::sub(tr("Apps"), commands));
        } else if self.commands_unknown() {
            items.push(MenuItem::new(tr("Load app commands"), |s, _| {
                s.load_commands();
                s.toast(tr("Loading app commands: open the menu again in a moment"));
            }));
        }
    }

    fn run_context_command(&mut self, command: &crate::slash::SlashCommand, target: &str) {
        let Some(channel) = self.location.channel.clone() else { return };
        let mut data = command.data(Vec::new(), &[]);
        data["target_id"] = target.into();
        if self.interact(crate::slash::RUN, &command.application_id, &channel, json!({"data": data}), Vec::new()).is_some() {
            self.toast(tf!("Running {path}", path = command.path));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;
    use crate::slash::{IndexSource, ON_MESSAGE, ON_USER, parse_index};

    #[test]
    fn commands_run_on_their_target_and_need_permission() {
        let (mut s, mut rx) = testing::state();
        s.slash.session = Some("sess".into());
        let command = |id: &str, kind: u8, name: &str, bits: Value| {
            json!({"id": id, "application_id": "77", "type": kind, "name": name, "version": "1", "default_member_permissions": bits})
        };
        let index = json!({"applications": [{"id": "77", "name": "Bot"}], "application_commands": [
            command("1", 2, "Warn", json!("2")), command("2", 3, "Translate", Value::Null), command("3", 1, "kick", json!("2")), command("4", 1, "ping", Value::Null)]});
        s.apply_command_index(IndexSource::Guild("100".into()), Ok(parse_index(index)));
        let names = |s: &State, kind| s.context_commands(kind).iter().map(|c| c.path.clone()).collect::<Vec<_>>();
        assert_eq!((names(&s, ON_USER), names(&s, ON_MESSAGE)), (vec!["Warn".to_owned()], vec!["Translate".to_owned()]));
        let role = crate::model::GuildRole { id: "100".into(), permissions: perm::VIEW_CHANNEL, ..Default::default() };
        s.guilds.set_info("100".into(), GuildInfo { roles: vec![role], ..Default::default() });
        assert!(names(&s, ON_USER).is_empty(), "kicking permission is missing");
        assert_eq!(s.context_commands(1).iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), ["ping"]);
        let mut items = Vec::new();
        s.app_items(ON_MESSAGE, "555", &mut items);
        let command = s.context_commands(ON_MESSAGE)[0].clone();
        s.run_context_command(&command, "555");
        let (_, r) = testing::next_call(&mut rx).unwrap();
        let body = r.body.unwrap();
        assert_eq!((items[0].label(), &body["data"]["target_id"], &body["data"]["type"]), ("Apps", &json!("555"), &json!(3)));
    }
}
