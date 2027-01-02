//! Rune application wiring and shared interface.

mod access;
mod account;
mod admin;
mod calls;
mod components;
mod composing;
mod content;
mod dialog;
mod directory;
mod game_overlay;
mod guild;
mod guilds;
mod icons;
mod images;
mod inbox;
mod media;
mod mfa;
mod menu;
mod message_toolbar;
mod navigation;
pub mod notify;
pub mod people;
mod login;
mod pins;
mod players;
mod reactions;
mod reading;
mod local;
mod rest;
mod search;
mod servers;
mod settings_proto;
mod shortcuts;
mod slash;
mod theme;
mod threads;
mod typing;
#[path = "app/history.rs"]
pub mod timeline_history;
mod timeline_rows;
mod unread;
mod video;
mod voice;
mod voice_call;
mod events;
mod message_content;
mod playback;
mod resize;
mod scenes;
mod settings;
mod shell;
mod state;
mod timeline;
mod ui;

#[cfg(test)]
mod tests;

use account::session::login_view;
use composing::attachments::{attachment_size, composer_attachments};
use composing::picker::{PickerOrigin, emoji_markup};
use composing::send::{COMPOSER_MAX_LINES, composer_tools};
use images::loading::is_gif_media_url;
use message_content::*;
use navigation::rail::rail_view;
use navigation::sidebar::{voice_display_name, sidebar_view};
use notify::alerts::{notification_preview, notification_banner};
use people::card::profile_view;
use people::members::{status_color, members_view};
use pins::panel::pins_panel;
use playback::{embed_media, playback_failed, video_player};
use search::card::{covered_words, message_card, message_picture, message_words, plain_text, shorten, wanted_picture};
use search::panel::{channel_label, search_panel};
use settings::*;
use shortcuts::matching::{starts_with_lower, contains_lower, match_rank};
use threads::posts::{archived_threads_panel, thread_author, forum_view};
use timeline::{pin_action_available, ephemeral_footer, messages_view};
use ui::*;
use scenes::*;
use shell::{alerts_view, responsive_layout};

#[cfg(test)]
use images::loading::gif_frame_count;
#[cfg(test)]
use shell::ResponsiveLayout;

pub use shell::view;
pub use state::*;
pub use ui::Pal;

use crate::auth;
use crate::config::{Config, Mode, NotificationMode};
use theme::pal;
use crate::folders::{self, GuildFolder, RailItem};
use crate::guild::{GuildInfo, GuildUpdate, perm};
use crate::history::{self, Trail, Visit};
use crate::markdown;
use crate::model::{
    Channel, Embed, EmbedMedia, Emoji, Guild, MAX_GROUP_DM_RECIPIENTS, MemberItem,
    Message, Reaction, ReadState, Relationship, ThreadMetadata, User, fit_box, sidebar_order,
    snowflake_cmp,
};
use crate::slash::{IndexSource, parse_index};
use crate::i18n::{self, tf, tr};
use crate::worker::{self, Cmd, Event, FileRequest, FileSource, Handle, UploadFile, VoiceStatus};
pub use rest::{Failure, Request};
pub use shortcuts::palette::{Switcher, Target};
use rune::TextStyle;
use rune::{
    AppSpec, ClipboardContent, Color, Cx, El, FileDialogOptions, Image,
    ImageCache, ImageLimits, InlineImage, Key, KeyEvent, Link, Pixels, Player, PlayerState,
    ScrollSpec, SecretInput, Span, SurfaceFit, TextEdit, Tx, Waker, auto_grow, col, el, rich, row,
    secret_input, text, text_input,
};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

pub const DMS: &str = "@dms";
pub const FRIENDS: &str = "@friends";
/// Messages the open channel holds; only the ones near the screen are ever built.
const KEEP: usize = 10_000;
use timeline_history::{BACKGROUND_KEEP, HISTORY_CHANNELS, History};
const MAX_ANIMATED_GIF_FRAMES: usize = 300;
const GIF_DECODE_LIMITS: ImageLimits = ImageLimits::new()
    .with_max_side(2048)
    .with_max_pixels(4_000_000)
    .with_max_alloc(16 * 1024 * 1024)
    .with_max_encoded_bytes(12 * 1024 * 1024)
    .with_stream_animations_over(4 * 1024 * 1024);
/// Messages from one author this close together share a header.
const GROUP_MINUTES: i64 = 7;
/// Seconds live messages wait before they are acknowledged together.
const ACK_DELAY: f64 = 1.0;
/// Seconds a forum's post list is used again before it is fetched anew.
const FORUM_KEEP: f64 = 300.0;

/// How windows start rendering. `CpuFirst::Only` software-paints every frame for good, which
/// made scrolling and channel switches lag in 0.5.6; the default hands over to a hardware GPU.
pub const RENDERER: rune::CpuFirst = rune::CpuFirst::Auto;

pub fn spec() -> AppSpec<State> {
    AppSpec {
        scenes: scenes::SCENES,
        setup: Some(|s: &mut State, waker| {
            // RUNECORD_API / RUNECORD_GATEWAY point the app at a test server (see examples/mock_discord.rs);
            // the keyring is left alone then.
            let api = std::env::var("RUNECORD_API").ok();
            let gateway = std::env::var("RUNECORD_GATEWAY").ok();
            // Headless scene snapshots (--scene/--snap) must never log in to a real account.
            let headless = std::env::args().any(|a| a == "--scene" || a == "--snap");
            i18n::choose(&crate::config::get().language);
            composing::spelling::choose();
            s.session.persist_token = api.is_none() && gateway.is_none() && !headless;
            if !headless {
                s.notify.mode = crate::config::get().notification_mode;
                s.overlays.notice = crate::config::problem();
            }
            s.notify.system_enabled = !headless;
            // Mock runs keep visit history in memory only, like the token.
            if s.session.persist_token
                && let Some(path) = history::path()
            {
                s.navigation = navigation::Navigation::saved_to(Some(path));
            }
            s.assets.cache = Some(ImageCache::new(waker.clone()));
            // Headless scene snapshots show stills and never start playback.
            if !headless {
                // The frame caps are for motion that can wait: a new video picture is drawn at once.
                let picture: Waker = {
                    let waker = waker.clone();
                    Arc::new(move || match notify::tray::APP.get() {
                        Some(app) => app.wake_urgent(),
                        None => waker(),
                    })
                };
                s.assets.players.set_waker(picture.clone());
                worker::picture::on_picture(picture);
            }
            // A closed window isn't polled: its events are taken in through the app's handle.
            let wake: Waker = Arc::new(move || {
                waker();
                if let Some(app) = notify::tray::APP.get()
                    && !app.is_visible()
                {
                    app.update(|s, tx| {
                        let now = tx.clock();
                        s.tick(now, tx);
                    });
                }
            });
            if !headless {
                crate::presence::on_change(wake.clone());
            }
            let api = api.unwrap_or_else(|| crate::api::DEFAULT_BASE.into());
            let gateway = gateway.unwrap_or_else(|| crate::gateway::DEFAULT_URL.into());
            s.start_accounts(std::rc::Rc::new(move || worker::start(wake.clone(), api.clone(), gateway.clone())));
        }),
        poll: Some(|s: &mut State, now, tx: &mut Tx| s.tick(now, tx)),
        ..AppSpec::new("runecord", (1040.0, 680.0), State::default, view)
    }
}
