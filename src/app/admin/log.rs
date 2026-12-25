//! The audit log and the ban list.

use super::*;

/// What each action did, as "who … target".
fn action_words(kind: u64) -> &'static str {
    match kind {
        1 => "changed the server",
        10 => "created the channel",
        11 => "changed the channel",
        12 => "deleted the channel",
        13 => "added permissions to",
        14 => "changed permissions of",
        15 => "removed permissions from",
        20 => "kicked",
        21 => "pruned members",
        22 => "banned",
        23 => "unbanned",
        24 => "changed the member",
        25 => "changed roles of",
        26 => "moved members to another voice channel",
        27 => "disconnected members from voice",
        28 => "added the bot",
        30 => "created the role",
        31 => "changed the role",
        32 => "deleted the role",
        40 => "created the invite",
        41 => "changed the invite",
        42 => "deleted the invite",
        50 => "created the webhook",
        51 => "changed the webhook",
        52 => "deleted the webhook",
        60 => "added the emoji",
        61 => "changed the emoji",
        62 => "deleted the emoji",
        72 => "deleted messages of",
        73 => "deleted many messages in",
        74 => "pinned a message of",
        75 => "unpinned a message of",
        80..=82 => "changed the integration",
        90 => "added the sticker",
        91 => "changed the sticker",
        92 => "deleted the sticker",
        100 => "created the event",
        101 => "changed the event",
        102 => "deleted the event",
        110 => "created the thread",
        111 => "changed the thread",
        112 => "deleted the thread",
        140 => "added the AutoMod rule",
        141 => "changed the AutoMod rule",
        142 => "deleted the AutoMod rule",
        143 => "AutoMod blocked a message of",
        144 => "AutoMod flagged a message of",
        145 => "AutoMod timed out",
        _ => "made a change to",
    }
}

pub(super) fn log_path(guild: &str) -> String {
    format!("/guilds/{guild}/audit-logs?limit=100")
}

pub(super) fn log_view(s: &State, guild: &str, p: &Pal) -> El {
    let note = |t: String| text(t).font(style(14.0, 400.0)).color(p.muted).w_full().wrap();
    let v = match s.admin.lists.get(&log_path(guild)) {
        None => return note("Loading…".into()),
        Some(Err(e)) => return note(format!("Could not load the audit log: {e}")),
        Some(Ok(v)) => v,
    };
    let entries: Vec<&Value> = v["audit_log_entries"].as_array().into_iter().flatten().collect();
    if entries.is_empty() {
        return note("Nothing has happened yet.".into());
    }
    let person = |id: &str| {
        let users = v["users"].as_array().into_iter().flatten();
        users.filter(|u| u["id"] == id).find_map(|u| u["username"].as_str()).map(str::to_owned)
    };
    col().w_full().gap(sc(6.0)).children(entries.into_iter().map(|e| {
        let who = e["user_id"].as_str().and_then(person).unwrap_or_else(|| "Someone".into());
        let target = str_of(e, "target_id");
        let changes = || e["changes"].as_array().into_iter().flatten();
        // Things that are gone are named by what changed.
        let named = changes().filter(|c| c["key"] == "name").find_map(|c| c["new_value"].as_str().or_else(|| c["old_value"].as_str()));
        let place = |id: &str| s.channel(id).map(|c| format!("#{}", c.title()));
        let what = person(target)
            .or_else(|| place(target))
            .or_else(|| s.role(target).map(|r| r.name.clone()))
            .or_else(|| named.map(str::to_owned))
            .or_else(|| e["options"]["channel_id"].as_str().and_then(place))
            .unwrap_or_default();
        let title = format!("{who} {} {what}", action_words(e["action_type"].as_u64().unwrap_or(0)));
        let mut hint: Vec<String> = people::profile::created_at(str_of(e, "id")).into_iter().collect();
        let count = e["options"]["count"].as_str().filter(|c| *c != "1").map(|c| format!("{c} times"));
        hint.extend(count);
        let keys: Vec<&str> = changes().filter_map(|c| c["key"].as_str()).filter(|k| !k.starts_with('$')).collect();
        if !keys.is_empty() {
            hint.push(keys.join(", ").replace('_', " "));
        }
        hint.extend(e["reason"].as_str().map(|r| format!("Reason: {r}")));
        line(format!("audit-{}", str_of(e, "id")), title.trim(), &hint.join(" · "), p, Vec::new())
    }))
}

pub(super) fn bans_path(guild: &str) -> String {
    format!("/guilds/{guild}/bans?limit=1000")
}

pub(super) fn bans_view(s: &State, guild: &str, p: &Pal) -> El {
    let path = bans_path(guild);
    let list = match rows(s, &path, "Nobody is banned.", p) {
        Ok(l) => l,
        Err(note) => return note,
    };
    col().w_full().gap(sc(6.0)).children(list.into_iter().map(|b| {
        let id = str_of(&b["user"], "id").to_owned();
        let (g, path) = (guild.to_owned(), path.clone());
        let key = format!("ban-{id}");
        let unban = button(format!("unban-{id}"), "Unban", Tone::Plain, p, move |s, _| {
            s.change_list(Request::delete(format!("/guilds/{g}/bans/{id}")), &path)
        });
        line(key, str_of(&b["user"], "username"), str_of(b, "reason"), p, vec![unban])
    }))
}

pub(in crate::app) fn scene_audit(s: &mut State) {
    settings::scene_server_settings(s);
    let id = |n: u64| (1_300_000_000_000_000_000 + (n << 32)).to_string();
    let log = json!({"users": [{"id": "1", "username": "ann"}, {"id": "2", "username": "spammer"}], "audit_log_entries": [
        {"id": id(9), "user_id": "1", "target_id": "2", "action_type": 22, "reason": "Spam"},
        {"id": id(7), "user_id": "1", "target_id": "20", "action_type": 11, "changes": [{"key": "topic"}, {"key": "rate_limit_per_user"}]},
        {"id": id(5), "user_id": "1", "target_id": "2", "action_type": 72, "options": {"count": "4", "channel_id": "20"}}]});
    s.admin.lists.insert(log_path("100"), Ok(log));
    s.admin.tab = settings::Tab::Log;
}
