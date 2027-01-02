//! What is drawn above a running game: who is in our call, and new messages.
//!
//! It is a surface of its own that takes neither the keyboard nor the mouse. It exists only while
//! the setting is on, a game runs that isn't left out, and there has been something to show.

mod session;

use super::*;
use crate::config::Corner;
use crate::presence;
use rune::{Align, Availability, OverlayHandle, OverlayOptions, OverlaySpec, OverlaySupport, ScreenEdge};
use session::Session;
use std::time::Duration;

/// How wide it is, before scale.
const WIDTH: f32 = 280.0;
/// People listed in a big call.
const MOST_PEOPLE: usize = 8;
const MOST_NOTES: usize = 3;

/// Names of the games running here.
#[derive(Default, Debug, PartialEq)]
pub(super) struct Running {
    /// Found by their processes, the last started at the end.
    pub(super) found: Vec<String>,
    /// From apps that say they are being played, which can be editors too.
    pub(super) reported: Vec<String>,
}

impl Running {
    /// Whether the game being played may be drawn over. The last one started is the one played;
    /// without one, any app that reports and isn't left out counts.
    fn wanted(&self, left_out: &[String]) -> bool {
        match self.found.last() {
            Some(game) => !left_out.contains(game),
            None => self.reported.iter().any(|game| !left_out.contains(game)),
        }
    }
}

/// Closes the surface when it goes, whichever way the state holding it does.
struct Surface {
    handle: OverlayHandle<Sheet>,
    /// The corner and scale it was made for.
    spot: (Corner, f32),
    /// The desktop keeps it above other windows. It isn't shown before that is known.
    stays: bool,
}

impl Drop for Surface {
    fn drop(&mut self) {
        self.handle.close();
    }
}

#[derive(Default)]
pub(super) struct GameOverlay {
    /// The setting, as of the last tick.
    on: bool,
    games: Running,
    /// The [`presence::revision`] `games` is from, once every name is known.
    seen: Option<u64>,
    notes: Vec<IncomingNotification>,
    surface: Option<Surface>,
    /// What is on the screen now.
    shown: Option<Panel>,
    /// The surface asked to be brought up to date.
    due: bool,
    /// Why the desktop refused it. It isn't tried again for this game.
    failed: Option<String>,
    /// When what the desktop offers turned out to be different, and for scenes.
    session: Option<Session>,
}

impl GameOverlay {
    /// Keeps a message that alerts, for as long as the alert lasts.
    pub(super) fn note(&mut self, alert: IncomingNotification) {
        if !self.on {
            return;
        }
        self.notes.push(alert);
        let extra = self.notes.len().saturating_sub(MOST_NOTES);
        self.notes.drain(..extra);
    }

    pub(super) fn take_notes(&mut self) -> Vec<IncomingNotification> {
        std::mem::take(&mut self.notes)
    }

    /// The channel was opened: what it says is being read.
    pub(super) fn forget(&mut self, channel: &str) {
        self.notes.retain(|n| n.channel_id != channel);
    }

    /// What the desktop offers, once that is known.
    fn session(&self) -> Option<Session> {
        // Scenes and tests look the same on every desktop.
        self.session.or_else(|| if notify::tray::APP.get().is_some() { session::current() } else { Some(Session::Layer) })
    }

    /// Takes in what became of the surface, made but not shown yet.
    fn settle(&mut self, answer: Availability, on_top: OverlaySupport, why: Option<String>) {
        let Some(surface) = &mut self.surface else { return };
        match answer {
            Availability::Available if on_top == OverlaySupport::Supported => {
                surface.stays = true;
                return;
            }
            // Rune's last resort is an ordinary window, which would sit among the others and
            // could take the keyboard from the game.
            Availability::Available => self.session = Some(Session::Bare),
            Availability::Unavailable => {}
            _ => return,
        }
        self.failed = Some(why.unwrap_or_default());
        (self.surface, self.shown) = (None, None);
    }
}

#[derive(Clone, Debug)]
struct Picture(Image);

impl PartialEq for Picture {
    fn eq(&self, other: &Self) -> bool {
        self.0.id() == other.0.id()
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Person {
    /// Colours the avatar; empty when nobody is to be told apart.
    id: String,
    name: String,
    picture: Option<Picture>,
    speaking: bool,
    muted: bool,
    deafened: bool,
}

/// Everything the overlay draws.
#[derive(Clone, Debug, Default, PartialEq)]
struct Panel {
    people: Vec<Person>,
    /// How many more are in the call.
    more: usize,
    /// Titles and texts.
    notes: Vec<(String, String)>,
    corner: Corner,
    scale: f32,
}

/// The state of the overlay's surface.
#[derive(Default)]
struct Sheet {
    panel: Panel,
    /// When the next message goes, on this surface's own clock.
    until: Option<f64>,
}

impl State {
    /// Shows, changes or takes away the overlay. Returns whether the settings show something new.
    pub(super) fn overlay_tick(&mut self) -> bool {
        let cfg = crate::config::get();
        let was_on = std::mem::replace(&mut self.game_overlay.on, cfg.overlay);
        if !cfg.overlay {
            if was_on {
                self.game_overlay = GameOverlay::default();
            }
            return was_on;
        }
        // Only the running app has a handle: tests and scenes never touch the desktop.
        if self.is_behind() || notify::tray::APP.get().is_none() {
            return false;
        }
        let mut changed = false;
        let revision = presence::revision();
        if self.game_overlay.seen != Some(revision) {
            let (games, known) = self.games_here(presence::current(), crate::games::current());
            changed = self.game_overlay.games != games;
            self.game_overlay.games = games;
            self.game_overlay.seen = known.then_some(revision);
        }
        self.expire_overlay_notes();
        if self.session.me.is_none() || !self.game_overlay.games.wanted(&cfg.overlay_hidden_games) {
            let overlay = &mut self.game_overlay;
            (overlay.surface, overlay.shown) = (None, None);
            return changed | overlay.failed.take().is_some();
        }
        let possible = self.game_overlay.failed.is_none() && self.game_overlay.session().is_some_and(Session::works);
        let panel = if possible { self.overlay_panel(&cfg) } else { None };
        self.show_overlay(panel);
        changed
    }

    fn expire_overlay_notes(&mut self) {
        let now = self.now;
        self.game_overlay.notes.retain(|n| n.expires_at > now);
    }

    /// What to draw now; nothing when there is no game to draw over or nothing to tell.
    fn overlay_panel(&self, cfg: &Config) -> Option<Panel> {
        if !self.game_overlay.games.wanted(&cfg.overlay_hidden_games) {
            return None;
        }
        let hidden = self.hides_personal();
        let mut people: Vec<Person> = Vec::new();
        if cfg.overlay_voice {
            people.extend(self.roster().into_iter().map(|(user, muted, deafened)| {
                let speaking = self.is_speaking(&user.id);
                if hidden {
                    let name = if self.is_me(&user.id) { tr("You") } else { tr("Someone") };
                    return Person { id: String::new(), name: name.to_owned(), picture: None, speaking, muted, deafened };
                }
                // One that is still decoding has no size; we're woken when it's done.
                let picture = user.avatar_url().and_then(|url| self.assets.images.get(&url)).filter(|i| i.size().is_some());
                Person { name: user.display().to_owned(), picture: picture.cloned().map(Picture), id: user.id, speaking, muted, deafened }
            }));
        }
        let more = people.len().saturating_sub(MOST_PEOPLE);
        if more > 0 {
            people.sort_by_key(|p| !p.speaking);
            people.truncate(MOST_PEOPLE);
        }
        let notes = if cfg.overlay_messages { &self.game_overlay.notes[..] } else { &[] };
        let notes: Vec<_> = notes.iter().map(|n| self.notification_text(n)).collect();
        (!people.is_empty() || !notes.is_empty()).then(|| Panel { people, more, notes, corner: cfg.overlay_corner, scale: cfg.scale })
    }

    /// The avatars on the overlay, to be fetched and kept like those in the window.
    pub(super) fn overlay_pictures(&self) -> Vec<String> {
        if self.game_overlay.shown.is_none() || self.hides_personal() {
            return Vec::new();
        }
        self.roster().iter().filter_map(|(user, ..)| user.avatar_url()).collect()
    }

    fn show_overlay(&mut self, panel: Option<Panel>) {
        let Some(app) = notify::tray::APP.get() else { return };
        let due = std::mem::take(&mut self.game_overlay.due);
        let Some(panel) = panel else {
            // A hidden one would be made anew to show again, with no telling as what.
            (self.game_overlay.surface, self.game_overlay.shown) = (None, None);
            return;
        };
        if !due && self.game_overlay.shown.as_ref() == Some(&panel) {
            return;
        }
        let spot = (panel.corner, panel.scale);
        // The surface removes messages by its own clock: a closed or covered window may not wake.
        let goes = self.game_overlay.notes.iter().map(|n| n.expires_at).reduce(f64::min).filter(|_| !panel.notes.is_empty());
        let left = goes.map(|at| (at - self.now).max(0.05));
        let appears = self.game_overlay.shown.replace(panel.clone()).is_none();
        if self.game_overlay.surface.as_ref().is_none_or(|s| s.spot != spot) {
            let first = panel.clone();
            let handle = app.overlay(move || (sheet_spec(spot.0), Sheet { panel: first, until: None }));
            self.game_overlay.surface = Some(Surface { handle, spot, stays: false });
        }
        if let Some(surface) = &self.game_overlay.surface {
            surface.handle.update(move |sheet, tx| {
                sheet.panel = panel;
                sheet.until = left.map(|left| tx.clock() + left);
                if let Some(left) = left {
                    tx.wake_after(Duration::from_secs_f64(left));
                }
            });
            // Does nothing when it's up; layer-shell may have taken it away with a monitor.
            // XWayland doesn't, and if it went itself an ordinary window would come instead.
            if surface.stays && self.game_overlay.session() != Some(Session::Xwayland) {
                surface.handle.show();
            }
        }
        if appears {
            self.request_images();
        }
    }

    /// The desktop made the surface, or couldn't. One replaced since has nothing to say.
    fn overlay_answered(&mut self) {
        let Some(Surface { handle, .. }) = &self.game_overlay.surface else { return };
        let (answer, on_top, why) = (handle.availability(), handle.capabilities().always_on_top, handle.failure());
        self.game_overlay.settle(answer, on_top, why);
        if let Some(surface) = self.game_overlay.surface.as_ref().filter(|s| s.stays) {
            surface.handle.show();
        }
    }

    /// The overlay follows the account that comes to the front.
    pub(super) fn take_overlay(&mut self, from: &mut State) {
        self.game_overlay = std::mem::take(&mut from.game_overlay);
        self.game_overlay.notes.clear();
        from.game_overlay.on = self.game_overlay.on;
    }

    pub(super) fn open_overlay_settings(&mut self) {
        self.open_page(tr("Game overlay"), page);
    }
}

fn sheet_spec(corner: Corner) -> OverlaySpec<Sheet> {
    OverlaySpec::new("runecord-overlay", (sc(WIDTH), 0.0), |sheet: &Sheet, _: &mut Cx<Sheet>| panel_view(&sheet.panel))
        .edge(if corner.bottom() { ScreenEdge::Bottom } else { ScreenEdge::Top })
        .margin(sc(16.0))
        .align(if corner.right() { Align::End } else { Align::Start })
        .inset(sc(16.0))
        // Everything passes through to the game, and the keyboard is never asked for. `prewarm`
        // makes the surface unseen, so that what it turned out to be is known before it shows.
        .options(OverlayOptions { input: rune::OverlayInput::None, keys: rune::KeyPolicy::None, prewarm: true, ..Default::default() })
        .fit_content_height()
        .poll(|sheet, now, tx| {
            let Some(until) = sheet.until else { return false };
            if now < until {
                tx.wake_after(Duration::from_secs_f64(until - now));
                return false;
            }
            sheet.until = None;
            if let Some(app) = notify::tray::APP.get() {
                app.update_if(|s, tx| {
                    s.now = tx.clock();
                    s.game_overlay.due = true;
                    s.overlay_tick()
                });
            }
            false
        })
        .on_availability(|_, _, _| {
            if let Some(app) = notify::tray::APP.get() {
                app.update(|s, _| s.overlay_answered());
            }
        })
}

/// Dark whatever the theme is, to be read above any game.
fn panel_view(panel: &Panel) -> El {
    let p = pal(Mode::Dark, true);
    let more = (panel.more > 0).then(|| {
        el().px(sc(10.0))
            .py(sc(4.0))
            .radius(sc(14.0))
            .fill(p.rail.alpha(0.75))
            .child(text(tf!("{n} more", n = panel.more)).font(style(12.0, 500.0)).color(p.muted))
    });
    let people: Vec<El> = panel.people.iter().enumerate().map(|(at, person)| person_view(at, person, &p)).chain(more).collect();
    let notes = panel.notes.iter().enumerate().map(|(at, (title, body))| {
        col()
            .key(format!("overlay-note-{at}"))
            .role("status")
            .label(format!("{title}. {body}"))
            .w_full()
            .px(sc(12.0))
            .py(sc(8.0))
            .gap(sc(2.0))
            .radius(sc(8.0))
            .fill(p.rail.alpha(0.85))
            .child(text(title.clone()).font(style(13.0, 700.0)).color(p.text).w_full().max_lines(1))
            .child(text(body.clone()).font(style(13.0, 400.0)).color(p.body).w_full().wrap().max_lines(3))
    });
    // The call stays at the edge of the screen; messages come and go beside it.
    let (first, last) = if panel.corner.bottom() { (notes.collect(), people) } else { (people, notes.collect()) };
    let list = col().w_full().gap(sc(6.0));
    let list = if panel.corner.right() { list.items_end() } else { list.items_start() };
    list.children(first).children(last)
}

fn person_view(at: usize, person: &Person, p: &Pal) -> El {
    let (flags, mark) = if person.deafened {
        (tr(" · deafened"), Some(&icons::DEAFENED))
    } else if person.muted {
        (tr(" · muted"), Some(&icons::MIC_OFF))
    } else if person.speaking {
        (tr(" · speaking"), None)
    } else {
        ("", None)
    };
    row()
        .key(format!("overlay-person-{at}"))
        .role("img")
        .label(tf!("Voice participant {name}{flags}", name = person.name, flags = flags))
        .h(sc(32.0))
        .pl(sc(4.0))
        .pr(sc(10.0))
        .gap(sc(8.0))
        .center_y()
        .radius(sc(16.0))
        .fill(p.rail.alpha(0.75))
        .child(
            face(&person.name, &person.id, 24.0, person.picture.as_ref().map(|i| &i.0), p)
                .border(2.0, if person.speaking { p.green } else { Color::TRANSPARENT }),
        )
        .child(
            text(person.name.clone())
                .font(style(13.0, 600.0))
                .color(if person.speaking { p.text } else { p.body })
                .max_w(sc(WIDTH - 80.0))
                .max_lines(1),
        )
        .children(mark.map(|mark| rune::icon(mark, sc(16.0)).color(p.danger)))
}

fn page(s: &State, p: &Pal) -> El {
    let cfg = crate::config::get();
    let overlay = &s.game_overlay;
    let switch = |key: &str, label: &str, on: bool, flip: fn(&mut Config)| {
        segment(key, if on { tr("On") } else { tr("Off") }, on, p, move |s| tweak(s, flip)).label(label.to_owned())
    };
    let note = |words: String, color: Color| text(words).font(style(13.0, 400.0)).color(color).w_full().wrap();
    let session = overlay.session();
    let mut out = col()
        .w_full()
        .gap(sc(4.0))
        .child(setting_row(
            tr("Show over games"),
            tr("Who is in your call and new messages, in a corner of the running game. It never takes the keyboard or the mouse."),
            p,
            switch("overlay-on", tr("Show over games"), cfg.overlay, |c| c.overlay = !c.overlay),
        ))
        .children(session.map(|found| note(found.note().to_owned(), if found.works() { p.muted } else { p.danger }).key("overlay-session")));
    if session.is_some_and(Session::works)
        && let Some(why) = &overlay.failed
    {
        out = out.child(note(tf!("The desktop refused the overlay: {e}", e = why), p.danger));
    }
    if !cfg.overlay {
        return out;
    }
    let corner = |key: &'static str, label: &str, corner: Corner| {
        segment(key, label, cfg.overlay_corner == corner, p, move |s| tweak(s, |c| c.overlay_corner = corner))
    };
    out = out
        .child(divider(p.edge))
        .child(setting_row(
            tr("Corner"),
            tr("Of the screen the desktop picks: the main one on X11."),
            p,
            row()
                .max_w(sc(260.0))
                .flex_wrap()
                .justify_end()
                .gap(sc(6.0))
                .child(corner("overlay-top-left", tr("Top left"), Corner::TopLeft))
                .child(corner("overlay-top-right", tr("Top right"), Corner::TopRight))
                .child(corner("overlay-bottom-left", tr("Bottom left"), Corner::BottomLeft))
                .child(corner("overlay-bottom-right", tr("Bottom right"), Corner::BottomRight)),
        ))
        .child(divider(p.edge))
        .child(setting_row(
            tr("People in the call"),
            tr("With who is speaking, muted or deafened."),
            p,
            switch("overlay-voice", tr("People in the call"), cfg.overlay_voice, |c| c.overlay_voice = !c.overlay_voice),
        ))
        .child(divider(p.edge))
        .child(setting_row(
            tr("New messages"),
            tr("The ones that alert you, for a few seconds."),
            p,
            switch("overlay-messages", tr("New messages"), cfg.overlay_messages, |c| c.overlay_messages = !c.overlay_messages),
        ))
        .child(note(tr("Streamer mode hides names, pictures and messages here too. Recordings of the whole screen include the overlay.").to_owned(), p.muted))
        .child(divider(p.edge))
        .child(el().h(sc(8.0)))
        .child(text(tr("Games")).font(style(16.0, 600.0)).color(p.text))
        .child(note(tr("Found on this computer, along with apps that report being played. The overlay doesn't show them on your account; \"Find running games\" does.").to_owned(), p.muted));
    let running = overlay.games.found.iter().chain(&overlay.games.reported).map(String::as_str);
    out.children(people::activity::game_rows(
        "overlay-game",
        running.collect(),
        &cfg.overlay_hidden_games,
        p,
        |name, hidden| if hidden { tf!("Show the overlay over {name}", name = name) } else { tf!("Keep the overlay off {name}", name = name) },
        |c| &mut c.overlay_hidden_games,
    ))
}

/// The overlay as it looks above a game, drawn in a page.
fn scene_preview(s: &State, _: &Pal) -> El {
    let cfg = crate::config::get();
    el().w_full()
        .h(sc(440.0))
        .padding(sc(16.0))
        .fill(c("#3f6b4f"))
        .child(col().w(sc(WIDTH)).children(s.overlay_panel(&cfg).as_ref().map(panel_view)))
}

pub(super) fn scene_overlay(s: &mut State) {
    calls::scene_people(s, 2);
    s.game_overlay.games.found = vec!["Factorio".into()];
    let alert = |id: &str, author: &str, preview: &str, is_dm| IncomingNotification {
        channel_id: if is_dm { "7" } else { "22" }.into(),
        guild_id: (!is_dm).then(|| "100".into()),
        message_id: id.into(),
        channel_name: if is_dm { author } else { "random" }.into(),
        author: author.into(),
        preview: preview.into(),
        is_dm,
        is_mention: !is_dm,
        expires_at: 5.0,
        account: None,
    };
    s.game_overlay.notes = vec![
        alert("90", "Cleo", "@Ann, could you review the new notification flow before tonight's release?", false),
        alert("91", "Bob", "One more round?", true),
    ];
    s.open_page(tr("Game overlay"), scene_preview);
}

pub(super) fn scene_overlay_streamer(s: &mut State) {
    scene_overlay(s);
    // Sharing our screen turns streamer mode on.
    s.voice_call.note_own_state(Some("100".into()), Some("12".into()), false, false, true, true);
}

pub(super) fn scene_overlay_settings(s: &mut State) {
    scene_main(s);
    crate::config::set(Config { overlay: true, overlay_hidden_games: vec!["Zed".into()], ..(*crate::config::get()).clone() });
    s.game_overlay.games = Running { found: vec!["Factorio".into()], reported: vec!["Zed".into()] };
    s.open_overlay_settings();
}

pub(super) fn scene_overlay_unsupported(s: &mut State) {
    scene_main(s);
    s.game_overlay.session = Some(Session::Bare);
    s.open_overlay_settings();
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use super::*;
    use serde_json::json;

    /// In a call with Bob, who speaks, and Cleo, who is muted, while Factorio runs.
    fn playing() -> State {
        let (mut s, _rx) = testing::state();
        calls::scene_people(&mut s, 2);
        s.game_overlay.on = true;
        s.game_overlay.games.found = vec!["Factorio".into()];
        s
    }

    fn says(s: &mut State, id: &str, words: &str) {
        let m = json!({"id": id, "channel_id": "22", "guild_id": "100", "content": words,
            "author": {"id": "9", "username": "bob"}, "timestamp": "2026-12-20T05:59:03+00:00"});
        s.apply(Event::Message(serde_json::from_value(m).unwrap()), &mut Tx::default());
    }

    #[test]
    fn the_game_being_played_decides() {
        let of = |found: &[&str], reported: &[&str], left_out: &[&str]| {
            let own = |list: &[&str]| list.iter().map(|g| (*g).to_owned()).collect::<Vec<_>>();
            Running { found: own(found), reported: own(reported) }.wanted(&own(left_out))
        };
        assert!(!of(&[], &[], &[]), "no game");
        assert!(of(&["Factorio"], &[], &[]));
        assert!(!of(&["Factorio"], &[], &["Factorio"]));
        assert!(!of(&["Wallpaper", "Factorio"], &[], &["Factorio"]), "an older one behind it doesn't count");
        assert!(of(&["Wallpaper", "Factorio"], &[], &["Wallpaper"]));
        assert!(!of(&["Factorio"], &["Zed"], &["Factorio"]), "nor does an editor");
        assert!(of(&["Factorio"], &["Zed"], &["Zed"]));
        assert!(of(&[], &["Zed", "Doom"], &["Zed"]));
        assert!(!of(&[], &["Zed"], &["Zed"]));
    }

    #[test]
    fn it_shows_only_what_was_asked_for_and_nothing_when_that_is_empty() {
        let mut s = playing();
        let cfg = Config { overlay: true, ..Config::default() };
        let panel = s.overlay_panel(&cfg).unwrap();
        let people: Vec<_> = panel.people.iter().map(|p| (p.name.as_str(), p.speaking, p.muted)).collect();
        assert_eq!(people, [("Ann", false, false), ("Bob", true, false), ("Cleo", false, true)]);
        assert!(panel.notes.is_empty());

        let messages_only = Config { overlay_voice: false, ..cfg.clone() };
        assert_eq!(s.overlay_panel(&messages_only), None);
        says(&mut s, "5000", "one more round?");
        assert_eq!(s.overlay_panel(&messages_only).unwrap().notes, [("New message in #random".to_owned(), "bob: one more round?".to_owned())]);
        assert!(s.overlay_panel(&Config { overlay_messages: false, ..cfg.clone() }).unwrap().notes.is_empty());
        assert_eq!(s.overlay_panel(&Config { overlay_hidden_games: vec!["Factorio".into()], ..cfg.clone() }), None);

        s.now = 5.0;
        s.expire_overlay_notes();
        assert_eq!(s.overlay_panel(&messages_only), None, "messages don't stay");
        s.end_call();
        assert_eq!(s.overlay_panel(&cfg), None);
    }

    #[test]
    fn messages_that_do_not_alert_stay_out() {
        let mut s = playing();
        s.notify.mode = NotificationMode::Priority;
        says(&mut s, "5000", "no mention");
        s.notify.mode = NotificationMode::All;
        settings_proto::set_for_test(&mut s, settings_proto::Kind::General, crate::proto::Msg::default());
        s.set_status("dnd");
        assert!(s.do_not_disturb());
        says(&mut s, "5001", "do not disturb");
        s.set_status("online");
        assert!(s.game_overlay.notes.is_empty());
        for id in ["5002", "5003", "5004", "5005"] {
            says(&mut s, id, id);
        }
        let kept: Vec<_> = s.game_overlay.notes.iter().map(|n| n.preview.as_str()).collect();
        assert_eq!(kept, ["5003", "5004", "5005"]);
        s.open_channel("22", &mut Tx::default());
        assert!(s.game_overlay.notes.is_empty(), "they're being read");
        s.game_overlay.on = false;
        s.open_channel("20", &mut Tx::default());
        says(&mut s, "5006", "off");
        assert!(s.game_overlay.notes.is_empty());
    }

    fn surface() -> Option<Surface> {
        Some(Surface { handle: OverlayHandle::disconnected(), spot: (Corner::TopLeft, 1.0), stays: false })
    }

    #[test]
    fn only_a_surface_that_stays_on_top_is_shown() {
        let after = |answer, on_top, why: Option<&str>| {
            let mut overlay = GameOverlay { surface: surface(), shown: Some(Panel::default()), ..Default::default() };
            overlay.settle(answer, on_top, why.map(str::to_owned));
            assert_eq!(overlay.surface.is_some(), overlay.shown.is_some());
            (overlay.surface.map(|s| s.stays), overlay.failed, overlay.session)
        };
        assert_eq!(after(Availability::Unknown, OverlaySupport::Unknown, None), (Some(false), None, None));
        assert_eq!(after(Availability::Available, OverlaySupport::Supported, None), (Some(true), None, None));
        assert_eq!(after(Availability::Available, OverlaySupport::Unsupported, None), (None, Some(String::new()), Some(Session::Bare)));
        assert_eq!(after(Availability::Unavailable, OverlaySupport::Supported, Some("no GPU")), (None, Some("no GPU".to_owned()), None));
    }

    #[test]
    fn the_overlay_goes_to_the_account_in_front_without_the_others_messages() {
        let mut from = playing();
        says(&mut from, "5000", "for the first account");
        from.game_overlay.surface = surface();
        from.game_overlay.shown = Some(Panel::default());
        let (mut to, _rx) = testing::state();
        to.take_overlay(&mut from);
        assert!(to.game_overlay.surface.is_some() && to.game_overlay.shown.is_some());
        assert_eq!(to.game_overlay.games.found, ["Factorio"]);
        assert!(to.game_overlay.notes.is_empty());
        assert!(from.game_overlay.surface.is_none() && from.game_overlay.shown.is_none());
        says(&mut from, "5001", "while behind");
        assert_eq!(from.game_overlay.take_notes().len(), 1, "it still passes on its alerts");
    }

    #[test]
    fn streamer_mode_leaves_nothing_personal() {
        let mut s = playing();
        says(&mut s, "5000", "my address is");
        let cfg = Config { overlay: true, ..Config::default() };
        s.voice_call.note_own_state(Some("100".into()), Some("12".into()), false, false, true, true);
        let panel = s.overlay_panel(&cfg).unwrap();
        let people: Vec<_> = panel.people.iter().map(|p| (p.name.as_str(), p.id.as_str(), p.picture.is_some(), p.speaking)).collect();
        assert_eq!(people, [("You", "", false, false), ("Someone", "", false, true), ("Someone", "", false, false)]);
        assert_eq!(panel.notes, [("New message".to_owned(), "Hidden by streamer mode".to_owned())]);
        s.game_overlay.shown = Some(panel);
        assert!(s.overlay_pictures().is_empty());
    }

    #[test]
    fn a_big_call_keeps_whoever_speaks_in_sight() {
        let mut s = playing();
        for id in 100..120 {
            s.voice_call.note_participant(id.to_string(), Some("12".into()), format!("session-{id}"), false, false, false);
        }
        s.note_speaking("119".into(), true);
        let panel = s.overlay_panel(&Config { overlay: true, ..Config::default() }).unwrap();
        assert_eq!((panel.people.len(), panel.more), (MOST_PEOPLE, 23 - MOST_PEOPLE));
        assert!(panel.people.iter().any(|p| p.id == "119") && panel.people.iter().any(|p| p.id == "9"));
    }
}
