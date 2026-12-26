//! The server's members, searched and sorted by Discord.

use super::settings::*;
use super::*;

const PER_PAGE: usize = 25;
/// Seconds the search box rests before its text is searched for.
const TYPING: f64 = 0.3;

const SORTS: [(u64, &str); 4] =
    [(1, "Member Since (Newest First)"), (2, "Member Since (Oldest First)"), (3, "Joined Discord (Newest First)"), (4, "Joined Discord (Oldest First)")];

pub(super) fn list_key(guild: &str) -> String {
    format!("members of {guild}")
}

/// What Discord answers with while it builds the index it searches.
pub(super) const INDEXING: u64 = 110_000;

pub(super) fn is_id(word: &str) -> bool {
    (17..=19).contains(&word.len()) && word.bytes().all(|b| b.is_ascii_digit())
}

/// What was typed as a query: ids and names, split at commas.
fn query(typed: &str) -> Value {
    let words = || typed.split(',').map(str::trim).filter(|w| w.chars().count() > 1);
    let ids: Vec<&str> = words().filter(|w| is_id(w)).take(10).collect();
    let names: Vec<&str> = words().filter(|w| !is_id(w)).take(10).collect();
    let mut q = json!({});
    if !ids.is_empty() {
        q["user_id"] = json!({"or_query": ids});
    }
    if !names.is_empty() {
        q["usernames"] = json!({"or_query": names});
    }
    q
}

impl State {
    pub(super) fn search_members(&mut self) {
        let guild = self.admin.guild.clone();
        let typed = self.admin.find.text.clone();
        self.admin.searched = (typed.clone(), self.now);
        self.admin.page = 0;
        let body = json!({"or_query": {}, "and_query": query(&typed), "limit": 250, "sort": self.admin.sort.max(1)});
        self.call(Request::post(format!("/guilds/{guild}/members-search"), body), move |s, result, _| {
            // A slower answer to an earlier search.
            if s.admin.searched.0 == typed {
                let wait = result.as_ref().ok().filter(|v| v["code"] == INDEXING).map(|v| v["retry_after"].as_f64().unwrap_or(5.0).clamp(2.0, 60.0));
                s.admin.again_at = wait.map(|w| s.now + w);
                s.admin.lists.insert(list_key(&guild), result);
            }
        });
    }

    /// Searches once typing in the box stops.
    pub(super) fn members_tick(&mut self, tx: &mut Tx) {
        if let Some(at) = self.admin.again_at {
            if self.now >= at {
                self.admin.again_at = None;
                return self.search_members();
            }
            tx.wake_after(std::time::Duration::from_secs_f64(at - self.now));
        }
        let a = &mut self.admin;
        if a.find.text == a.searched.0 {
            a.typed_at = None;
            return;
        }
        let at = *a.typed_at.get_or_insert(self.now);
        if a.seen != a.find.text {
            a.seen.clone_from(&a.find.text);
            a.typed_at = Some(self.now);
        } else if self.now - at >= TYPING {
            a.typed_at = None;
            return self.search_members();
        }
        tx.wake_after(std::time::Duration::from_secs_f64(TYPING));
    }

    fn ask_prune(&mut self, tx: &mut Tx) {
        let guild = self.admin.guild.clone();
        let fields = vec![
            Field::note(tr("Kicks members without a role who haven't been seen for a while. They can come back with a new invite.")),
            Field::choice("days", tr("Last seen"), [("7", tr("7+ days ago")), ("30", tr("30+ days ago"))], "30"),
        ];
        self.open_dialog(Dialog::new(tr("Prune Members"), tr("Next"), fields, move |s, v, _| {
            let (g, days) = (guild.clone(), v.text("days").parse::<u64>().unwrap_or(30));
            s.submit_call(Request::get(format!("/guilds/{g}/prune?days={days}")), move |s, v, tx| {
                let count = v["pruned"].as_u64().unwrap_or(0);
                if count == 0 {
                    return s.toast(tr("Nobody would be pruned"));
                }
                let ask = tf!("Kick {count} members who haven't been seen in {days} days?", count = count, days = days);
                s.open_dialog(Dialog::confirm(tr("Prune Members"), ask, tr("Prune"), move |s, _, _| {
                    let body = json!({"days": days, "compute_prune_count": false});
                    s.submit_call(Request::post(format!("/guilds/{g}/prune"), body), |s, _, _| {
                        s.toast(tr("Members are being pruned"));
                        s.search_members();
                    });
                }), tx);
            });
        }), tx);
    }

    fn member_menu(&self, guild: &str, user: &User) -> Vec<MenuItem> {
        let mut items = self.user_menu(user);
        let owner = self.guild_info.get(guild).and_then(|i| i.owner_id.as_deref()).is_some_and(|o| self.is_me(o));
        if owner && !self.is_me(&user.id) && !user.bot {
            let (g, u) = (guild.to_owned(), user.clone());
            items.push(MenuItem::Separator);
            items.push(MenuItem::danger(tr("Transfer Ownership"), move |s, tx| s.ask_transfer(&g, &u, tx)));
        }
        items
    }
}

fn since(at: i64) -> String {
    let days = (chrono::Utc::now().timestamp() - at) / 86400;
    match days {
        ..=0 => tr("Today").into(),
        1 => tr("1 day ago").into(),
        2..=29 => tf!("{days} days ago", days = days),
        30..=59 => tr("1 month ago").into(),
        60..=359 => tf!("{months} months ago", months = days / 30),
        360..=719 => tr("1 year ago").into(),
        _ => tf!("{years} years ago", years = days / 360),
    }
}

fn how(v: &Value) -> String {
    let code = v["source_invite_code"].as_str();
    match v["join_source_type"].as_u64().unwrap_or(0) {
        1 => tr("Bot Invite").into(),
        2 => tr("Integration").into(),
        3 => tr("Server Discovery").into(),
        4 => tr("Student Hub").into(),
        7 => tr("Manual Verification").into(),
        _ => code.map_or(tr("Unknown").into(), str::to_owned),
    }
}

pub(super) fn members_view(s: &State, guild: &str, p: &Pal) -> El {
    let sort = s.admin.sort.max(1);
    let found = !s.admin.searched.0.trim().is_empty() || sort != 1;
    let named = SORTS.iter().map(|o| (o.0.to_string(), tr(o.1).to_owned())).collect();
    let shown = SORTS.iter().find(|o| o.0 == sort).map_or("", |o| tr(o.1));
    let head = row()
        .w_full()
        .flex_wrap()
        .gap(sc(8.0))
        .center_y()
        .child(strong(if found { tr("Search Results") } else { tr("Recent Members") }, p).grow(1.0))
        .child(el().w(sc(250.0)).child(find_box(s, tr("Search by username or id"), p)))
        .children((s.powers(guild) & perm::KICK_MEMBERS != 0).then(|| link("members-prune", tr("Prune"), p.danger, |s, tx| s.ask_prune(tx)).radius(sc(4.0)).border(1.0, p.danger)));
    let out = sheet()
        .child(title(tr("Server Members"), p))
        .child(head)
        .child(select("members-sort", tr("Sort"), shown, named, p, |s, v| {
            s.admin.sort = v.parse().unwrap_or(1);
            s.search_members();
        }));
    // Names need the room more than how somebody joined.
    let (joined_too, made_too, how_too) = (room(s) >= 440.0, room(s) >= 560.0, room(s) >= 640.0);
    let key = list_key(guild);
    if let Some(note) = waiting(s, &key, p) {
        return out.child(note);
    }
    let v = s.admin.lists[&key].as_ref().unwrap_or(&Value::Null);
    let Some(list) = v["members"].as_array() else {
        // Discord answers this way while it indexes the server.
        return out.child(para(tr("Before searching, we need to index this server. Give us a bit."), p));
    };
    if list.is_empty() {
        return out.child(para(tr("No members match these search results."), p));
    }
    let pages = list.len().div_ceil(PER_PAGE);
    let at = s.admin.page.min(pages - 1);
    let word = |t: String, color: Color| text(t).font(style(13.0, 500.0)).color(color).w_full().wrap();
    let rows = list.iter().skip(at * PER_PAGE).take(PER_PAGE).map(|m| {
        let member = &m["member"];
        let user: User = serde_json::from_value(member["user"].clone()).unwrap_or_default();
        let ids: Vec<&str> = member["roles"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let mut roles: Vec<_> = s.guild_info.get(guild).into_iter().flat_map(|i| &i.roles).filter(|r| ids.contains(&r.id.as_str())).collect();
        roles.sort_by_key(|r| -r.position);
        let color = roles.iter().find(|r| r.color != 0).map_or(p.text, |r| rgb(r.color));
        let joined = member["joined_at"].as_str().and_then(crate::model::epoch_seconds).map_or(String::new(), since);
        let made = user.id.parse::<u64>().map_or(String::new(), |id| since(((id >> 22) / 1000 + 1_420_070_400) as i64));
        let quiet = member["communication_disabled_until"].as_str().and_then(crate::model::epoch_seconds).is_some_and(|t| t > chrono::Utc::now().timestamp());
        let name = member["nick"].as_str().unwrap_or(user.display()).to_owned();
        let role = roles.first().map(|r| {
            row()
                .gap(sc(4.0))
                .px(sc(6.0))
                .py(sc(3.0))
                .center_y()
                .radius(sc(4.0))
                .fill(p.panel)
                .child(el().size(sc(8.0), sc(8.0)).radius(sc(4.0)).fill(if r.color == 0 { p.muted } else { rgb(r.color) }))
                .child(text(r.name.clone()).font(style(12.0, 500.0)).color(p.text))
        });
        let more = (roles.len() > 1).then(|| text(format!("+{}", roles.len() - 1)).font(style(12.0, 600.0)).color(p.muted));
        let (a, b, g) = (user.clone(), user.clone(), guild.to_owned());
        let g2 = g.clone();
        table_row(format!("member-row-{}", user.id), p)
            .child(cell(0.0, row()
                .w_full()
                .gap(sc(8.0))
                .center_y()
                .child(avatar(s, user.display(), &user.id, 32.0, user.avatar_url(), p))
                .child(
                    col()
                        .w(0.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .child(text(name).font(style(14.0, 600.0)).color(color).w_full().max_lines(1))
                        .child(text(if quiet { tr("Timed out").to_owned() } else { user.username.clone() }).font(style(12.0, 400.0)).color(if quiet { p.danger } else { p.muted }).w_full().max_lines(1)),
                )))
            .children(joined_too.then(|| cell(104.0, word(joined, p.body))))
            .children(made_too.then(|| cell(104.0, word(made, p.body))))
            .children(how_too.then(|| cell(104.0, word(how(m), p.muted))))
            .child(cell(130.0, row().gap(sc(4.0)).center_y().children(role).children(more)))
            .child(round(format!("member-more-{}", user.id), tr("More Options"), &icons::MORE, p.muted, p, move |s, tx| {
                let at = tx.press_point().map_or(rune::PointerPress { x: 600.0, y: 300.0 }, |p| p.window());
                s.open_menu(at, s.member_menu(&g, &a))
            }))
            .on_secondary_press(move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.member_menu(&g2, &b)))
    });
    let total = v["total_result_count"].as_u64().unwrap_or(list.len() as u64);
    let step = |key: &str, name: &str, to: usize, ok: bool| link(key, name, if ok { p.text } else { p.muted }, move |s, _| s.admin.page = to).disabled(!ok);
    let mut names = vec![(tr("Name"), 0.0)];
    names.extend(joined_too.then(|| (tr("Member Since"), 104.0)));
    names.extend(made_too.then(|| (tr("Joined Discord"), 104.0)));
    names.extend(how_too.then(|| (tr("Join Method"), 104.0)));
    names.push((tr("Roles"), 174.0));
    out.child(heads(&names, p))
        .child(divider(p.selected))
        .children(rows)
        .child(
            row()
                .w_full()
                .center_y()
                .child(para(tf!("Showing {shown} members of {total}", shown = list.len().min((at + 1) * PER_PAGE), total = total), p).grow(1.0).shrink())
                .children((pages > 1).then(|| step("members-back", tr("Previous"), at.saturating_sub(1), at > 0)))
                .children((pages > 1).then(|| step("members-next", tr("Next"), at + 1, at + 1 < pages))),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn members_are_asked_for_again_when_the_index_is_ready() {
        use super::super::super::rest::testing as calls;
        let (mut s, mut rx) = calls::state();
        let mut tx = Tx::default();
        s.admin.guild = "100".into();
        s.search_members();
        let (id, _) = calls::next_call(&mut rx).unwrap();
        s.answer_call(id, Ok(json!({"code": INDEXING, "retry_after": 15})), &mut tx);
        s.now += 14.0;
        s.members_tick(&mut tx);
        assert!(calls::next_call(&mut rx).is_none(), "not before Discord said");
        s.now += 1.0;
        s.members_tick(&mut tx);
        let (id, r) = calls::next_call(&mut rx).unwrap();
        assert_eq!(r.path, "/guilds/100/members-search");
        s.answer_call(id, Ok(json!({"members": []})), &mut tx);
        s.now += 60.0;
        s.members_tick(&mut tx);
        assert!(calls::next_call(&mut rx).is_none());
    }

    #[test]
    fn a_search_tells_ids_from_names() {
        assert_eq!(query(""), json!({}));
        assert_eq!(query("a"), json!({}), "one character finds too much");
        assert_eq!(query("bob, 175928847299117063"), json!({"user_id": {"or_query": ["175928847299117063"]}, "usernames": {"or_query": ["bob"]}}));
    }
}
