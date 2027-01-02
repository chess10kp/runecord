use crate::app::*;

impl State {
    /// Fetches `url` once; Ctrl+R lets a failed one be asked for again.
    pub(in crate::app) fn want_image(&mut self, url: String) {
        if self.assets.images.request(&url) {
            self.cmd(Cmd::FetchImage { url });
        }
    }

    /// Asks the worker for every avatar, attachment, reaction and inline emoji image on screen.
    /// Rows report coming into view only once, so this runs again when their contents may have
    /// changed.
    pub fn request_images(&mut self) {
        if self.is_behind() {
            return;
        }
        let mut urls: Vec<String> = self.assets.images.visible().map(str::to_owned).collect();
        urls.extend(
            self.guilds
                .visible()
                .filter_map(Guild::icon_url),
        );
        for m in self.visible_history() {
                urls.extend(self.avatar_url_here(&m.author));
                Self::content_urls(m, &mut urls);
                urls.extend(
                    m.attachments
                        .iter()
                        .filter(|a| a.has_still())
                        .map(|a| a.still_url()),
                );
                urls.extend(m.reactions.iter().filter_map(|r| r.emoji.image_url()));
                urls.extend(
                    markdown::inline_emojis(&m.content)
                        .iter()
                        .filter_map(|e| e.image_url()),
                );
                for e in &m.embeds {
                    urls.extend(e.image_preview_url());
                    urls.extend(if e.video.is_some() {
                        e.poster_url()
                    } else {
                        e.thumb_preview_url()
                    });
                }
        }
        if let Some(user) = self.people.profile() {
            urls.extend(user.avatar_url());
            urls.extend(user.banner_url());
        }
        urls.extend(self.picker_sticker_urls());
        urls.extend(self.overlay_pictures());
        self.request_invites();
        self.follow_hosts();
        self.request_gifts();
        self.assets.images.trim(&urls);
        for url in urls {
            self.want_image(url);
        }
    }

    /// The messages on screen changed. Returns whether the view shows it.
    pub(in crate::app) fn note_visible(&mut self, messages: HashSet<String>, divider: bool) -> bool {
        self.timeline.visible_messages = messages;
        let mut changed = std::mem::replace(&mut self.reading.divider_visible, divider) != divider;
        changed |= self.assets.players.keep_visible(&self.timeline.visible_messages);
        self.request_images();
        changed
    }

    pub(in crate::app) fn receive_image(&mut self, url: String, bytes: Option<Arc<[u8]>>) {
        if self.take_lottie(&url, bytes.as_deref()) || self.take_original(&url, bytes.as_ref()) {
            return;
        }
        if let (Some(bytes), Some(cache)) = (bytes, &self.assets.cache) {
            let size = match url.strip_prefix("https://cdn.discordapp.com/") {
                Some(path)
                    if path.starts_with("avatars/") || path.starts_with("icons/") =>
                {
                    64.0
                }
                Some(path) if path.starts_with("emojis/") => 32.0,
                None if crate::spotify::is_art(&url) => 96.0,
                _ => 400.0,
            };
            if is_gif_media_url(&url) {
                let frame_count = gif_frame_count(&bytes);
                if frame_count.is_some_and(|n| (2..=MAX_ANIMATED_GIF_FRAMES).contains(&n)) {
                    let fallback = cache.load_scaled_with_limits(
                        bytes.clone(),
                        size,
                        2.0,
                        GIF_DECODE_LIMITS.with_first_frame_only(true),
                    );
                    let animated =
                        cache.load_scaled_with_limits(bytes, size, 2.0, GIF_DECODE_LIMITS);
                    self.assets.images.insert_animated(url, animated, fallback);
                } else {
                    // Reject malformed, single-frame, and pathological frame counts as
                    // animations, but still ask Rune for a bounded first-frame decode.
                    let static_image = cache.load_scaled_with_limits(
                        bytes,
                        size,
                        2.0,
                        GIF_DECODE_LIMITS.with_first_frame_only(true),
                    );
                    self.assets.images.insert(url, static_image);
                }
            } else {
                self.assets.images.insert(url, cache.load_scaled(bytes, size, 2.0));
            }
        }
    }
}

pub(in crate::app) fn is_gif_media_url(url: &str) -> bool {
    url.split(['?', '#'])
        .next()
        .unwrap_or(url)
        .rsplit('/')
        .next()
        .unwrap_or(url)
        .to_ascii_lowercase()
        .ends_with(".gif")
        || url.split('?').nth(1).is_some_and(|query| {
            query
                .split('&')
                .any(|pair| pair.eq_ignore_ascii_case("format=gif"))
        })
}

/// Count GIF image descriptors without decoding them. This bounds animation work before handing
/// the bytes to Rune; malformed files and animations over the cap use Rune's static first-frame
/// path instead.
pub(in crate::app) fn gif_frame_count(bytes: &[u8]) -> Option<usize> {
    if bytes.len() < 13 || !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return None;
    }
    let packed = bytes[10];
    let mut pos = 13usize;
    if packed & 0x80 != 0 {
        pos = pos.checked_add(3usize.checked_shl(u32::from((packed & 0x07) + 1))?)?;
        if pos > bytes.len() {
            return None;
        }
    }
    let mut frames = 0usize;
    while pos < bytes.len() {
        match bytes[pos] {
            0x3b => return Some(frames),
            0x21 => {
                pos = pos.checked_add(2)?; // extension introducer and label
                pos = skip_gif_sub_blocks(bytes, pos)?;
            }
            0x2c => {
                let descriptor_end = pos.checked_add(10)?;
                let descriptor = bytes.get(pos..descriptor_end)?;
                let image_packed = descriptor[9];
                pos = descriptor_end;
                if image_packed & 0x80 != 0 {
                    pos =
                        pos.checked_add(3usize.checked_shl(u32::from((image_packed & 0x07) + 1))?)?;
                    if pos > bytes.len() {
                        return None;
                    }
                }
                pos = pos.checked_add(1)?; // LZW minimum code size
                if pos > bytes.len() {
                    return None;
                }
                pos = skip_gif_sub_blocks(bytes, pos)?;
                frames = frames.saturating_add(1);
                if frames > MAX_ANIMATED_GIF_FRAMES {
                    return Some(frames);
                }
            }
            _ => return None,
        }
    }
    None
}

fn skip_gif_sub_blocks(bytes: &[u8], mut pos: usize) -> Option<usize> {
    loop {
        let len = usize::from(*bytes.get(pos)?);
        pos = pos.checked_add(1)?;
        if len == 0 {
            return Some(pos);
        }
        pos = pos.checked_add(len)?;
        if pos > bytes.len() {
            return None;
        }
    }
}
