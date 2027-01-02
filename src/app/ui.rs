use super::*;

pub(super) fn initials(name: &str) -> String {
    name.split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase()
}

fn name_hash(id: &str) -> usize {
    id.bytes()
        .fold(7usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize))
}

/// Discord's own palette (dark and light).
#[derive(Clone)]
pub struct Pal {
    pub(super) rail: Color,
    pub(super) side: Color,
    pub(super) chat: Color,
    pub(super) panel: Color,
    pub(super) input: Color,
    pub(super) composer: Color,
    pub(super) hover: Color,
    pub(super) selected: Color,
    pub(super) text: Color,
    pub(super) body: Color,
    pub(super) muted: Color,
    pub(super) edge: Color,
    pub(super) blurple: Color,
    pub(super) blurple_hover: Color,
    pub(super) green: Color,
    pub(super) danger: Color,
    pub(super) link: Color,
    pub(super) avatars: [Color; 6],
}

pub(super) fn c(h: &str) -> Color {
    rune::hex(h).unwrap_or(Color::TRANSPARENT)
}

/// Scales a pixel size by the configured `scale`.
pub(super) fn sc(x: f32) -> f32 {
    x * crate::config::get().scale
}

pub(super) fn style(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(sc(size), weight)
}

pub(super) fn body_style() -> TextStyle {
    let cfg = crate::config::get();
    let size = cfg.font_size * cfg.scale;
    let mut s = TextStyle::new(size, 400.0);
    s.line_height = size * 1.375;
    s
}

/// A round avatar with initials, coloured by the user's id.
/// `url`'s picture is fetched once the avatar comes into view; until then its initials show.
pub(super) fn avatar(s: &State, name: &str, id: &str, size: f32, url: Option<String>, p: &Pal) -> El {
    let face = face(name, id, size, url.as_ref().and_then(|url| s.assets.images.get(url)), p);
    match url {
        // Keyed by address, so a new picture reports coming into view too.
        Some(url) => composing::emoji::wanting(face.key(format!("avatar-{url}")), url),
        None => face,
    }
}

/// An avatar's picture, or the initials in its place.
pub(super) fn face(name: &str, id: &str, size: f32, picture: Option<&Image>, p: &Pal) -> El {
    let size = sc(size);
    let round = el().size(size, size).radius(size / 2.0);
    match picture {
        Some(img) => round.fill(p.hover).pixels_fit(img.pixels(), SurfaceFit::Fill),
        None => round.center().fill(p.avatars[name_hash(id) % 6]).child(
            text(initials(name))
                .font(style(size * 0.4, 600.0))
                .color(Color::WHITE),
        ),
    }
}

pub(super) fn divider(c: Color) -> El {
    el().w_full().h(sc(1.0)).fill(c)
}

pub(super) fn divider_v(c: Color) -> El {
    el().w(sc(1.0)).h_full().fill(c)
}

/// A picker's category jumps, `per_line` to a line. Every jump takes an equal share of the
/// width, and a short last line is padded, so the bar fits any panel width and jumps line up.
pub(super) fn jump_bar(key: &str, jumps: impl IntoIterator<Item = El>, per_line: usize, gap: f32) -> El {
    let mut jumps = jumps.into_iter().map(|jump| jump.w(sc(0.0)).grow(1.0)).peekable();
    let mut bar = col().key(key).w_full().gap(sc(gap));
    while jumps.peek().is_some() {
        let line: Vec<El> = jumps.by_ref().take(per_line).collect();
        let pad = per_line - line.len();
        bar = bar.child(row().w_full().gap(sc(gap)).children(line).children((0..pad).map(|_| el().w(sc(0.0)).grow(1.0))));
    }
    bar
}

pub(super) fn field_label(label: &str, p: &Pal) -> El {
    text(label.to_uppercase())
        .font(style(12.0, 700.0))
        .color(p.muted)
}

pub(super) fn boxed(e: El, p: &Pal) -> El {
    e.w_full()
        .h(sc(42.0))
        .padding(sc(12.0))
        .radius(control_radius())
        .fill(p.input)
}

pub(super) fn labelled(label: &str, p: &Pal, e: El) -> El {
    col()
        .w_full()
        .gap(sc(8.0))
        .child(field_label(label, p))
        .child(e)
}

pub(super) fn primary_button(
    key: &str,
    label: &str,
    disabled: bool,
    p: &Pal,
    on: impl Fn(&mut State) + 'static,
) -> El {
    let fill = if disabled {
        p.blurple.alpha(0.5)
    } else {
        p.blurple
    };
    el().key(key.to_owned())
        .role("button")
        .disabled(disabled)
        .w_full()
        .h(sc(44.0))
        .center()
        .radius(control_radius())
        .fill(fill)
        .hover(if disabled { fill } else { p.blurple_hover })
        .child(
            text(label.to_owned())
                .font(style(16.0, 500.0))
                .color(Color::WHITE),
        )
        .on_press(on)
}

pub(super) fn link_button(key: &str, label: &str, p: &Pal, on: impl Fn(&mut State) + 'static) -> El {
    el().key(key.to_owned())
        .role("button")
        .h(sc(28.0))
        .center()
        .radius(control_radius())
        .child(
            text(label.to_owned())
                .font(style(14.0, 500.0))
                .color(p.link),
        )
        .on_press(on)
}

/// An icon over why nothing is listed, what will be here, and what to do about it.
pub(super) fn empty_state(icon: &'static rune::Icon, title: &str, hint: Option<&str>, action: Option<El>, p: &Pal) -> El {
    let line = |words: &str, size, weight, color| {
        text(words.to_owned()).font(style(size, weight)).color(color).w_full().align(rune::Align::Center).wrap()
    };
    col()
        .w_full()
        .items_center()
        .gap(sc(8.0))
        .px(sc(24.0))
        .py(sc(48.0))
        .child(rune::icon(icon, sc(40.0)).color(p.muted))
        .child(line(title, 16.0, 600.0, p.text))
        .children(hint.map(|hint| line(hint, 13.0, 400.0, p.muted)))
        .children(action)
}

pub(super) fn control_radius() -> f32 {
    sc(crate::config::get().radius)
}
