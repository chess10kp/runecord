//! The questions new members answer, and the channels they all start with.

use super::settings::*;
use super::*;

/// Discord's limits.
const MOST_ANSWERS: usize = 50;

/// An id for something Discord doesn't know yet; it gives its own when saving.
fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let ms = (chrono::Utc::now().timestamp_millis() - 1_420_070_400_000).max(0) as u64;
    ((ms << 22) | (NEXT.fetch_add(1, Ordering::Relaxed) & 0xfff)).to_string()
}

/// What saving sends: everything, as Discord replaces the lists as a whole.
pub(super) fn body(d: &Draft) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    for key in ["prompts", "default_channel_ids", "enabled", "mode"] {
        out.insert(key.into(), d.value(key).clone());
    }
    for option in out["prompts"].as_array_mut().into_iter().flatten().flat_map(|p| p["options"].as_array_mut().into_iter().flatten()) {
        // Emoji are read as an object but written as fields.
        let emoji = option["emoji"].clone();
        option["emoji_id"] = emoji["id"].clone();
        option["emoji_name"] = emoji["name"].clone();
        option["emoji_animated"] = (emoji["animated"] == true).into();
    }
    out
}

fn prompts(s: &State) -> Vec<Value> {
    s.admin.draft.value("prompts").as_array().cloned().unwrap_or_default()
}

fn ids(v: &Value) -> Vec<&str> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).collect()
}

/// Channels everyone could be put in, ticked when `on` has them.
fn channels(s: &State, guild: &str, on: &Value) -> Vec<(String, String, bool)> {
    let on = ids(on);
    let all = pages::channel_choices(s, guild, "", |c| matches!(c.kind, 0 | 2 | 5 | 13 | 15 | 16));
    all.into_iter().filter_map(|(id, name)| Some((id.as_str()?.to_owned(), name))).map(|(id, name)| { let ticked = on.contains(&id.as_str()); (id, name, ticked) }).collect()
}

impl State {
    fn put_prompts(&mut self, change: impl FnOnce(&mut Vec<Value>)) {
        let mut list = prompts(self);
        change(&mut list);
        self.admin.draft.put("prompts", list.into());
    }

    fn ask_default_channels(&mut self, guild: &str, tx: &mut Tx) {
        let choices = channels(self, guild, self.admin.draft.value("default_channel_ids"));
        self.open_dialog(Dialog::new(tr("Default channels"), tr("Done"), vec![Field::checks("channels", tr("Everyone starts with these"), choices)], |s, v, _| {
            s.admin.draft.put("default_channel_ids", json!(v.many("channels")));
            s.close_dialog();
        }), tx);
    }

    /// Writes a question, or a new one with `at` past the last.
    fn ask_question(&mut self, at: usize, tx: &mut Tx) {
        let old = prompts(self).get(at).cloned().unwrap_or_else(|| json!({"id": new_id(), "type": 0, "title": "", "options": [], "single_select": false, "required": false, "in_onboarding": true}));
        let fields = vec![
            Field::text("title", tr("Question"), str_of(&old, "title")),
            Field::toggle("many", tr("People can choose several answers"), old["single_select"] != true),
            Field::toggle("required", tr("An answer is required"), old["required"] == true),
            Field::toggle("join", tr("Ask when people join, not only in Channels & Roles"), old["in_onboarding"] == true),
            Field::toggle("list", tr("Show the answers as a list to open"), old["type"] == 1),
        ];
        self.open_dialog(Dialog::new(tr("Question"), tr("Done"), fields, move |s, v, _| {
            let title = v.text("title");
            if title.is_empty() || title.chars().count() > 100 {
                return s.dialog_error(tr("A question has 1 to 100 characters."));
            }
            let mut new = old.clone();
            new["title"] = title.into();
            new["single_select"] = (!v.on("many")).into();
            new["required"] = v.on("required").into();
            new["in_onboarding"] = v.on("join").into();
            new["type"] = u8::from(v.on("list")).into();
            s.put_prompts(|list| match list.get_mut(at) {
                Some(p) => *p = new,
                None => list.push(new),
            });
            s.close_dialog();
        }), tx);
    }

    fn ask_answer(&mut self, guild: &str, question: usize, at: usize, tx: &mut Tx) {
        let old = prompts(self).get(question).and_then(|p| p["options"].get(at).cloned()).unwrap_or_else(|| json!({"id": new_id(), "title": "", "description": null, "emoji": null, "role_ids": [], "channel_ids": []}));
        let on = ids(&old["role_ids"]);
        let info = self.guilds.info(guild);
        // Roles of apps and @everyone can't be given.
        let roles = info.into_iter().flat_map(|i| &i.roles).filter(|r| r.id != guild && !r.managed).map(|r| (r.id.clone(), r.name.clone(), on.contains(&r.id.as_str()))).collect();
        let emoji = match (old["emoji"]["id"].as_str(), old["emoji"]["name"].as_str()) {
            (Some(_), Some(name)) => format!(":{name}:"),
            (_, name) => name.unwrap_or_default().to_owned(),
        };
        let fields = vec![
            Field::text("title", tr("Answer"), str_of(&old, "title")),
            Field::text("about", tr("Description (optional)"), str_of(&old, "description")),
            Field::text("emoji", tr("Emoji (or :name: of a server emoji)"), &emoji),
            Field::checks("channels", tr("Opens these channels"), channels(self, guild, &old["channel_ids"])),
            Field::checks("roles", tr("Gives these roles"), roles),
        ];
        let guild = guild.to_owned();
        self.open_dialog(Dialog::new(tr("Answer"), tr("Done"), fields, move |s, v, _| {
            let (title, about, typed) = (v.text("title"), v.text("about"), v.text("emoji"));
            if title.is_empty() || title.chars().count() > 50 || about.chars().count() > 100 {
                return s.dialog_error(tr("An answer has 1 to 50 characters, and its description up to 100."));
            }
            if v.many("channels").is_empty() && v.many("roles").is_empty() {
                return s.dialog_error(tr("Choose a channel or a role this answer gives."));
            }
            let emoji = if typed.is_empty() {
                Value::Null
            } else if typed == emoji {
                old["emoji"].clone()
            } else if let Some(name) = typed.strip_prefix(':').map(|t| t.trim_end_matches(':')) {
                let own = s.guilds.emojis(&guild).into_iter().flatten().find(|e| e.name.as_deref() == Some(name));
                match (own, crate::emoji::by_name(name)) {
                    (Some(e), _) => json!({"id": e.id, "name": e.name, "animated": e.animated}),
                    (None, Some(e)) => json!({"id": null, "name": e.glyph, "animated": false}),
                    (None, None) => return s.dialog_error(tf!("There's no emoji called {typed}.", typed = typed)),
                }
            } else {
                json!({"id": null, "name": typed, "animated": false})
            };
            let new = json!({"id": old["id"], "title": title, "description": Some(about).filter(|a| !a.is_empty()), "emoji": emoji, "channel_ids": v.many("channels"), "role_ids": v.many("roles")});
            s.put_prompts(|list| {
                let Some(options) = list.get_mut(question).and_then(|p| p["options"].as_array_mut()) else { return };
                match options.get_mut(at) {
                    Some(o) => *o = new,
                    None => options.push(new),
                }
            });
            s.close_dialog();
        }), tx);
    }
}

pub(super) fn view(s: &State, guild: &str, p: &Pal) -> El {
    let out = sheet().child(title(tr("Onboarding"), p)).child(para(tr("New members answer questions, and get the channels and roles that fit."), p));
    if let Some(note) = waiting(s, &format!("/guilds/{guild}/onboarding"), p) {
        return out.child(note);
    }
    let on = s.admin.draft.on("enabled");
    let defaults = ids(s.admin.draft.value("default_channel_ids"));
    let names: Vec<String> = defaults.iter().filter_map(|id| s.channel(id)).map(|c| format!("#{}", c.title())).collect();
    let names = if names.is_empty() { tr("None").to_owned() } else { names.join(", ") };
    let g = guild.to_owned();
    let list = prompts(s);
    let last = list.len();
    let cards = list.iter().enumerate().map(|(i, q)| {
        let options = q["options"].as_array().map_or(&[][..], Vec::as_slice);
        let count = options.len();
        let mut kind = vec![if q["single_select"] == true { tr("One answer") } else { tr("Several answers") }];
        kind.extend((q["required"] == true).then(|| tr("Required")));
        kind.extend((q["in_onboarding"] != true).then(|| tr("Only in Channels & Roles")));
        let answers = options.iter().enumerate().map(|(n, o)| {
            let given = tf!("Channels: {channels} · Roles: {roles}", channels = ids(&o["channel_ids"]).len(), roles = ids(&o["role_ids"]).len());
            let mark = if o["emoji"]["id"].is_string() { "•" } else { o["emoji"]["name"].as_str().unwrap_or("•") };
            let g = guild.to_owned();
            let name = str_of(o, "title");
            table_row(format!("answer-{i}-{n}"), p)
                .child(cell(24.0, text(mark.to_owned()).font(style(18.0, 400.0)).color(p.text)))
                .child(cell(0.0, col().w_full().gap(sc(2.0)).child(strong(name, p).w_full().max_lines(1)).child(para(given, p))))
                .child(round(format!("answer-edit-{i}-{n}"), &tf!("Edit {name}", name = name), &icons::EDIT, p.muted, p, move |s, tx| s.ask_answer(&g, i, n, tx)))
                .child(round(format!("answer-remove-{i}-{n}"), &tf!("Remove {name}", name = name), &icons::DELETE, p.danger, p, move |s, _| {
                    s.put_prompts(|list| if let Some(o) = list.get_mut(i).and_then(|q| q["options"].as_array_mut()) && n < o.len() { o.remove(n); })
                }))
        });
        let g = guild.to_owned();
        let name = str_of(q, "title");
        card(p)
            .padding(sc(16.0))
            .gap(sc(8.0))
            .child(
                row()
                    .w_full()
                    .gap(sc(8.0))
                    .center_y()
                    .child(col().w(0.0).grow(1.0).min_w(0.0).gap(sc(2.0)).child(strong(name, p).w_full().wrap()).child(para(kind.join(" · "), p)))
                    .children((i > 0).then(|| link(format!("question-up-{i}"), tr("Move up"), p.muted, move |s, _| s.put_prompts(|list| list.swap(i, i - 1)))))
                    .child(round(format!("question-edit-{i}"), &tf!("Edit {name}", name = name), &icons::EDIT, p.muted, p, move |s, tx| s.ask_question(i, tx)))
                    .child(round(format!("question-remove-{i}"), &tf!("Remove {name}", name = name), &icons::DELETE, p.danger, p, move |s, _| {
                        s.put_prompts(|list| if i < list.len() { list.remove(i); })
                    })),
            )
            .children(answers)
            .children((count < MOST_ANSWERS).then(|| row().child(link(format!("answer-add-{i}"), tr("Add an answer"), p.link, move |s, tx| s.ask_answer(&g, i, count, tx)))))
    });
    out.child(switch_row("onboarding-on", tr("Enable Onboarding"), tr("Discord needs at least 7 default channels, 5 of them open to talk in, unless questions count too."), on, p, move |s, _| s.admin.draft.put("enabled", (!on).into())))
        .child(switch_row("onboarding-mode", tr("Count the channels questions give"), "", *s.admin.draft.value("mode") == 1, p, |s, _| {
            let now = *s.admin.draft.value("mode") == 1;
            s.admin.draft.put("mode", u8::from(!now).into())
        }))
        .child(rule(p))
        .child(part(tr("Default channels"), &names, p, row().child(primary("onboarding-channels", tr("Choose channels"), p, move |s, tx| s.ask_default_channels(&g, tx)))))
        .child(rule(p))
        .child(part(tr("Questions"), "", p, col().w_full().gap(sc(12.0)).children(cards).child(row().child(primary("question-add", tr("Add a question"), p, move |s, tx| s.ask_question(last, tx))))))
}

pub(super) fn sample() -> Value {
    json!({"guild_id": "100", "enabled": false, "mode": 0, "default_channel_ids": ["20"], "prompts": [
        {"id": "500", "type": 0, "title": "What brings you here?", "single_select": false, "required": true, "in_onboarding": true, "options": [
            {"id": "501", "title": "Shaders", "description": "Light and colour", "emoji": {"id": null, "name": "🎨", "animated": false}, "role_ids": ["200"], "channel_ids": ["20"]},
            {"id": "502", "title": "Just looking", "description": null, "emoji": {"id": null, "name": null, "animated": false}, "role_ids": [], "channel_ids": ["20"]}]}]})
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::super::settings::Tab;
    use super::*;

    #[test]
    fn a_new_question_is_saved_with_the_old_ones_and_emoji_as_fields() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.admin.guild = "100".into();
        s.admin.lists.insert("/guilds/100/onboarding".into(), Ok(sample()));
        s.admin.tab = Tab::Onboarding;
        s.settle_draft();
        assert!(!s.admin.draft.dirty());
        s.ask_question(1, &mut tx);
        s.submit_dialog(&mut tx);
        assert!(s.overlays.dialog.is_some(), "a question needs words");
        s.close_dialog();
        s.put_prompts(|list| list.push(json!({"id": new_id(), "title": "New", "options": []})));
        s.save_draft();
        let (_, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str()), ("PUT", "/guilds/100/onboarding"));
        let body = r.body.unwrap();
        assert_eq!((&body["prompts"][1]["title"], &body["default_channel_ids"], &body["enabled"]), (&json!("New"), &json!(["20"]), &json!(false)));
        assert_eq!(body["prompts"][0]["options"][0]["emoji_name"], "🎨");
        assert!(new_id() != new_id());
    }
}
