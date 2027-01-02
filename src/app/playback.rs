use super::*;

impl State {
    /// Thumbnails of the live shares in our voice channel, refetched every minute while live.
    /// Our own comes from the capture itself.
    pub(super) fn refresh_stream_previews(&mut self, now: f64, tx: &mut Tx) {
        let me = self.session.me.as_ref().map(|me| me.id.as_str());
        for stream_key in self.voice_call.previews_due(me, now) {
            self.cmd(Cmd::FetchStreamPreview { stream_key });
        }
        if self.voice_call.previews_pending() {
            tx.wake_after(std::time::Duration::from_secs(60));
        }
    }

    /// Plays or pauses an embedded video (`audio` false) or sound, creating its player on the
    /// first press.
    pub fn toggle_playback(&mut self, url: &str, audio: bool) {
        self.assets.players.toggle_playback(url, audio);
    }

    /// Plays a GIF embed in `message` silently in a loop, or puts its still back. Video needs the
    /// GPU, which a window never gives back, so a GIF doesn't start by itself.
    pub fn toggle_gif(&mut self, message: &str, url: &str) {
        self.assets.players.toggle_gif(message, url);
    }
}

/// The embed's audio player, video or large picture. A thumbnail counts as the picture only when
/// the embed is nothing but media; on cards it is drawn small at the side.
pub(super) fn embed_media(s: &State, message: &str, e: &Embed, p: &Pal) -> Option<El> {
    let link = e.url.as_deref().filter(|u| is_web_url(u));
    if let Some(url) = e.audio.as_ref().and_then(media_source) {
        return Some(audio_player(s, url, link, p));
    }
    if let Some(video) = &e.video {
        let poster = e.poster_url().and_then(|url| s.assets.images.pixels(&url));
        let frame = media_frame(video.width, video.height, poster, p);
        let gif = e.kind.as_deref() == Some("gifv");
        return Some(match media_source(video) {
            Some(url) if gif => gif_player(s, message, url, frame, link, p),
            Some(url) => video_player(s, url, frame, link, p),
            // A provider's own player (YouTube and the like): open its page.
            None => {
                let frame = frame.child(play_badge());
                match link {
                    Some(link) => frame.href(link).label(tr("Open video")),
                    None => frame,
                }
            }
        });
    }
    let (media, url) = match &e.image {
        Some(image) => (image, e.image_preview_url()?),
        None if e.is_bare() => (e.thumbnail.as_ref()?, e.thumb_preview_url()?),
        None => return None,
    };
    let frame = media_frame(media.width, media.height, s.assets.images.pixels(&url), p);
    Some(ring_outside(media::viewable(frame, message, url, tr("Open image")), p))
}

/// The address a video or sound plays from: Discord's media proxy only, like pictures.
fn media_source(media: &EmbedMedia) -> Option<&str> {
    media.proxy_url.as_deref().filter(|url| worker::is_cdn(url))
}

/// A box for embedded media at its aspect ratio: at most 400×300 and never wider than its
/// column, showing `still` once loaded.
fn media_frame(w: Option<u32>, h: Option<u32>, still: Option<Pixels>, p: &Pal) -> El {
    let [w, h] = fit_box(w.unwrap_or(400), h.unwrap_or(225), 400.0, 300.0);
    let frame = el()
        .aspect_fit(w / h)
        .max_w(sc(w))
        .max_h(sc(h))
        .radius(sc(4.0))
        .fill(p.hover);
    match still {
        Some(still) => frame.pixels_fit(&still, SurfaceFit::Fit),
        None => frame,
    }
}

fn play_badge() -> El {
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .child(
            el().size(sc(48.0), sc(48.0))
                .radius(sc(24.0))
                .center()
                .fill(Color::BLACK.alpha(0.6))
                .child(text("▶").font(style(20.0, 700.0)).color(Color::WHITE)),
        )
}

fn video_surface(player: &Player) -> El {
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .video(player, SurfaceFit::Fit)
}

/// A clip this machine can't play (a missing GStreamer plugin, say) links out instead.
pub(super) fn playback_failed(player: Option<&Player>, link: &str, p: &Pal) -> Option<El> {
    matches!(player?.state(), PlayerState::Failed(_)).then(|| {
        text(tr("Couldn't play this here. Open in browser"))
            .font(style(13.0, 500.0))
            .color(p.link)
            .href(link)
    })
}

/// A video that plays in place: its still until pressed.
pub(super) fn video_player(s: &State, url: &str, frame: El, link: Option<&str>, p: &Pal) -> El {
    let player = s.assets.players.get(url);
    if let Some(failed) = playback_failed(player, link.unwrap_or(url), p) {
        return failed;
    }
    let playing = player.is_some_and(Player::is_playing);
    let mut frame = frame;
    if let Some(player) = player {
        frame = frame.child(video_surface(player));
    }
    if !playing {
        frame = frame.child(play_badge());
    }
    let url = url.to_owned();
    ring_outside(keyed(frame), p)
        .role("button")
        .label(if playing { tr("Pause video") } else { tr("Play video") })
        .on_press(move |s: &mut State| s.toggle_playback(&url, false))
}

/// A GIF Discord serves as a video: its still until pressed, then a silent loop.
fn gif_player(s: &State, message: &str, url: &str, frame: El, link: Option<&str>, p: &Pal) -> El {
    let player = s.assets.players.get(url);
    if let Some(failed) = playback_failed(player, link.unwrap_or(url), p) {
        return failed;
    }
    let frame = match player {
        Some(player) => frame.child(video_surface(player)),
        None => frame.child(gif_badge()),
    };
    let (message, url) = (message.to_owned(), url.to_owned());
    ring_outside(keyed(frame), p)
        .role("button")
        .label(if player.is_some() { tr("Stop GIF") } else { tr("Play GIF") })
        .on_press(move |s: &mut State| s.toggle_gif(&message, &url))
}

fn gif_badge() -> El {
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .child(
            el().h(sc(40.0))
                .px(sc(14.0))
                .radius(sc(20.0))
                .center()
                .fill(Color::BLACK.alpha(0.6))
                .child(text("GIF").font(style(15.0, 800.0)).color(Color::WHITE)),
        )
}

/// A sound link: a play button beside its file name.
fn audio_player(s: &State, url: &str, link: Option<&str>, p: &Pal) -> El {
    let player = s.assets.players.get(url);
    if let Some(failed) = playback_failed(player, link.unwrap_or(url), p) {
        return failed;
    }
    let playing = player.is_some_and(Player::is_playing);
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let name = path.rsplit('/').next().unwrap_or(path);
    let label = format!("{} {name}", if playing { tr("Pause") } else { tr("Play") });
    let source = url.to_owned();
    keyed(row())
        .w_full()
        .max_w(sc(400.0))
        .gap(sc(10.0))
        .padding(sc(10.0))
        .center_y()
        .radius(sc(8.0))
        .fill(p.hover)
        .reacts(p.selected)
        .role("button")
        .label(label)
        .on_press(move |s: &mut State| s.toggle_playback(&source, true))
        .child(
            el().size(sc(32.0), sc(32.0))
                .radius(sc(16.0))
                .center()
                .fill(p.blurple)
                .child(
                    text(if playing { "❚❚" } else { "▶" })
                        .font(style(13.0, 700.0))
                        .color(Color::WHITE),
                ),
        )
        .child(
            text(name.to_owned())
                .font(style(14.0, 500.0))
                .color(p.text)
                .grow(1.0),
        )
}
