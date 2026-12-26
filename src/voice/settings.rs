//! What the audio threads share with the interface. The rest they read from the config.

use std::{
    collections::HashMap,
    sync::{
        LazyLock, RwLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

/// How loud each person is, 1.0 where missing; 0.0 is muted for us only.
static PEOPLE: LazyLock<RwLock<HashMap<u64, f32>>> = LazyLock::new(Default::default);
static TALK_KEY: AtomicBool = AtomicBool::new(false);
static INPUT_LEVEL: AtomicU32 = AtomicU32::new(0);

pub fn set_people(volumes: HashMap<u64, f32>) {
    if let Ok(mut people) = PEOPLE.write() {
        *people = volumes;
    }
}

pub(crate) fn volume_of(user: u64) -> f32 {
    PEOPLE.read().map_or(1.0, |people| people.get(&user).copied().unwrap_or(1.0))
}

/// The push-to-talk key went down or up.
pub fn hold_to_talk(down: bool) {
    TALK_KEY.store(down, Ordering::Relaxed);
}

pub(crate) fn talk_key_held() -> bool {
    TALK_KEY.load(Ordering::Relaxed)
}

/// Loudness of the microphone after cleaning, from 0 to 1.
pub fn input_level() -> f32 {
    f32::from_bits(INPUT_LEVEL.load(Ordering::Relaxed))
}

pub(crate) fn set_input_level(level: f32) {
    INPUT_LEVEL.store(level.to_bits(), Ordering::Relaxed);
}
