//! Voice settings, who is speaking, and how loud each person is.

use super::dialog::{Dialog, Field};
use super::menu::MenuItem;
use super::*;
use crate::config::Talk;
use crate::worker::sounds::{self, Sound};
use crate::worker::{MicrophoneTest, dsp, voice_settings};

type Devices = Vec<(String, String)>;

#[derive(Default)]
pub struct Voice {
    speaking: HashSet<String>,
    /// Microphones and speakers, listed when the settings open.
    devices: Option<(Devices, Devices)>,
    test: Option<MicrophoneTest>,
    /// The push-to-talk key as registered, or why it can't be.
    talk_key: Option<(String, Result<rune::ShortcutId, String>)>,
}

impl State {
    pub(super) fn note_speaking(&mut self, user: String, on: bool) {
        if on {
            self.voice.speaking.insert(user);
        } else {
            self.voice.speaking.remove(&user);
        }
    }

    pub(super) fn is_speaking(&self, user: &str) -> bool {
        self.voice.speaking.contains(user) && self.voice_call.participant(user).is_some_and(|p| !p.muted && !p.deafened) && self.may_be_heard(user)
    }

    pub(super) fn quiet_everyone(&mut self) {
        self.voice.speaking.clear();
    }

    /// Call before a voice state is taken over: plays when someone joins or leaves our call.
    pub(super) fn voice_sounds(&mut self, user: &str, channel: Option<&str>, local: bool) {
        let mine = self.session.me.as_ref().is_some_and(|me| me.id == user);
        let ours = self.voice_call.channel();
        if mine {
            let next = channel.filter(|_| local);
            if next != ours && (local || channel.is_some()) {
                self.voice.speaking.clear();
                if next.is_some() || ours.is_some() {
                    sounds::play(if next.is_some() { Sound::Join } else { Sound::Leave });
                }
            }
            return;
        }
        let Some(ours) = ours else { return };
        let before = self.voice_call.participant(user).is_some_and(|p| p.channel == ours);
        let after = channel == Some(ours);
        if before != after {
            self.voice.speaking.remove(user);
            sounds::play(if after { Sound::Join } else { Sound::Leave });
        }
    }

    /// The desktop knows the push-to-talk key once, whichever account is shown.
    pub(super) fn take_talk_key(&mut self, from: &mut State) {
        self.voice.talk_key = from.voice.talk_key.take();
    }

    pub(super) fn voice_tick(&mut self, tx: &mut Tx) -> bool {
        if self.is_behind() {
            return false;
        }
        self.sync_talk_key();
        self.ask_statuses();
        let changed = self.video_tick(tx);
        self.sync_ring();
        if self.voice.test.is_none() {
            return changed;
        }
        if self.overlays.pages.is_empty() {
            self.voice.test = None;
            return true;
        }
        tx.wake_after(std::time::Duration::from_millis(50));
        true
    }

    /// Registers the push-to-talk key with the desktop while it is wanted.
    fn sync_talk_key(&mut self) {
        let Some(app) = notify::tray::APP.get() else { return };
        let cfg = crate::config::get();
        let wanted = (cfg.talk == Talk::Key).then_some(cfg.push_to_talk_key.as_str());
        if self.voice.talk_key.as_ref().map(|(key, _)| key.as_str()) == wanted {
            return;
        }
        if let Some((_, Ok(id))) = self.voice.talk_key.take() {
            let _ = app.unregister_shortcut(id);
            voice_settings::hold_to_talk(false);
        }
        self.voice.talk_key = wanted.map(|key| {
            let registered = key.parse::<rune::Shortcut>().and_then(|shortcut| {
                app.register_hold_shortcut_named(shortcut, "push-to-talk", tr("Push to talk"), |_: &mut State, event, _| {
                    voice_settings::hold_to_talk(event.phase == rune::ShortcutPhase::Pressed);
                })
            });
            (key.to_owned(), registered.map_err(|e| e.to_string()))
        });
    }

    pub(super) fn volume_of(&self, user: &str) -> f32 {
        self.local.volumes.get(user).copied().unwrap_or(1.0)
    }

    /// 1.0 is as loud as they are; 0.0 mutes them for us only.
    fn set_volume_of(&mut self, user: &str, volume: f32) {
        if volume == 1.0 {
            self.local.volumes.remove(user);
        } else {
            self.local.volumes.insert(user.to_owned(), volume);
        }
        self.share_volumes();
    }

    /// Gives the audio thread the volumes of the account that is logged in.
    pub(super) fn share_volumes(&self) {
        if self.is_behind() {
            return;
        }
        voice_settings::set_people(self.local.volumes.iter().filter_map(|(id, v)| Some((id.parse().ok()?, v.clamp(0.0, 2.0)))).collect());
    }

    pub(super) fn voice_user_items(&self, user: &User, items: &mut Vec<MenuItem>) {
        if !self.voice_call.in_voice(&user.id) || self.session.me.as_ref().is_some_and(|me| me.id == user.id) {
            return;
        }
        let now = self.volume_of(&user.id);
        let choices = [2.0, 1.5, 1.25, 1.0, 0.75, 0.5, 0.25].map(|volume: f32| {
            let id = user.id.clone();
            let mark = if volume == now { "✓ " } else { "" };
            MenuItem::new(format!("{mark}{:.0}%", volume * 100.0), move |s, _| s.set_volume_of(&id, volume))
        });
        items.push(MenuItem::Separator);
        items.push(MenuItem::sub(tf!("Volume: {percent}%", percent = format!("{:.0}", now * 100.0)), choices.into()));
        let (id, muted) = (user.id.clone(), now == 0.0);
        let label = if muted { tr("Unmute for me") } else { tr("Mute for me") };
        items.push(MenuItem::new(label, move |s, _| s.set_volume_of(&id, if muted { 1.0 } else { 0.0 })));
    }

    /// Someone in a call, who may be known by id only.
    pub(super) fn voice_user(&self, id: &str) -> User {
        let members = self.guilds.all_members().filter_map(|item| match item {
            MemberItem::Member { user, .. } => Some(user),
            MemberItem::Group { .. } => None,
        });
        let recipients = self.location.dms.iter().flat_map(|c| &c.recipients);
        self.session.me.iter().chain(members).chain(recipients).find(|u| u.id == id).cloned().unwrap_or_else(|| User {
            id: id.to_owned(),
            username: voice_display_name(self, id),
            ..Default::default()
        })
    }

    pub(super) fn open_voice_settings(&mut self) {
        if let Some(app) = notify::tray::APP.get().cloned() {
            std::thread::spawn(move || {
                let devices = crate::worker::list_devices();
                app.update(move |s: &mut State, _| s.voice.devices = Some(devices));
            });
        }
        self.open_page(tr("Voice and audio"), page);
    }

    fn toggle_microphone_test(&mut self) {
        if self.voice.test.take().is_some() {
            return;
        }
        self.voice.test = Some(MicrophoneTest::start(|error| {
            if let Some(app) = notify::tray::APP.get() {
                app.update(move |s: &mut State, _| {
                    s.voice.test = None;
                    s.overlays.notice = Some(tf!("Could not use the microphone: {error}", error = error));
                });
            }
        }));
    }

    fn ask_talk_key(&mut self, tx: &mut Tx) {
        let now = crate::config::get().push_to_talk_key.clone();
        let fields = vec![Field::text("key", tr("Key, like F8 or ctrl+shift+t"), &now)];
        self.open_dialog(Dialog::new(tr("Push-to-talk key"), tr("Save"), fields, |s, v, _| {
            let key = v.text("key").trim().to_owned();
            if key.parse::<rune::Shortcut>().is_err() {
                return s.dialog_error(tr("That isn't a key or a combination of keys."));
            }
            tweak(s, |c| c.push_to_talk_key = key);
            s.close_dialog();
        }), tx);
    }
}

fn switch(key: &str, label: &str, on: bool, p: &Pal, flip: fn(&mut Config)) -> El {
    segment(key, if on { tr("On") } else { tr("Off") }, on, p, move |s| tweak(s, flip)).label(label.to_owned())
}

fn percent(volume: f32) -> String {
    format!("{:.0}%", volume * 100.0)
}

fn step(volume: &mut f32, by: f32) {
    *volume = ((*volume + by) * 10.0).round() / 10.0;
}

fn device_row(key: &'static str, label: &str, chosen: &str, devices: Option<&Devices>, p: &Pal, set: fn(&mut Config, String)) -> El {
    let choice = |id: &str, name: &str| {
        let (picked, target) = (id == chosen, id.to_owned());
        el().key(format!("{key}-{id}"))
            .role("radio")
            .label(name.to_owned())
            .checked(picked)
            .w_full()
            .min_h(sc(32.0))
            .px(sc(10.0))
            .center_y()
            .radius(sc(4.0))
            .fill(if picked { p.selected } else { Color::TRANSPARENT })
            .hover(p.hover)
            .child(text(name.to_owned()).font(style(14.0, 500.0)).color(if picked { p.text } else { p.body }).w_full().max_lines(1))
            .on_press(move |s: &mut State| tweak(s, |c| set(c, target.clone())))
    };
    let mut list = col().w_full().gap(sc(2.0)).child(choice("", tr("System default")));
    let known = devices.map_or(&[][..], |d| d);
    // What a speaker plays can be recorded too, but isn't a microphone.
    for (id, name) in known.iter().filter(|(id, _)| !id.ends_with(".monitor")) {
        list = list.child(choice(id, name));
    }
    if devices.is_none() {
        list = list.child(text(tr("Looking for devices…")).font(style(13.0, 400.0)).color(p.muted).px(sc(10.0)));
    } else if !chosen.is_empty() && !known.iter().any(|(id, _)| id == chosen) {
        list = list.child(text(tr("The chosen device isn't connected, so the default is used.")).font(style(13.0, 400.0)).color(p.danger).px(sc(10.0)).wrap());
    }
    col().w_full().py(sc(12.0)).gap(sc(6.0)).child(text(label.to_owned()).font(style(16.0, 600.0)).color(p.text)).child(list)
}

/// The microphone's level, with a line where speech starts being sent.
fn meter(cfg: &Config, p: &Pal) -> El {
    const WIDTH: f32 = 240.0;
    let at = |db: f32| ((db + 80.0) / 80.0).clamp(0.0, 1.0) * WIDTH;
    let level = dsp::to_db(voice_settings::input_level());
    let sent = cfg.talk != Talk::Voice || level >= cfg.voice_threshold_db;
    let bar = el()
        .key("voice-meter")
        .role("img")
        .label(tr("Microphone level"))
        .size(sc(WIDTH), sc(10.0))
        .radius(sc(5.0))
        .fill(p.input)
        .child(el().size(sc(at(level)), sc(10.0)).radius(sc(5.0)).fill(if sent { p.green } else { p.muted }));
    if cfg.talk == Talk::Voice {
        bar.child(el().pin(Some(sc(at(cfg.voice_threshold_db))), Some(0.0), None, None).size(sc(2.0), sc(10.0)).fill(p.text))
    } else {
        bar
    }
}

fn page(s: &State, p: &Pal) -> El {
    let cfg = crate::config::get();
    let line = || divider(p.edge);
    let talk = |key: &'static str, label: &str, mode: Talk| segment(key, label, cfg.talk == mode, p, move |s| tweak(s, |c| c.talk = mode));
    let testing = s.voice.test.is_some();
    let mut out = col()
        .w_full()
        .child(device_row("mic", tr("Microphone"), &cfg.input_device, s.voice.devices.as_ref().map(|d| &d.0), p, |c, id| c.input_device = id))
        .child(line())
        .child(device_row("speaker", tr("Speaker"), &cfg.output_device, s.voice.devices.as_ref().map(|d| &d.1), p, |c, id| c.output_device = id))
        .child(line())
        .child(video::camera_settings(s, p))
        .child(line())
        .child(setting_row(tr("Microphone volume"), tr("How loud you are for others."), p, stepper("mic-volume", percent(cfg.input_volume), p,
            |s| tweak(s, |c| step(&mut c.input_volume, -0.1)), |s| tweak(s, |c| step(&mut c.input_volume, 0.1)))))
        .child(line())
        .child(setting_row(tr("Speaker volume"), tr("Calls and sounds."), p, stepper("speaker-volume", percent(cfg.output_volume), p,
            |s| tweak(s, |c| step(&mut c.output_volume, -0.1)), |s| tweak(s, |c| step(&mut c.output_volume, 0.1)))))
        .child(line())
        .child(setting_row(tr("Test microphone"), tr("Only shows how loud you are; nothing is sent or recorded."), p, row().gap(sc(12.0)).center_y()
            .children(testing.then(|| meter(&cfg, p)))
            .child(segment("mic-test", if testing { tr("Stop") } else { tr("Test") }, testing, p, State::toggle_microphone_test))))
        .child(line())
        .child(setting_row(tr("Send my voice"), tr("When the microphone is on in a call."), p, row().gap(sc(6.0))
            .child(talk("talk-voice", tr("When I speak"), Talk::Voice))
            .child(talk("talk-key", tr("Push to talk"), Talk::Key))
            .child(talk("talk-always", tr("Always"), Talk::Always))));
    match cfg.talk {
        Talk::Voice => {
            out = out.child(line()).child(setting_row(tr("Sensitivity"), tr("Sound quieter than this isn't sent."), p, stepper("threshold", format!("{:.0} dB", cfg.voice_threshold_db), p,
                |s| tweak(s, |c| c.voice_threshold_db -= 5.0), |s| tweak(s, |c| c.voice_threshold_db += 5.0))));
        }
        Talk::Key => {
            let hint = match &s.voice.talk_key {
                Some((_, Err(error))) => tf!("The desktop refused this key: {error}", error = error),
                _ => tr("Hold it to talk, in other windows too.").to_owned(),
            };
            out = out.child(line()).child(setting_row(tr("Push-to-talk key"), &hint, p, dialog::button("talk-key-change", &cfg.push_to_talk_key, dialog::Tone::Plain, p, State::ask_talk_key)));
        }
        Talk::Always => {}
    }
    let mut toggles: Vec<(&str, &str, &str, bool, fn(&mut Config))> = vec![
        ("noise-suppression", tr("Noise suppression"), tr("Removes fans, traffic and typing."), cfg.noise_suppression, |c| c.noise_suppression = !c.noise_suppression),
        ("echo-cancellation", tr("Echo cancellation"), tr("Keeps your speakers out of your microphone."), cfg.echo_cancellation, |c| c.echo_cancellation = !c.echo_cancellation),
        ("automatic-gain", tr("Automatic gain"), tr("Evens out how loud you are."), cfg.automatic_gain, |c| c.automatic_gain = !c.automatic_gain),
    ];
    let on = &cfg.sounds;
    toggles.extend([
        ("sound-message", tr("Message sound"), tr("With each alert for a new message."), on.message, (|c| c.sounds.message = !c.sounds.message) as fn(&mut Config)),
        ("sound-call", tr("Call sound"), tr("While someone calls you, or you call them."), on.call, |c| c.sounds.call = !c.sounds.call),
        ("sound-mute", tr("Mute sound"), tr("When you mute or unmute."), on.mute, |c| c.sounds.mute = !c.sounds.mute),
        ("sound-deafen", tr("Deafen sound"), tr("When you deafen or undeafen."), on.deafen, |c| c.sounds.deafen = !c.sounds.deafen),
        ("sound-people", tr("Join and leave sounds"), tr("When someone enters or leaves your call."), on.people, |c| c.sounds.people = !c.sounds.people),
    ]);
    for (key, label, hint, on, flip) in toggles {
        out = out.child(line()).child(setting_row(label, hint, p, switch(key, label, on, p, flip)));
    }
    out
}

pub(super) fn scene_voice_settings(s: &mut State) {
    scene_main(s);
    let named = |list: &[(&str, &str)]| list.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect();
    s.voice.devices = Some((named(&[("a", "Built-in Microphone"), ("b", "USB Headset")]), named(&[("c", "Built-in Speakers"), ("b", "USB Headset")])));
    s.open_page(tr("Voice and audio"), page);
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use super::*;

    fn joined(user: &str, channel: Option<&str>, muted: bool) -> Event {
        Event::VoiceState {
            guild: Some("100".into()),
            channel: channel.map(str::to_owned),
            user: user.into(),
            session: format!("session-{user}"),
            self_mute: muted,
            self_deaf: false,
            self_stream: false,
            local: user == "1",
        }
    }

    #[test]
    fn people_are_marked_while_they_speak_but_never_when_muted() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        s.session.me = Some(demo_user("1", "Ann"));
        s.apply(joined("1", Some("12"), false), &mut tx);
        s.apply(joined("9", Some("12"), false), &mut tx);
        let mut speak = |s: &mut State, on| s.apply(Event::VoiceStatus(VoiceStatus::Speaking("9".into(), on)), &mut tx);
        speak(&mut s, true);
        assert!(s.is_speaking("9") && !s.is_speaking("1"));
        speak(&mut s, false);
        assert!(!s.is_speaking("9"));
        speak(&mut s, true);
        let mut tx = Tx::default();
        s.apply(joined("9", Some("12"), true), &mut tx);
        assert!(!s.is_speaking("9"), "muted");
        s.apply(joined("9", None, false), &mut tx);
        s.apply(joined("9", Some("12"), false), &mut tx);
        assert!(!s.is_speaking("9"), "a mark doesn't outlive leaving");
        assert_eq!(s.voice_call.status(), None, "speaking isn't a connection state");
    }

    #[test]
    fn volumes_are_kept_for_others_in_a_call_only() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        s.session.me = Some(demo_user("1", "Ann"));
        let bob = demo_user("9", "Bob");
        let labels = |s: &State, u: &User| {
            let mut items = Vec::new();
            s.voice_user_items(u, &mut items);
            items.iter().map(|i| i.label().to_owned()).collect::<Vec<_>>()
        };
        assert!(labels(&s, &bob).is_empty(), "not in a call");
        s.apply(joined("1", Some("12"), false), &mut tx);
        s.apply(joined("9", Some("12"), false), &mut tx);
        assert!(labels(&s, &demo_user("1", "Ann")).is_empty(), "not for ourselves");
        assert_eq!(labels(&s, &bob), ["", "Volume: 100%", "Mute for me"]);
        s.set_volume_of("9", 0.0);
        assert_eq!(labels(&s, &bob), ["", "Volume: 0%", "Unmute for me"]);
        s.set_volume_of("9", 1.0);
        assert!(s.local.volumes.is_empty());
    }
}
