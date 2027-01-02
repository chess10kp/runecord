//! The Quests page.

use super::*;
use crate::app::dialog::{Tone, button};
use crate::app::servers::access::span;
use crate::app::settings::screen::{card, para, strong};

pub(super) fn view(s: &State, p: &Pal) -> El {
    let tab = |key: &str, label: &str, tab: Tab| segment(key, label, s.quests.tab == tab, p, move |s: &mut State| s.quests.tab = tab);
    let top = row()
        .w_full()
        .flex_wrap()
        .gap(sc(8.0))
        .center_y()
        .child(tab("quests-tab-now", tr("Quests"), Tab::Now))
        .child(tab("quests-tab-claimed", tr("Claimed rewards"), Tab::Claimed))
        .child(button("quests-web", tr("Open on Discord"), Tone::Plain, p, |s, tx| s.open_quest_web(None, tx)).radius(control_radius()))
        // For a look back before things were finished there.
        .child(button("quests-refresh", tr("Refresh"), Tone::Plain, p, |s, _| s.load_quests()).radius(control_radius()));
    let out = col().w_full().gap(sc(12.0)).child(top);
    let (slot, none) = match s.quests.tab {
        Tab::Now => (&s.quests.now, tr("Discord has no quests for your account right now.")),
        Tab::Claimed => (&s.quests.claimed, tr("You haven't claimed any rewards yet.")),
    };
    let quests = match slot {
        None => return out.child(para(tr("Loading…"), p)),
        Some(Err(e)) => {
            return out
                .child(text(tf!("Could not load this: {e}", e = e)).font(style(14.0, 400.0)).color(p.danger).w_full().wrap())
                .child(row().child(button("quests-retry", tr("Retry"), Tone::Plain, p, |s, _| s.load_quests())));
        }
        Some(Ok(quests)) => quests,
    };
    let at = now();
    let mut list: Vec<(Stage, &Quest)> = quests.iter().map(|q| (q.stage(at), q)).collect();
    if s.quests.tab == Tab::Now {
        // Claimed ones have a list of their own.
        list.retain(|(stage, _)| *stage != Stage::Claimed);
        list.sort_by_key(|(stage, q)| (*stage, q.ends));
    }
    let notes = (s.quests.tab == Tab::Now).then(|| {
        let blocked = s.quests.blocked(at).map(|t| {
            let words = tf!("Discord takes no new quests from you until {when}.", when = moment(t));
            text(words).font(style(14.0, 500.0)).color(p.danger).w_full().wrap()
        });
        let excluded = match s.quests.excluded {
            0 => None,
            1 => Some(tr("1 quest isn't offered to your account.").to_owned()),
            n => Some(tf!("{count} quests aren't offered to your account.", count = n)),
        };
        col()
            .w_full()
            .gap(sc(6.0))
            .child(para(tr("Accepting tells Discord that you take part. Progress is what Discord reports; runecord never sends any."), p))
            .children(blocked)
            .children(excluded.map(|t| para(t, p)))
    });
    let out = out.children(notes);
    if list.is_empty() {
        return out.child(para(none, p));
    }
    out.children(list.into_iter().map(|(stage, q)| quest(s, stage, q, p)))
}

fn moment(at: i64) -> String {
    let at = chrono::DateTime::from_timestamp(at, 0).unwrap_or_default().with_timezone(&chrono::Local);
    i18n::date(&at, "%B %-d, %Y %H:%M")
}

/// Where the quest is, and until when.
fn stage_words(stage: Stage, q: &Quest) -> Vec<String> {
    let left = |t: i64| markdown::relative(t - now());
    match stage {
        Stage::Upcoming => q.starts.map(|t| tf!("Starts {when}", when = left(t))).into_iter().collect(),
        Stage::Open => q.ends.map(|t| tf!("Ends {when}", when = left(t))).into_iter().collect(),
        Stage::Accepted => std::iter::once(tr("Accepted").to_owned()).chain(q.ends.map(|t| tf!("Ends {when}", when = left(t)))).collect(),
        Stage::Earned => {
            let by = q.claim_by.map(|t| tf!("Claim it by {when}", when = moment(t)));
            std::iter::once(tr("Completed").to_owned()).chain(by).collect()
        }
        Stage::Ended => vec![tr("Expired").to_owned()],
        Stage::TooLate => vec![tr("The time to claim this reward has run out").to_owned()],
        Stage::Claimed => {
            let day = q.status.claimed_at.map(|t| tf!("Claimed on {when}", when = moment(t)));
            vec![day.unwrap_or_else(|| tr("Claimed").to_owned())]
        }
    }
}

fn quest(s: &State, stage: Stage, q: &Quest, p: &Pal) -> El {
    let small = |t: String, color| text(t).font(style(13.0, 500.0)).color(color).w_full().wrap();
    let tile = el().size(sc(56.0), sc(56.0)).radius(sc(8.0)).fill(p.panel).a11y_hidden();
    let tile = match &q.picture[usize::from(s.settings.dark.get())] {
        Some(url) => {
            let tile = match s.assets.images.get(url) {
                Some(img) => tile.pixels_fit(img.pixels(), SurfaceFit::Fill),
                None => tile,
            };
            composing::emoji::wanting(tile.key(format!("quest-picture-{url}")), url.clone())
        }
        None => tile,
    };
    let by = [&q.game, &q.publisher].into_iter().filter(|t| !t.is_empty()).cloned().collect::<Vec<_>>().join(" · ");
    let state = stage_words(stage, q).join(" · ");
    let color = match stage {
        Stage::Earned | Stage::Claimed => p.green,
        Stage::Ended | Stage::TooLate => p.danger,
        _ => p.body,
    };
    let head = row().w_full().gap(sc(12.0)).child(tile).child(
        col()
            .w(0.0)
            .grow(1.0)
            .min_w(0.0)
            .gap(sc(2.0))
            .child(strong(if q.name.is_empty() { tr("A quest") } else { &q.name }, p).w_full().wrap())
            .children((!by.is_empty()).then(|| small(by, p.muted)))
            .children((!state.is_empty()).then(|| small(state, color))),
    );
    let mut out = card(p).key(format!("quest-{}", q.id)).padding(sc(14.0)).gap(sc(12.0)).child(head).children(rewards(q, p));
    // Claimed quests come without their tasks.
    if stage != Stage::Claimed && !q.tasks.is_empty() {
        out = out.child(tasks(stage, q, p));
    }
    out.children(actions(s, stage, q, p))
}

fn rewards(q: &Quest, p: &Pal) -> Option<El> {
    let list = q.ours();
    let title = match list.len() {
        0 => return None,
        1 => tr("Reward"),
        _ if q.tiered => tr("One of these rewards, while they last"),
        _ => tr("Rewards"),
    };
    let lines = list.iter().map(|r| {
        let orbs = r.orbs.map(|n| match r.nitro_orbs {
            Some(more) => tf!("{count} Orbs, {more} with Nitro", count = n, more = more),
            None => tf!("{count} Orbs", count = n),
        });
        let until = r.expires.map(|t| if t > now() { tf!("lasts until {when}", when = moment(t)) } else { tr("expired").to_owned() });
        let parts = Some(r.name.clone()).filter(|n| !n.is_empty()).into_iter().chain(orbs).chain(until);
        text(parts.collect::<Vec<_>>().join(" · ")).font(style(14.0, 400.0)).color(p.body).w_full().wrap()
    });
    Some(col().w_full().gap(sc(2.0)).child(text(title).font(style(12.0, 600.0)).color(p.muted).w_full().wrap()).children(lines))
}

/// Whether the target is a time in seconds.
fn timed(kind: &str) -> bool {
    !kind.starts_with("ACHIEVEMENT")
}

/// What to say of a task whose game tells Discord about it, whatever client is used.
fn own_report(kind: &str) -> Option<&'static str> {
    match kind {
        "ACHIEVEMENT_IN_GAME" => Some(tr("The game reports this to Discord itself.")),
        "ACHIEVEMENT_IN_ACTIVITY" => Some(tr("The activity reports this to Discord itself. It runs in Discord's own app.")),
        _ => None,
    }
}

/// `None` for a kind we don't know.
fn task_words(t: &Task, game: &str) -> Option<String> {
    let game = if game.is_empty() { tr("the game") } else { game };
    let time = span(i64::try_from(t.target).unwrap_or(i64::MAX));
    Some(match t.kind.as_str() {
        "STREAM_ON_DESKTOP" => tf!("Stream {game} to someone for {time}", game = game, time = time),
        "PLAY_ON_DESKTOP" | "PLAY_ON_DESKTOP_V2" => tf!("Play {game} on a computer for {time}", game = game, time = time),
        "PLAY_ON_XBOX" => tf!("Play {game} on Xbox for {time}", game = game, time = time),
        "PLAY_ON_PLAYSTATION" => tf!("Play {game} on PlayStation for {time}", game = game, time = time),
        "WATCH_VIDEO" => tf!("Watch a video for {time}", time = time),
        "WATCH_VIDEO_ON_MOBILE" => tf!("Watch a video on a phone for {time}", time = time),
        "PLAY_ACTIVITY" => tf!("Play the activity {game} for {time}", game = game, time = time),
        "ACHIEVEMENT_IN_GAME" => tf!("Earn an achievement in {game}", game = game),
        "ACHIEVEMENT_IN_ACTIVITY" => tf!("Earn an achievement in the activity {game}", game = game),
        _ => return None,
    })
}

fn tasks(stage: Stage, q: &Quest, p: &Pal) -> El {
    let title = match q.tasks.len() {
        1 => tr("Task"),
        _ if q.every => tr("Do all of these"),
        _ => tr("Do any one of these"),
    };
    let active = matches!(stage, Stage::Open | Stage::Accepted | Stage::Upcoming);
    let lines = q.tasks.iter().map(|t| {
        let reached = q.status.progress.get(&t.kind);
        let done = reached.is_some_and(|r| r.1);
        let words = task_words(t, &q.game);
        let known = words.is_some();
        let words = words.unwrap_or_else(|| tr("A kind of task runecord doesn't know").to_owned());
        let mut line = col()
            .w_full()
            .gap(sc(4.0))
            .child(text(words).font(style(14.0, 500.0)).color(p.text).w_full().wrap())
            .children((!t.about.is_empty()).then(|| para(t.about.clone(), p)));
        if q.status.accepted {
            line = line.child(progress(t, known, reached.map_or(0, |r| r.0), done, p));
        }
        line.children((active && !done).then(|| match own_report(&t.kind) {
            Some(words) => para(words, p),
            None => text(tr("Not supported here")).font(style(12.0, 600.0)).color(p.danger).w_full().wrap(),
        }))
    });
    let mut out = col().w_full().gap(sc(8.0)).child(text(title).font(style(12.0, 600.0)).color(p.muted)).children(lines);
    if active && q.tasks.iter().any(|t| own_report(&t.kind).is_none()) {
        out = out.child(para(tr("runecord can't play, stream or watch for a quest. Do it in Discord's own app."), p).key(format!("quest-unsupported-{}", q.id)));
    }
    // An activity isn't started from here either.
    if active && q.tasks.iter().any(|t| t.kind != "ACHIEVEMENT_IN_GAME") {
        let id = q.id.clone();
        out = out.child(row().child(button(format!("quest-web-{}", q.id), tr("Open on Discord"), Tone::Plain, p, move |s, tx| s.open_quest_web(Some(&id), tx)).label(tf!("Open {name} on Discord", name = q.name))));
    }
    out
}

/// What Discord last reported, as a bar and in numbers.
fn progress(t: &Task, known: bool, value: u64, done: bool, p: &Pal) -> El {
    let time = |n: u64| span(i64::try_from(n).unwrap_or(i64::MAX));
    let words = match t.target {
        // Without a target there is nothing to measure against.
        0 if done => tr("Done").to_owned(),
        _ if !known || t.target == 0 => tf!("Discord reports {value}", value = value),
        all if timed(&t.kind) => tf!("{done} of {all}", done = time(value), all = time(all)),
        all => tf!("{done} of {all}", done = value, all = all),
    };
    let share = if done { 1.0 } else { (value as f32 / t.target.max(1) as f32).min(1.0) };
    let bar = (t.target > 0).then(|| {
        row()
            .w_full()
            .h(sc(6.0))
            .radius(sc(3.0))
            .fill(p.input)
            .a11y_hidden()
            .child(el().h_full().w(0.0).grow(share).radius(sc(3.0)).fill(if done { p.green } else { p.blurple }))
            .child(el().w(0.0).grow(1.0 - share))
    });
    col().w_full().gap(sc(4.0)).children(bar).child(text(words).font(style(12.0, 500.0)).color(if done { p.green } else { p.muted }).w_full().wrap())
}

fn actions(s: &State, stage: Stage, q: &Quest, p: &Pal) -> Option<El> {
    let busy = s.quests.busy.contains(&q.id);
    let word = |label: &'static str| if busy { tr("Working…") } else { label };
    let id = q.id.clone();
    let act = match stage {
        Stage::Open if s.quests.blocked(now()).is_none() => {
            button(format!("quest-accept-{id}"), word(tr("Accept quest")), Tone::Primary, p, move |s, _| s.accept_quest(&id)).label(tf!("Accept {name}", name = q.name))
        }
        Stage::Earned => button(format!("quest-claim-{id}"), word(tr("Claim reward")), Tone::Primary, p, move |s, tx| s.ask_claim(&id, tx)).label(tf!("Claim the reward of {name}", name = q.name)),
        Stage::Claimed if q.ours().iter().any(|r| r.code) => {
            button(format!("quest-code-{id}"), word(tr("Show code")), Tone::Plain, p, move |s, _| s.show_reward_code(&id)).label(tf!("Show the code of {name}", name = q.name))
        }
        _ => return None,
    };
    let link = q.ours().iter().find_map(|r| r.link.clone()).filter(|_| stage == Stage::Claimed).map(|link| {
        button(format!("quest-redeem-{}", q.id), tr("Where to use it"), Tone::Plain, p, move |s, tx| {
            if tx.open_url(&link).is_err() {
                s.overlays.notice = Some(tr("No browser could be opened.").into());
            }
        })
    });
    Some(row().w_full().flex_wrap().gap(sc(8.0)).child(act.disabled(busy)).children(link))
}
