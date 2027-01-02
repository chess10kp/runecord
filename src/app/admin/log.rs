//! The audit log and the ban list.

use super::settings::*;
use super::*;

/// What each action did, as "who … target".
fn action_words(kind: u64) -> &'static str {
    match kind {
        1 => tr("changed the server"),
        10 => tr("created the channel"),
        11 => tr("changed the channel"),
        12 => tr("deleted the channel"),
        13 => tr("added permissions to"),
        14 => tr("changed permissions of"),
        15 => tr("removed permissions from"),
        20 => tr("kicked"),
        21 => tr("pruned members"),
        22 => tr("banned"),
        23 => tr("unbanned"),
        24 => tr("changed the member"),
        25 => tr("changed roles of"),
        26 => tr("moved members to another voice channel"),
        27 => tr("disconnected members from voice"),
        28 => tr("added the bot"),
        30 => tr("created the role"),
        31 => tr("changed the role"),
        32 => tr("deleted the role"),
        40 => tr("created the invite"),
        41 => tr("changed the invite"),
        42 => tr("deleted the invite"),
        50 => tr("created the webhook"),
        51 => tr("changed the webhook"),
        52 => tr("deleted the webhook"),
        60 => tr("added the emoji"),
        61 => tr("changed the emoji"),
        62 => tr("deleted the emoji"),
        72 => tr("deleted messages of"),
        73 => tr("deleted many messages in"),
        74 => tr("pinned a message of"),
        75 => tr("unpinned a message of"),
        80..=82 => tr("changed the integration"),
        90 => tr("added the sticker"),
        91 => tr("changed the sticker"),
        92 => tr("deleted the sticker"),
        100 => tr("created the event"),
        101 => tr("changed the event"),
        102 => tr("deleted the event"),
        110 => tr("created the thread"),
        111 => tr("changed the thread"),
        112 => tr("deleted the thread"),
        140 => tr("added the AutoMod rule"),
        141 => tr("changed the AutoMod rule"),
        142 => tr("deleted the AutoMod rule"),
        143 => tr("AutoMod blocked a message of"),
        144 => tr("AutoMod flagged a message of"),
        145 => tr("AutoMod timed out"),
        83 => tr("started the stage"),
        84 => tr("changed the stage"),
        85 => tr("ended the stage"),
        130 => tr("added the sound"),
        131 => tr("changed the sound"),
        132 => tr("deleted the sound"),
        163..=167 => tr("changed the onboarding"),
        190 | 191 => tr("changed the welcome page"),
        192 | 193 => tr("changed the voice status of"),
        210 => tr("changed the server rules"),
        211 => tr("changed the server profile"),
        _ => tr("made a change"),
    }
}

/// The actions to filter by.
const ACTIONS: [(u64, &str); 34] = [
    (1, "Update Server"),
    (10, "Create Channel"),
    (11, "Update Channel"),
    (12, "Delete Channel"),
    (13, "Create Channel Permissions"),
    (14, "Update Channel Permissions"),
    (15, "Delete Channel Permissions"),
    (20, "Kick Member"),
    (21, "Prune Members"),
    (22, "Ban Member"),
    (23, "Unban Member"),
    (24, "Update Member"),
    (25, "Update Member Roles"),
    (26, "Move Member"),
    (27, "Disconnect Member"),
    (28, "Add Bot"),
    (110, "Create Thread"),
    (111, "Update Thread"),
    (112, "Delete Thread"),
    (30, "Create Role"),
    (31, "Update Role"),
    (32, "Delete Role"),
    (40, "Create Invite"),
    (42, "Delete Invite"),
    (50, "Create Webhook"),
    (51, "Update Webhook"),
    (52, "Delete Webhook"),
    (60, "Create Emoji"),
    (62, "Delete Emoji"),
    (72, "Delete Messages"),
    (74, "Pin Message"),
    (140, "Create AutoMod Rule"),
    (142, "Delete AutoMod Rule"),
    (143, "Block Message with AutoMod"),
];

const LOG_PAGE: usize = 50;

pub(super) fn log_path(guild: &str) -> String {
    format!("/guilds/{guild}/audit-logs")
}

impl State {
    /// Fetches the newest entries that fit the filters, or those before the last one shown.
    pub(super) fn load_log(&mut self, older: bool) {
        let key = log_path(&self.admin.guild);
        let mut path = format!("{key}?limit={LOG_PAGE}");
        if let Some(u) = &self.admin.log_user {
            path.push_str(&format!("&user_id={u}"));
        }
        if let Some(a) = self.admin.log_action {
            path.push_str(&format!("&action_type={a}"));
        }
        if older {
            let shown = self.admin.lists.get(&key).and_then(|r| r.as_ref().ok()).and_then(|v| v["audit_log_entries"].as_array());
            let Some(last) = shown.and_then(|l| l.last()) else { return };
            path.push_str(&format!("&before={}", str_of(last, "id")));
        }
        self.admin.log_more = false;
        let filters = (self.admin.log_user.clone(), self.admin.log_action);
        self.call(Request::get(path), move |s, result, _| {
            if (&s.admin.log_user, s.admin.log_action) != (&filters.0, filters.1) {
                return;
            }
            s.admin.log_more = result.as_ref().is_ok_and(|v| v["audit_log_entries"].as_array().is_some_and(|l| l.len() == LOG_PAGE));
            match (older.then(|| s.admin.lists.get_mut(&key)).flatten(), result) {
                (Some(Ok(shown)), Ok(mut more)) => {
                    for part in ["audit_log_entries", "users"] {
                        if let (Some(all), Some(new)) = (shown[part].as_array_mut(), more[part].as_array_mut()) {
                            all.append(new);
                        }
                    }
                }
                (Some(_), Err(e)) => s.overlays.notice = Some(e),
                (_, result) => _ = s.admin.lists.insert(key, result),
            }
        });
    }
}

/// A changed value in a few words.
fn worth(v: &Value) -> String {
    match v {
        Value::Null => tr("nothing").into(),
        Value::Bool(b) => if *b { tr("On") } else { tr("Off") }.into(),
        Value::String(s) => s.chars().take(120).collect(),
        Value::Number(n) => n.to_string(),
        Value::Array(list) => list.iter().map(|v| v["name"].as_str().map_or_else(|| worth(v), str::to_owned)).collect::<Vec<_>>().join(", "),
        Value::Object(_) => "…".into(),
    }
}

pub(super) fn log_view(s: &State, guild: &str, p: &Pal) -> El {
    let key = log_path(guild);
    let got = s.admin.lists.get(&key).and_then(|r| r.as_ref().ok());
    let users = || got.and_then(|v| v["users"].as_array()).into_iter().flatten();
    let person = |id: &str| users().find(|u| u["id"] == id).and_then(|u| u["username"].as_str()).map(str::to_owned);
    let entries: Vec<&Value> = got.and_then(|v| v["audit_log_entries"].as_array()).into_iter().flatten().collect();
    let mut people = vec![(String::new(), tr("All Users").to_owned())];
    for e in &entries {
        let id = str_of(e, "user_id");
        if !people.iter().any(|p| p.0 == id)
            && let Some(name) = person(id)
        {
            people.push((id.to_owned(), name));
        }
    }
    let who = s.admin.log_user.as_deref().map_or(tr("All Users").to_owned(), |id| person(id).unwrap_or_else(|| id.to_owned()));
    let actions = std::iter::once((String::new(), tr("All Actions").to_owned())).chain(ACTIONS.iter().map(|a| (a.0.to_string(), tr(a.1).to_owned())));
    let what = ACTIONS.iter().find(|a| Some(a.0) == s.admin.log_action).map_or(tr("All Actions"), |a| tr(a.1));
    let out = sheet().child(title(tr("Audit Log"), p)).child(halves(
        s,
        part(tr("Filter by User"), "", p, select("log-user", tr("Filter by User"), &who, people, p, |s, v| {
            s.admin.log_user = Some(v.to_owned()).filter(|v| !v.is_empty());
            s.load_log(false);
        })),
        part(tr("Filter by Action"), "", p, select("log-action", tr("Filter by Action"), what, actions.collect(), p, |s, v| {
            s.admin.log_action = v.parse().ok();
            s.load_log(false);
        })),
    ));
    if let Some(note) = waiting(s, &key, p) {
        return out.child(note);
    }
    if entries.is_empty() {
        return out.child(strong(tr("No Logs Yet"), p)).child(para(tr("Once moderators begin moderating, you can moderate the moderation here."), p));
    }
    let rows = entries.into_iter().map(|e| {
        let id = str_of(e, "id").to_owned();
        let kind = e["action_type"].as_u64().unwrap_or(0);
        let name = e["user_id"].as_str().and_then(person).unwrap_or_else(|| tr("Someone").into());
        let target = str_of(e, "target_id");
        let changes = || e["changes"].as_array().into_iter().flatten();
        // Things that are gone are named by what changed.
        let naming = if (40..=42).contains(&kind) { "code" } else { "name" };
        let named = changes().filter(|c| c["key"] == naming).find_map(|c| c["new_value"].as_str().or_else(|| c["old_value"].as_str()));
        let place = |id: &str| s.channel(id).map(|c| format!("#{}", c.title()));
        // The server itself needs no name, and its id is also the id of @everyone.
        let what = (target == guild && !(30..=32).contains(&kind)).then(String::new)
            .or_else(|| person(target))
            .or_else(|| place(target))
            .or_else(|| s.role(target).map(|r| r.name.clone()))
            .or_else(|| named.map(str::to_owned))
            .or_else(|| e["options"]["channel_id"].as_str().and_then(place))
            .unwrap_or_default();
        let times = e["options"]["count"].as_str().filter(|c| *c != "1").map_or(String::new(), |c| format!(" ({})", tf!("{c} times", c = c)));
        let tint = match kind {
            10 | 13 | 23 | 28 | 30 | 40 | 50 | 60 | 80 | 90 | 100 | 110 | 140 => c("#23a55a"),
            12 | 15 | 20..=22 | 27 | 32 | 42 | 52 | 62 | 72 | 73 | 75 | 82 | 92 | 102 | 112 | 142 | 143 => c("#f23f43"),
            _ => c("#f0b232"),
        };
        let mut lines: Vec<String> = e["reason"].as_str().map(|r| tf!("With reason {r}", r = r)).into_iter().collect();
        lines.extend(changes().filter_map(|c| {
            let key = c["key"].as_str()?;
            let what = key.trim_start_matches('$').replace('_', " ");
            Some(match key {
                "$add" => tf!("Added {what}", what = worth(&c["new_value"])),
                "$remove" => tf!("Removed {what}", what = worth(&c["new_value"])),
                _ => tf!("Changed {what} from {old} to {new}", what = what, old = worth(&c["old_value"]), new = worth(&c["new_value"])),
            })
        }));
        let open = s.admin.open_row.as_deref() == Some(&id);
        let more = !lines.is_empty();
        let user = users().find(|u| u["id"] == e["user_id"]).cloned().unwrap_or(Value::Null);
        let u: User = serde_json::from_value(user).unwrap_or_default();
        let head = row()
            .key(format!("audit-{id}"))
            .role("button")
            .label(format!("{name} {} {what}", action_words(kind)))
            .focusable(true)
            .w_full()
            .padding(sc(12.0))
            .gap(sc(12.0))
            .center_y()
            .radius(sc(8.0))
            .reacts(p.hover)
            .child(el().w(sc(4.0)).h(sc(28.0)).radius(sc(2.0)).fill(tint))
            .child(avatar(s, &name, &u.id, 32.0, u.avatar_url(), p))
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .gap(sc(2.0))
                    .child(
                        row()
                            .w_full()
                            .flex_wrap()
                            .gap(sc(4.0))
                            .child(text(name.clone()).font(style(16.0, 600.0)).color(p.text))
                            .child(text(action_words(kind)).font(style(16.0, 400.0)).color(p.muted))
                            .child(text(format!("{what}{times}")).font(style(16.0, 600.0)).color(p.text)),
                    )
                    .children(people::profile::created_at(&id).map(|t| text(t).font(style(12.0, 400.0)).color(p.muted))),
            )
            .children(more.then(|| text(if open { "⌄" } else { "›" }).font(style(20.0, 600.0)).color(p.muted)))
            .on_press(move |s: &mut State| s.admin.open_row = (s.admin.open_row.as_deref() != Some(&id)).then(|| id.clone()));
        let details = (open && more).then(|| {
            col().w_full().px(sc(20.0)).pb(sc(12.0)).gap(sc(4.0)).child(divider(p.selected)).children(lines.into_iter().enumerate().map(|(i, l)| {
                row()
                    .w_full()
                    .gap(sc(6.0))
                    .child(text(format!("{:02}—", i + 1)).font(style(14.0, 600.0)).color(tint))
                    .child(text(l).font(style(14.0, 400.0)).color(p.body).grow(1.0).shrink().wrap())
            }))
        });
        card(p).child(head).children(details)
    });
    out.child(col().w_full().gap(sc(8.0)).children(rows))
        .children(s.admin.log_more.then(|| row().w_full().justify_center().child(primary("log-more", tr("Load More"), p, |s, _| s.load_log(true)))))
}

pub(super) fn bans_path(guild: &str) -> String {
    format!("/guilds/{guild}/bans?limit=1000")
}

pub(super) fn bans_view(s: &State, guild: &str, p: &Pal) -> El {
    let path = bans_path(guild);
    let out = sheet()
        .child(title(tr("Server Ban List"), p))
        .child(para(tr("Bans by default are by account and IP. A user can circumvent an IP ban by using a proxy. Ban circumvention can be made very hard by enabling phone verification in Moderation."), p))
        .child(find_box(s, tr("Search bans by User ID or username"), p));
    let list = match rows(s, &path, tr("No Bans"), p) {
        Ok(l) => l,
        Err(note) => return out.child(note),
    };
    let typed = s.admin.find.text.to_lowercase();
    let found = list.into_iter().filter(|b| {
        let u = &b["user"];
        str_of(u, "id") == typed || str_of(u, "username").contains(&typed) || str_of(u, "global_name").to_lowercase().contains(&typed)
    });
    out.child(divider(p.selected)).children(found.map(|b| {
        let (id, name) = (str_of(&b["user"], "id").to_owned(), str_of(&b["user"], "username").to_owned());
        let reason = b["reason"].as_str().filter(|r| !r.is_empty()).unwrap_or(tr("No reason provided")).to_owned();
        let (g, path) = (guild.to_owned(), path.clone());
        table_row(format!("ban-{id}"), p)
            .role("button")
            .label(name.clone())
            .focusable(true)
            .child(person(s, &b["user"], 32.0, p).grow(1.0))
            .child(text(name.clone()).font(style(14.0, 400.0)).color(p.muted))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let (request, path) = (Request::delete(format!("/guilds/{g}/bans/{id}")), path.clone());
                let fields = vec![Field::note(tf!("Ban reason: {reason}", reason = reason))];
                s.open_dialog(Dialog::new(name.clone(), tr("Revoke Ban"), fields, move |s, _, _| s.submit_to_list(request.clone(), &path)).danger(), tx);
            })
    }))
}

pub(in crate::app) fn scene_audit(s: &mut State) {
    settings::scene_automod(s);
    let id = |n: u64| (1_300_000_000_000_000_000 + (n << 32)).to_string();
    let log = json!({"users": [{"id": "1", "username": "ann"}, {"id": "2", "username": "spammer"}], "audit_log_entries": [
        {"id": id(9), "user_id": "1", "target_id": "2", "action_type": 22, "reason": "Spam"},
        {"id": id(7), "user_id": "1", "target_id": "20", "action_type": 11, "changes": [{"key": "topic"}, {"key": "rate_limit_per_user"}]},
        {"id": id(5), "user_id": "1", "target_id": "2", "action_type": 72, "options": {"count": "4", "channel_id": "20"}}]});
    s.admin.lists.insert(log_path("100"), Ok(log));
    s.admin.tab = settings::Tab::Log;
}
