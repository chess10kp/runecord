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
    /// The accent, where it is the colour of words.
    pub(super) accent_text: Color,
    /// What controls are outlined with in high contrast.
    pub(super) outline: Option<Color>,
}

pub(super) fn c(h: &str) -> Color {
    rune::hex(h).unwrap_or(Color::TRANSPARENT)
}

/// The narrowest layout everything fits in, before scale.
const LEAST_WIDTH: f32 = 360.0;

thread_local! {
    /// How far the interface can grow in the window last drawn.
    static ROOM: std::cell::Cell<f32> = const { std::cell::Cell::new(f32::INFINITY) };
}

/// Takes in how wide the window is, in pixels.
pub(super) fn note_width(width: f32) {
    ROOM.set((width / LEAST_WIDTH).max(1.0));
}

/// A configured scale, held where growing further would cut things off.
pub(super) fn fit_scale(scale: f32) -> f32 {
    scale.min(ROOM.get())
}

/// Scales a pixel size by the configured `scale`.
pub(super) fn sc(x: f32) -> f32 {
    x * fit_scale(crate::config::get().scale)
}

pub(super) fn style(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(sc(size), weight)
}

pub(super) fn body_style() -> TextStyle {
    let cfg = crate::config::get();
    let size = sc(cfg.font_size);
    let mut s = TextStyle::new(size, 400.0);
    s.line_height = size * 1.375;
    s
}

/// A round avatar with initials, coloured by the user's id.
/// `url`'s picture is fetched once the avatar comes into view; until then its initials show.
pub(super) fn avatar(s: &State, name: &str, id: &str, size: f32, url: Option<String>, p: &Pal) -> El {
    let size = sc(size);
    let round = el().size(size, size).radius(size / 2.0);
    let face = match url.as_ref().and_then(|url| s.assets.images.get(url)) {
        Some(img) => round.fill(p.hover).pixels_fit(img.pixels(), SurfaceFit::Fill),
        None => round.center().fill(p.avatars[name_hash(id) % 6]).child(
            text(initials(name))
                .font(TextStyle::new(size * 0.4, 600.0))
                .color(Color::WHITE),
        ),
    };
    match url {
        // Keyed by address, so a new picture reports coming into view too.
        Some(url) => composing::emoji::wanting(face.key(format!("avatar-{url}")), url),
        None => face,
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
    outlined(e.w_full().h(sc(42.0)).padding(sc(12.0)).radius(control_radius()).fill(p.input), p)
}

/// Draws the edge of a control in high contrast, where its fill alone doesn't tell it apart.
pub(super) fn outlined(e: El, p: &Pal) -> El {
    match p.outline {
        Some(color) => e.outline(1.0, -1.0, color),
        None => e,
    }
}

/// The focus ring for what fills its own edge with the ring's colour or a picture: outside it.
pub(super) fn ring_outside(e: El, p: &Pal) -> El {
    e.focus_ring(sc(2.0), sc(2.0), p.text)
}

/// The focus ring inside an element, for items of menus and lists, which get none by default.
pub(super) fn ring_inside(e: El, p: &Pal) -> El {
    e.focus_ring(sc(2.0), -sc(2.0), p.text)
}

/// Puts a control within reach of the keyboard, while a press leaves typing in the message box.
pub(super) fn keyed(e: El) -> El {
    e.focusable(true).keyboard_focus_only()
}

/// Makes the focusable things in `list` one stop for Tab, with the arrow keys going through them.
pub(super) fn arrow_list(list: El) -> El {
    list.focus_group().focus_group_axis(rune::FocusGroupAxis::Vertical).focus_group_wrap(false)
}

/// Takes the controls inside `e` out of the Tab order, `e` itself stays.
pub(super) fn skip_inside(mut e: El) -> El {
    let inner = std::mem::take(&mut e.children);
    e.children = inner.into_iter().map(|child| skip_inside(if child.cold.focus.enabled { child.tab_index(-1) } else { child })).collect();
    e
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
    outlined(el(), p)
        .key(key.to_owned())
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .disabled(disabled)
        .w_full()
        .min_h(sc(44.0))
        .center()
        .radius(control_radius())
        .fill(fill)
        .hover(if disabled { fill } else { p.blurple_hover })
        .child(
            text(label.to_owned())
                .font(style(16.0, 500.0))
                .color(Color::WHITE)
                .wrap(),
        )
        .on_press(on)
}

pub(super) fn link_button(key: &str, label: &str, p: &Pal, on: impl Fn(&mut State) + 'static) -> El {
    el().key(key.to_owned())
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .max_w_full()
        .px(sc(6.0))
        .min_h(sc(28.0))
        .center()
        .radius(control_radius())
        .child(
            text(label.to_owned())
                .font(style(14.0, 500.0))
                .color(p.link)
                .wrap(),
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

thread_local! {
    /// Whether things move less than they could, as of the last time the window was drawn.
    static STILL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Takes in what the system asks for; the configuration may say otherwise.
pub(super) fn note_motion(system: bool) -> bool {
    let still = crate::config::get().reduce_motion.or_system(system);
    STILL.set(still);
    still
}

/// Whether motion is reduced.
pub(super) fn still() -> bool {
    STILL.get()
}

/// How long something that moves for `seconds` takes: no time while motion is reduced.
pub(super) fn motion(seconds: f32) -> f32 {
    if still() { 0.0 } else { seconds }
}
