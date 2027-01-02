//! The song on a profile, and the bar above our own name.

use super::*;
use crate::app::dialog::{Tone, button};
use crate::spotify;

/// Someone's song with its picture and progress, and what can be done with it.
pub(in crate::app) fn song_view(s: &State, user: &User, p: &Pal) -> Option<El> {
    let song = s.presence(&user.id)?.song.as_deref()?;
    let now = clock();
    let frame = el().size(sc(72.0), sc(72.0)).radius(sc(6.0)).role("img").label(tf!("Album: {album}", album = song.album));
    let url = spotify::art_url(&song.art);
    let picture = match url.as_ref().and_then(|u| s.assets.images.get(u)) {
        Some(image) => frame.fill(p.hover).pixels_fit(image.pixels(), SurfaceFit::Fill),
        None => frame.fill(p.hover).center().child(text("♪").font(style(28.0, 500.0)).color(p.muted)),
    };
    let picture = match url {
        Some(url) => composing::emoji::wanting(picture.key(format!("song-art-{url}")), url),
        None => picture,
    };
    let length = song.end_ms - song.start_ms;
    let at = (now - song.start_ms).clamp(0, length);
    let (at_s, length_s) = (at as f64 / 1000.0, length as f64 / 1000.0);
    let small = |t: String| text(t).font(style(12.0, 400.0)).color(p.muted);
    let line = |t: String, color: Color, weight: f32| text(t).font(style(14.0, weight)).color(color).w_full().max_lines(1);
    let words = col()
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .gap(sc(2.0))
        .child(small(tr("Listening to Spotify").into()))
        .children((!song.title.is_empty()).then(|| line(song.title.clone(), p.text, 700.0)))
        .children((!song.artists.is_empty()).then(|| line(song.artists.replace(';', ","), p.body, 400.0)))
        .children((!song.album.is_empty()).then(|| line(song.album.clone(), p.muted, 400.0)));
    let progress = row()
        .w_full()
        .gap(sc(8.0))
        .center_y()
        .child(small(media::clock_time(at_s)))
        .child(
            el().key("song-progress")
                .role("progressbar")
                .label(tr("Song progress"))
                .range_value(at_s, 0.0, length_s)
                .w(0.0)
                .grow(1.0)
                .h(sc(4.0))
                .radius(sc(2.0))
                .fill(p.hover)
                .child(el().h_full().w_frac(at as f32 / length as f32).radius(sc(2.0)).fill(p.green)),
        )
        .child(small(media::clock_time(length_s)));
    let mut card = col()
        .key("song")
        .role("group")
        .label(tr("Listening to Spotify"))
        .w_full()
        .gap(sc(10.0))
        .padding(sc(12.0))
        .radius(sc(8.0))
        .fill(p.panel)
        .child(row().w_full().gap(sc(12.0)).center_y().child(picture).child(words))
        .child(progress);
    if s.is_me(&user.id) {
        return Some(card);
    }
    let listening = &s.people.listening;
    let following = listening.session.as_ref().is_some_and(|x| x.once.is_none() && x.user.id == user.id);
    let mut actions = Vec::new();
    let why_not = if following { None } else { s.cant_listen(user, now) };
    if following {
        actions.push(button("song-stop", tr("Stop listening along"), Tone::Plain, p, |s, _| s.stop_listening()));
    } else if why_not.is_none() {
        let with = user.clone();
        actions.push(button("song-listen", tr("Listen along"), Tone::Primary, p, move |s, tx| s.listen_along(&with, clock(), tx)));
    }
    if let Some(track) = song.track.clone().filter(|_| song.flags & PLAY != 0) {
        let of = user.clone();
        actions.push(button("song-play", tr("Play on Spotify"), Tone::Plain, p, move |s, tx| s.play_song(&of, track.clone(), clock(), tx)));
    }
    if !actions.is_empty() {
        card = card.child(row().w_full().flex_wrap().gap(sc(8.0)).children(actions));
    }
    card = card.children(why_not.map(|why| text(why).font(style(13.0, 400.0)).color(p.muted).w_full().wrap()));
    let trouble = listening.trouble.as_ref().filter(|t| t.user.id == user.id);
    Some(card.children(trouble.map(|t| trouble_view("song", t, p))))
}

/// What is missing, in words, and what helps. `at` keeps the buttons of two places apart.
fn trouble_view(at: &str, trouble: &Trouble, p: &Pal) -> El {
    let Trouble { user, problem, track } = trouble;
    let words = match problem {
        Problem::NotLinked => tr("Songs play on your own Spotify. Link your Spotify account first.").to_owned(),
        Problem::Relink | Problem::Expired => tr("Discord can no longer use your Spotify account. Link it again.").to_owned(),
        Problem::Premium => tr("Spotify lets other apps play music only for Premium accounts.").to_owned(),
        Problem::NoDevice => tr("Spotify isn't open anywhere. Open it, play something for a moment, then try again.").to_owned(),
        Problem::Busy(_) | Problem::Quota => tr("Spotify takes no more requests for now. Try again in a few minutes.").to_owned(),
        Problem::Refused(e) => tf!("Spotify didn't allow it: {e}", e = e),
        Problem::Down(e) => tf!("Spotify can't be reached: {e}", e = e),
    };
    let fix: Option<(&str, fn(&mut State, &mut Tx))> = match problem {
        Problem::NotLinked | Problem::Relink | Problem::Expired => {
            Some((tr("Link Spotify"), |s, _| s.connect_service("spotify", tr("Finish in your browser, then try again"))))
        }
        Problem::Premium => Some((tr("See Spotify Premium"), |s, tx| _ = s.open_web("https://www.spotify.com/premium/", tx))),
        Problem::NoDevice => Some((tr("Open Spotify"), |s, tx| _ = s.open_web("https://open.spotify.com/", tx))),
        _ => None,
    };
    let (with, once) = (user.clone(), track.clone());
    let again = move |s: &mut State, tx: &mut Tx| match &once {
        Some(track) => s.play_song(&with, track.clone(), clock(), tx),
        None => s.listen_along(&with, clock(), tx),
    };
    // The song's page works for everyone.
    let page = track.as_ref().map(|t| spotify::track_page(t));
    col()
        .w_full()
        .gap(sc(8.0))
        .child(text(words).font(style(13.0, 500.0)).color(p.body).w_full().wrap())
        .child(
            row()
                .w_full()
                .flex_wrap()
                .gap(sc(6.0))
                .children(fix.map(|(label, act)| button(format!("{at}-fix"), label, Tone::Primary, p, act)))
                .children(page.map(|url| button(format!("{at}-page"), tr("Open the song's page"), Tone::Plain, p, move |s, tx| _ = s.open_web(&url, tx))))
                .child(button(format!("{at}-again"), tr("Try again"), Tone::Plain, p, again))
                .child(button(format!("{at}-dismiss"), tr("Dismiss"), Tone::Plain, p, |s, _| s.people.listening.trouble = None)),
        )
}

/// Who we listen along with, or why it didn't work, above our own name.
pub(in crate::app) fn bar(s: &State, p: &Pal) -> Option<El> {
    let listening = &s.people.listening;
    let body = match listening.session.as_ref().filter(|x| x.once.is_none()) {
        Some(session) => {
            let name = s.friend_name(&session.user);
            let song = s.presence(&session.user.id).and_then(|p| p.song.as_deref());
            let shared = song.is_none_or(|x| x.followed().is_some());
            let words = if !shared {
                tf!("Waiting for {name}'s next song", name = name)
            } else if session.plays() {
                tf!("Listening along with {name}", name = name)
            } else if matches!(session.heard, Heard::Paused { .. }) {
                tf!("Waiting for {name} to play on", name = name)
            } else {
                tf!("Joining {name}…", name = name)
            };
            let below = if shared {
                song.map(|x| x.title.clone()).filter(|t| !t.is_empty())
            } else {
                Some(tr("This song can't be listened to along.").to_owned())
            };
            row()
                .w_full()
                .gap(sc(8.0))
                .center_y()
                .child(
                    col()
                        .w(0.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .child(text(words).font(style(13.0, 600.0)).color(p.green).w_full().wrap())
                        .children(below.map(|t| text(t).font(style(12.0, 400.0)).color(p.muted).w_full().wrap().max_lines(2))),
                )
                .child(button("listening-stop", tr("Stop"), Tone::Plain, p, |s, _| s.stop_listening()).label(tr("Stop listening along")))
        }
        None => trouble_view("listening", listening.trouble.as_ref()?, p),
    };
    Some(el().key("listening-bar").role("status").label(tr("Listening along")).w_full().padding(sc(8.0)).child(body))
}

/// Bob's card with his song on it; `flags` say what he lets others do.
fn song_scene(s: &mut State, flags: u64) {
    scene_friends(s);
    let start = clock() - 83_000;
    let song = Song {
        title: "Paper Lanterns".into(),
        artists: "The Night Ferry; Ada Moss".into(),
        album: "Harbour Songs".into(),
        art: "spotify:ab67616d0000b273".into(),
        track: Some("0000000000000000000001".into()),
        start_ms: start,
        end_ms: start + 214_000,
        flags,
        party: Some("spotify:9".into()),
    };
    if let (Some(cache), Some(url)) = (&s.assets.cache, spotify::art_url(&song.art)) {
        let image = cache.load(demo_png(96, 96, [30, 110, 90]));
        s.assets.images.insert(url, image);
    }
    let playing = status::Presence { status: "online".into(), song: Some(Box::new(song)), ..Default::default() };
    s.people.presences.insert("9".into(), playing);
    let bob = demo_user("9", "Bob");
    let request = s.people.open_profile(bob.clone());
    s.people.profile_loaded("9", request, bob);
}

fn trouble_scene(s: &mut State, problem: Problem) {
    song_scene(s, SYNC | PLAY);
    s.people.listening.trouble = Some(Trouble { user: demo_user("9", "Bob"), problem, track: None });
}

pub(in crate::app) fn scene_song(s: &mut State) {
    song_scene(s, SYNC | PLAY);
}

/// Listening along with Bob, whose song has these flags.
fn bar_scene(s: &mut State, flags: u64) {
    song_scene(s, flags);
    s.people.close_profile();
    // The friends page takes the account area's place in a narrow window.
    (s.location.guild, s.location.channel) = (Some("100".into()), Some("20".into()));
    let mut session = Session::new(demo_user("9", "Bob"), None);
    session.heard = Heard::Song { track: String::new(), start_ms: 0, end_ms: 0 };
    // Keeps the scene as it is: an answer that never comes.
    session.waiting = Some((0, Sent::Do(Action::State, Heard::Nothing)));
    s.people.listening.session = Some(session);
}

pub(in crate::app) fn scene_bar(s: &mut State) {
    bar_scene(s, SYNC | PLAY);
}

pub(in crate::app) fn scene_bar_waiting(s: &mut State) {
    bar_scene(s, 0);
}

pub(in crate::app) fn scene_play_failed(s: &mut State) {
    trouble_scene(s, Problem::Premium);
    if let Some(trouble) = &mut s.people.listening.trouble {
        trouble.track = Some("0000000000000000000001".into());
    }
}

pub(in crate::app) fn scene_not_shared(s: &mut State) {
    song_scene(s, 0);
}

pub(in crate::app) fn scene_not_a_friend(s: &mut State) {
    song_scene(s, SYNC | PLAY);
    s.people.replace_friends(None, Vec::new());
}

pub(in crate::app) fn scene_not_linked(s: &mut State) {
    trouble_scene(s, Problem::NotLinked);
}

pub(in crate::app) fn scene_relink(s: &mut State) {
    trouble_scene(s, Problem::Relink);
}

pub(in crate::app) fn scene_premium(s: &mut State) {
    trouble_scene(s, Problem::Premium);
}

pub(in crate::app) fn scene_no_device(s: &mut State) {
    trouble_scene(s, Problem::NoDevice);
}

pub(in crate::app) fn scene_busy(s: &mut State) {
    trouble_scene(s, Problem::Quota);
}

pub(in crate::app) fn scene_refused(s: &mut State) {
    trouble_scene(s, Problem::Refused("Player command failed: Restriction violated".into()));
}

pub(in crate::app) fn scene_unreachable(s: &mut State) {
    trouble_scene(s, Problem::Down("HTTP 502".into()));
}
