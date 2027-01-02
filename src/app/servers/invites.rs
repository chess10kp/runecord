//! Joining, making and leaving servers, with their rules and onboarding.

use super::*;

#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::app) struct Invite {
    code: String,
    guild: Guild,
    members: u64,
    online: u64,
}

/// The code in an invite link.
pub(in crate::app) fn parse_invite(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or(url);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    let code = ["discord.gg/", "discord.com/invite/", "discordapp.com/invite/"]
        .into_iter()
        .find_map(|p| rest.strip_prefix(p))?;
    let code = code.split(['?', '#', '/']).next()?;
    let ok = |c: char| c.is_ascii_alphanumeric() || c == '-';
    (!code.is_empty() && code.chars().all(ok)).then_some(code)
}

/// The code in a template's link, or typed alone.
fn parse_template(typed: &str) -> Option<&str> {
    let bare = typed.trim().trim_start_matches("https://").trim_start_matches("http://");
    let code = ["discord.new/", "discord.com/template/"].iter().find_map(|h| bare.strip_prefix(h)).unwrap_or(bare);
    let code = code.split(['?', '#', '/']).next()?;
    (!code.is_empty() && code.chars().all(|c| c.is_ascii_alphanumeric())).then_some(code)
}

/// Invite codes in a message, without repeats.
fn codes(content: &str) -> Vec<&str> {
    let mut found = Vec::new();
    if !content.contains("discord") {
        return found;
    }
    for word in content.split(|c: char| c.is_whitespace() || "<>()[]\"'`".contains(c)) {
        if let Some(code) = parse_invite(word.trim_end_matches(['.', ',', '!', '?', ':', ';']))
            && !found.contains(&code)
        {
            found.push(code);
        }
    }
    found
}

fn parse(v: &Value) -> Option<Invite> {
    let g = &v["guild"];
    Some(Invite {
        code: v["code"].as_str()?.to_owned(),
        guild: serde_json::from_value(json!({"id": g["id"], "name": g["name"], "icon": g["icon"]})).ok()?,
        members: v["approximate_member_count"].as_u64().unwrap_or(0),
        online: v["approximate_presence_count"].as_u64().unwrap_or(0),
    })
}

impl State {
    /// Looks up invites in the messages on screen, once each.
    pub(in crate::app) fn request_invites(&mut self) {
        let new: Vec<String> = self
            .visible_history()
            .flat_map(|m| codes(&m.content))
            .filter(|c| !self.servers.invites.contains_key(*c))
            .map(str::to_owned)
            .collect();
        for code in new {
            self.look_up_invite(code);
        }
    }

    fn look_up_invite(&mut self, code: String) {
        self.servers.invites.insert(code.clone(), None);
        let path = format!("/invites/{code}?with_counts=true&with_expiration=true");
        self.call(Request::get(path), move |s, result, _| {
            let result = result.and_then(|v| parse(&v).ok_or_else(|| tr("it isn't a server invite").into()));
            s.servers.invites.insert(code, Some(result));
        });
    }

    fn join(&mut self, code: &str, tx: &mut Tx) {
        let known = match self.servers.invites.get(code) {
            Some(Some(Ok(i))) if self.guilds.list().iter().any(|g| g.id == i.guild.id) => Some(i.guild.id.clone()),
            _ => None,
        };
        if let Some(guild) = known {
            return self.visit_guild(&guild, tx);
        }
        self.call(Request::post(format!("/invites/{code}"), json!({})), |s, result, tx| match result {
            Ok(v) => s.await_guild(&v["guild"], tx),
            Err(e) => s.overlays.notice = Some(tf!("Could not join: {e}", e = e)),
        });
    }

    /// Opens a server we just joined or made; its channels come from the gateway.
    pub(super) fn await_guild(&mut self, guild: &Value, tx: &mut Tx) {
        self.close_dialog();
        let Some(id) = guild["id"].as_str() else { return };
        if self.channels.get(id).is_some() {
            self.visit_guild(id, tx);
            self.start_onboarding(id, false);
        } else {
            self.servers.awaited = Some(id.to_owned());
        }
    }

    pub(in crate::app) fn open_invite(&mut self, code: &str) {
        let code = code.to_owned();
        let path = format!("/invites/{code}?with_counts=true&with_expiration=true");
        self.call(Request::get(path), move |s, result, tx| match result.map(|v| parse(&v)) {
            Ok(Some(i)) => {
                let words = tf!("{members} members, {online} online", members = i.members, online = i.online);
                let name = i.guild.name.clone();
                s.servers.invites.insert(code.clone(), Some(Ok(i)));
                s.open_dialog(Dialog::new(tf!("Join {name}?", name = name), tr("Join"), vec![Field::note(words)], move |s, _, tx| {
                    s.close_dialog();
                    s.join(&code, tx)
                }), tx);
            }
            Ok(None) => s.overlays.notice = Some(tr("That invite isn't for a server.").into()),
            Err(e) => s.overlays.notice = Some(tf!("That invite doesn't work: {e}", e = e)),
        });
    }

    pub(in crate::app) fn add_server_menu(&self) -> Vec<MenuItem> {
        vec![
            MenuItem::new(tr("Join with an invite"), |s, tx| s.ask_join_server(tx)),
            MenuItem::new(tr("Create a server"), |s, tx| s.ask_create_server(tx)),
            MenuItem::new(tr("Create a server from a template"), |s, tx| s.ask_template(tx)),
            MenuItem::new(tr("Discover servers"), |s, _| s.open_discovery()),
        ]
    }

    pub(in crate::app) fn ask_join_server(&mut self, tx: &mut Tx) {
        let fields = vec![Field::text("link", tr("Invite link or code"), "")];
        self.open_dialog(Dialog::new(tr("Join a server"), tr("Continue"), fields, |s, v, _| {
            let typed = v.text("link").trim().to_owned();
            let code = parse_invite(&typed).unwrap_or(&typed);
            if code.is_empty() || !code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                return s.dialog_error(tr("Enter an invite like discord.gg/example."));
            }
            let code = code.to_owned();
            s.close_dialog();
            s.open_invite(&code);
        }), tx);
    }

    pub(in crate::app) fn ask_create_server(&mut self, tx: &mut Tx) {
        let name = self.session.me.as_ref().map_or(String::new(), |m| tf!("{display}'s server", display = m.display()));
        let fields = vec![Field::text("name", tr("Server name"), &name)];
        self.open_dialog(Dialog::new(tr("Create a server"), tr("Create"), fields, |s, v, _| {
            let name = v.text("name").trim().to_owned();
            if !(2..=100).contains(&name.chars().count()) {
                return s.dialog_error(tr("A server name has 2 to 100 characters."));
            }
            s.submit_call(Request::post("/guilds", json!({"name": name})), |s, v, tx| s.await_guild(&v, tx));
        }), tx);
    }

    pub(in crate::app) fn ask_template(&mut self, tx: &mut Tx) {
        let fields = vec![Field::text("link", tr("Template link or code"), "")];
        self.open_dialog(Dialog::new(tr("Create a server from a template"), tr("Continue"), fields, |s, v, _| {
            let Some(code) = parse_template(v.text("link")).map(str::to_owned) else {
                return s.dialog_error(tr("Enter a template like discord.new/example."));
            };
            s.submit_call(Request::get(format!("/guilds/templates/{code}")), move |s, t, tx| s.show_template(&code, &t, tx));
        }), tx);
    }

    fn show_template(&mut self, code: &str, t: &Value, tx: &mut Tx) {
        let source = &t["serialized_source_guild"];
        let many = |k: &str| source[k].as_array().map_or(0, Vec::len);
        let mut fields = vec![Field::note(tf!("{channels} channels and {roles} roles, used {times} times", channels = many("channels"), roles = many("roles"), times = t["usage_count"].as_u64().unwrap_or(0)))];
        fields.extend(t["description"].as_str().filter(|d| !d.is_empty()).map(Field::note));
        fields.push(Field::text("name", tr("Server name"), t["name"].as_str().unwrap_or_default()));
        let path = format!("/guilds/templates/{code}");
        let title = tf!("Template: {name}", name = t["name"].as_str().unwrap_or_default());
        self.open_dialog(Dialog::new(title, tr("Create"), fields, move |s, v, _| {
            let name = v.text("name");
            if !(2..=100).contains(&name.chars().count()) {
                return s.dialog_error(tr("A server name has 2 to 100 characters."));
            }
            s.submit_call(Request::post(path.clone(), json!({"name": name})), |s, v, tx| s.await_guild(&v, tx));
        }), tx);
    }

    pub(super) fn membership_items(&self, guild: &str, items: &mut Vec<MenuItem>) {
        if self.servers.pending.contains(guild) {
            let g = guild.to_owned();
            items.push(MenuItem::new(tr("Accept the rules"), move |s, _| s.open_rules(&g)));
        }
        let g = guild.to_owned();
        items.push(MenuItem::new(tr("Channels and roles for me"), move |s, _| s.start_onboarding(&g, true)));
        let owner = self.guilds.info(guild).and_then(|i| i.owner_id.as_deref());
        if owner.is_some_and(|o| self.is_me(o)) {
            return;
        }
        let g = guild.to_owned();
        let name = self.guilds.list().iter().find(|x| x.id == guild).map_or(String::new(), |x| x.name.clone());
        items.push(MenuItem::danger(tr("Leave server"), move |s, tx| {
            let g = g.clone();
            let ask = tf!("Leave {name}? You need a new invite to come back.", name = name);
            s.open_dialog(Dialog::confirm(tr("Leave server"), ask, tr("Leave"), move |s, _, _| {
                // The gateway then says the server is gone.
                s.submit_call(Request::delete(format!("/users/@me/guilds/{g}")).body(json!({"lurking": false})), |_, _, _| {});
            }), tx);
        }));
    }

    pub(super) fn pending_dispatch(&mut self, kind: &str, data: &Value) -> bool {
        let me = self.session.me.as_ref().map(|m| m.id.clone()).unwrap_or_default();
        let mut note = |guild: &Value, member: &Value| {
            if let Some(g) = guild.as_str() {
                match member["pending"].as_bool() {
                    Some(true) => _ = self.servers.pending.insert(g.to_owned()),
                    Some(false) => _ = self.servers.pending.remove(g),
                    None => {}
                }
            }
        };
        let own = |m: &&Value| m["user"]["id"] == me.as_str() || m["user_id"] == me.as_str();
        match kind {
            "READY" => {
                let guilds = data["guilds"].as_array().into_iter().flatten();
                for (g, list) in guilds.zip(data["merged_members"].as_array().into_iter().flatten()) {
                    if let Some(m) = list.as_array().into_iter().flatten().find(own) {
                        note(&g["id"], m);
                    }
                }
            }
            "GUILD_CREATE" => {
                if let Some(m) = data["members"].as_array().into_iter().flatten().find(own) {
                    note(&data["id"], m);
                }
            }
            "GUILD_MEMBER_UPDATE" if own(&data) => note(&data["guild_id"], data),
            _ => return false,
        }
        true
    }

    /// The server whose rules we still have to accept, if it's open.
    pub(in crate::app) fn rules_wanted(&self) -> Option<&str> {
        self.location.guild.as_deref().filter(|g| self.servers.pending.contains(*g))
    }

    pub(in crate::app) fn open_rules(&mut self, guild: &str) {
        let guild = guild.to_owned();
        self.call(Request::get(format!("/guilds/{guild}/member-verification?with_guild=false")), move |s, result, tx| {
            match result {
                Ok(form) => s.show_rules(guild, form, tx),
                Err(e) => s.overlays.notice = Some(tf!("Could not load the server's rules: {e}", e = e)),
            }
        });
    }

    fn show_rules(&mut self, guild: String, form: Value, tx: &mut Tx) {
        const KEYS: [&str; 10] = ["f0", "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9"];
        let questions: Vec<Value> = form["form_fields"].as_array().cloned().unwrap_or_default();
        let mut fields = Vec::new();
        for (key, q) in KEYS.into_iter().zip(&questions) {
            let label = q["label"].as_str().unwrap_or(tr("Question")).to_owned();
            let strings = |v: &Value| -> Vec<String> {
                v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_owned)).collect()
            };
            match q["field_type"].as_str().unwrap_or_default() {
                "TERMS" => {
                    let rules = strings(&q["values"]);
                    fields.extend(rules.iter().enumerate().map(|(i, r)| Field::note(format!("{}. {r}", i + 1))));
                    fields.push(Field::toggle(key, label, false));
                }
                "MULTIPLE_CHOICE" => {
                    let choices = strings(&q["choices"]).into_iter().enumerate().map(|(i, c)| (i.to_string(), c));
                    fields.push(Field::choice(key, label, choices, "0"));
                }
                "PARAGRAPH" => fields.push(Field::area(key, label, "")),
                _ => fields.push(Field::text(key, label, "")),
            }
        }
        let version = form["version"].clone();
        self.open_dialog(Dialog::new(tr("Server rules"), tr("Submit"), fields, move |s, v, _| {
            let mut answered = questions.clone();
            for (key, q) in KEYS.into_iter().zip(answered.iter_mut()) {
                let response = match q["field_type"].as_str().unwrap_or_default() {
                    "TERMS" => json!(v.on(key)),
                    "MULTIPLE_CHOICE" => json!(v.text(key).parse::<u64>().unwrap_or(0)),
                    _ => json!(v.text(key).trim()),
                };
                if q["required"] != false && (response == json!(false) || response == json!("")) {
                    return s.dialog_error(tr("Answer every required question to continue."));
                }
                q["response"] = response;
            }
            let body = json!({"version": version, "form_fields": answered});
            let g = guild.clone();
            s.submit_call(Request::put(format!("/guilds/{g}/requests/@me"), body), move |s, v, _| {
                // Servers that review applications answer with one still waiting.
                if v["application_status"] == "SUBMITTED" {
                    s.toast(tr("Sent: a moderator will review it"));
                } else {
                    s.servers.pending.remove(&g);
                    s.toast(tr("You can talk here now"));
                }
            });
        }), tx);
    }

    /// Asks a server's onboarding questions; `asked` when chosen from its menu.
    pub(super) fn start_onboarding(&mut self, guild: &str, asked: bool) {
        let g = guild.to_owned();
        self.call(Request::get(format!("/guilds/{g}/onboarding")), move |s, result, tx| {
            let v = match result {
                Ok(v) => v,
                Err(e) if asked => return s.overlays.notice = Some(tf!("Could not load the server's questions: {e}", e = e)),
                Err(_) => Value::Null,
            };
            let prompts: Vec<Value> = v["prompts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|p| asked || p["in_onboarding"] == true)
                .cloned()
                .collect();
            if v["enabled"] == true && !prompts.is_empty() {
                s.show_onboarding(g, prompts, &v["responses"], asked, tx);
            } else if asked {
                s.toast(tr("This server has no questions to answer"));
            } else if s.servers.pending.contains(&g) {
                s.open_rules(&g);
            }
        });
    }

    fn show_onboarding(&mut self, guild: String, prompts: Vec<Value>, chosen: &Value, again: bool, tx: &mut Tx) {
        const KEYS: [&str; 12] = ["p0", "p1", "p2", "p3", "p4", "p5", "p6", "p7", "p8", "p9", "p10", "p11"];
        let picked = |id: &Value| chosen.as_array().is_some_and(|l| l.contains(id));
        let mut fields = Vec::new();
        for (key, p) in KEYS.into_iter().zip(&prompts) {
            let title = p["title"].as_str().unwrap_or_default().to_owned();
            let options = p["options"].as_array().into_iter().flatten().filter_map(|o| {
                let label = match o["description"].as_str().filter(|d| !d.is_empty()) {
                    Some(d) => format!("{} — {d}", o["title"].as_str()?),
                    None => o["title"].as_str()?.to_owned(),
                };
                Some((o["id"].as_str()?.to_owned(), label, picked(&o["id"])))
            });
            fields.push(Field::checks(key, title, options.collect::<Vec<_>>()));
        }
        let title = if again { tr("Channels and roles for me") } else { tr("Welcome") };
        self.open_dialog(Dialog::new(title, tr("Save"), fields, move |s, v, _| {
            let mut answers = Vec::new();
            for (key, p) in KEYS.into_iter().zip(&prompts) {
                let picked: Vec<&String> = v.many(key).iter().filter(|x| !x.is_empty()).collect();
                if p["required"] == true && picked.is_empty() {
                    let title = p["title"].as_str().unwrap_or_default();
                    return s.dialog_error(tf!("Answer \"{title}\" to continue.", title = title));
                }
                if p["single_select"] == true && picked.len() > 1 {
                    let title = p["title"].as_str().unwrap_or_default();
                    return s.dialog_error(tf!("Choose only one answer for \"{title}\".", title = title));
                }
                answers.extend(picked.into_iter().cloned());
            }
            let now = chrono::Utc::now().timestamp_millis();
            let seen: serde_json::Map<String, Value> =
                prompts.iter().filter_map(|p| Some((p["id"].as_str()?.to_owned(), json!(now)))).collect();
            let body = json!({
                "onboarding_responses": answers,
                "onboarding_prompts_seen": seen,
                "onboarding_responses_seen": answers.iter().map(|a| (a.clone(), json!(now))).collect::<serde_json::Map<_, _>>(),
            });
            let path = format!("/guilds/{guild}/onboarding-responses");
            let g = guild.clone();
            s.submit_call(if again { Request::put(path, body) } else { Request::post(path, body) }, move |s, _, _| {
                s.toast(tr("Saved"));
                if s.servers.pending.contains(&g) {
                    s.open_rules(&g);
                }
            });
        }), tx);
    }
}

/// Cards for the invites in a message.
pub(in crate::app) fn cards(s: &State, m: &Message, p: &Pal) -> Vec<El> {
    codes(&m.content)
        .into_iter()
        .filter_map(|code| Some((code, s.servers.invites.get(code)?)))
        .map(|(code, state)| {
            let line = |t: String, size: f32, weight: f32, color: Color| text(t).font(style(size, weight)).color(color);
            let card = row()
                .key(format!("invite-{}-{code}", m.id))
                .max_w(sc(420.0))
                .w_full()
                .padding(sc(12.0))
                .gap(sc(12.0))
                .center_y()
                .radius(sc(8.0))
                .fill(p.side)
                .border(1.0, p.edge);
            match state {
                None => card.child(line(tr("Loading invite…").into(), 14.0, 400.0, p.muted)),
                Some(Err(e)) => card.child(line(tf!("This invite doesn't work: {e}", e = e), 14.0, 400.0, p.muted).wrap().shrink()),
                Some(Ok(i)) => {
                    let joined = s.guilds.list().iter().any(|g| g.id == i.guild.id);
                    let code = code.to_owned();
                    card.child(avatar(s, &i.guild.name, &i.guild.id, 44.0, i.guild.icon_url(), p))
                        .child(
                            col()
                                .grow(1.0)
                                .shrink()
                                .gap(sc(2.0))
                                .child(line(i.guild.name.clone(), 15.0, 700.0, p.text))
                                .child(line(tf!("{online} online · {members} members", online = i.online, members = i.members), 12.0, 400.0, p.muted)),
                        )
                        .child(button(
                            format!("join-{}-{code}", m.id),
                            if joined { tr("Open") } else { tr("Join") },
                            Tone::Primary,
                            p,
                            move |s, tx| s.join(&code, tx),
                        ))
                }
            }
        })
        .collect()
}

pub(in crate::app) fn scene_invite(s: &mut State) {
    scene_main(s);
    s.composing.take_reply();
    let mut list = s.timeline.messages.take("20");
    list.truncate(3);
    list[1].content = "Come over: https://discord.gg/shaders".into();
    list[2].content = "This one is old: discord.gg/expired".into();
    s.timeline.messages.replace("20", list);
    let guild = Guild { id: "777".into(), name: "Shader Garden".into(), icon: None };
    let invite = Invite { code: "shaders".into(), guild, members: 1280, online: 214 };
    s.servers.invites.insert("shaders".into(), Some(Ok(invite)));
    s.servers.invites.insert("expired".into(), Some(Err("Unknown Invite".into())));
}

pub(in crate::app) fn scene_rules(s: &mut State) {
    scene_main(s);
    s.servers.pending.insert("100".into());
    let form = json!({"version": "1", "form_fields": [
        {"field_type": "TERMS", "label": "I've read and agree to the rules", "values": ["Be kind.", "No spam."], "required": true},
        {"field_type": "TEXT_INPUT", "label": "How did you find us?", "required": true}]});
    s.show_rules("100".into(), form, &mut Tx::default());
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    #[test]
    fn invite_links_are_found_in_text() {
        assert_eq!(parse_invite("https://discord.gg/abc-1?event=2"), Some("abc-1"));
        assert_eq!(parse_invite("discord.com/invite/xyz"), Some("xyz"));
        assert_eq!(parse_invite("https://discord.com/channels/1/2"), None);
        assert_eq!(parse_invite("https://evil.example/discord.gg/abc"), None);
        assert_eq!(codes("join <https://discord.gg/a> or discord.gg/b, again discord.gg/a."), ["a", "b"]);
    }

    #[test]
    fn a_template_is_shown_then_made_into_a_server() {
        assert_eq!(parse_template("https://discord.new/2TffvPucqHkN"), Some("2TffvPucqHkN"));
        assert_eq!(parse_template(" discord.com/template/abc?x=1"), Some("abc"));
        assert_eq!(parse_template("https://evil.example/abc"), None);
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.show_template("abc", &json!({"name": "Club", "usage_count": 3, "serialized_source_guild": {"channels": [{}, {}], "roles": [{}]}}), &mut tx);
        s.submit_dialog(&mut tx);
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.path.as_str(), r.body), ("/guilds/templates/abc", Some(json!({"name": "Club"}))));
        s.answer_call(id, Ok(json!({"id": "900"})), &mut tx);
        assert_eq!(s.servers.awaited.as_deref(), Some("900"));
    }

    #[test]
    fn joining_waits_for_the_server_then_asks_its_questions_and_rules() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.timeline.messages.edit("20", |l| l[0].content = "discord.gg/new".into());
        s.request_invites();
        assert!(testing::next_call(&mut rx).is_none(), "the message is off screen");
        let id = s.timeline.messages["20"][0].id.clone();
        s.timeline.visible_messages.insert(id);
        s.request_invites();
        s.request_invites();
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert!(r.path.starts_with("/invites/new?with_counts=true"));
        assert!(testing::next_call(&mut rx).is_none(), "each invite is looked up once");
        s.answer_call(id, Ok(json!({"code": "new", "guild": {"id": "900", "name": "New"}, "approximate_member_count": 5})), &mut tx);
        s.join("new", &mut tx);
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str()), ("POST", "/invites/new"));
        s.answer_call(id, Ok(json!({"guild": {"id": "900"}})), &mut tx);
        let me = s.session.me.as_ref().unwrap().id.clone();
        let data = json!({"id": "900", "name": "New", "channels": [{"id": "901", "type": 0, "name": "hi"}],
            "members": [{"user": {"id": me}, "roles": [], "pending": true}]});
        s.apply(Event::Dispatch { kind: "GUILD_CREATE".into(), data }, &mut tx);
        assert_eq!(s.location.guild.as_deref(), Some("900"));
        assert_eq!(s.rules_wanted(), Some("900"));
        let find = |rx: &mut _, path: &str| loop {
            let (id, r) = testing::next_call(rx).unwrap_or_else(|| panic!("no {path}"));
            if r.path == path {
                return (id, r);
            }
        };
        let (id, _) = find(&mut rx, "/guilds/900/onboarding");
        let prompts = json!({"enabled": true, "prompts": [{"id": "1", "title": "Who are you?", "required": true, "single_select": false,
            "in_onboarding": true, "options": [{"id": "11", "title": "Artist"}]}]});
        s.answer_call(id, Ok(prompts), &mut tx);
        s.submit_dialog(&mut tx);
        assert!(testing::next_call(&mut rx).is_none(), "a required question needs an answer");
        s.close_dialog();
        s.show_rules("900".into(), json!({"version": "v", "form_fields": [{"field_type": "TEXT_INPUT", "label": "Why?", "required": false}]}), &mut tx);
        s.submit_dialog(&mut tx);
        let (id, r) = find(&mut rx, "/guilds/900/requests/@me");
        assert_eq!(r.body.unwrap()["version"], "v");
        s.answer_call(id, Ok(json!({"application_status": "APPROVED"})), &mut tx);
        assert_eq!(s.rules_wanted(), None);
    }
}
