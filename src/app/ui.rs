use super::*;
use rune::{Spring, SpringPair, Transition};
use rune_kit_core::{ScrollBar as _, ScrollBarStyle};
use std::time::Duration;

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
        None => {
            let fill = p.avatars[name_hash(id) % 6];
            round.center().fill(fill).child(text(initials(name)).font(TextStyle::new(size * 0.4, 600.0)).color(p.words_on(fill)))
        }
    }
}

/// What a control held down shows: a step past `hover`, lighter on dark and darker on light.
pub(super) fn held(hover: Color) -> Color {
    if hover.luminance() < 0.18 { hover.mix(Color::WHITE.alpha(hover.a), 0.03) } else { hover.brightness(0.9) }
}

/// How much lighter each step of [`Feedback::over_picture`] is.
pub(super) const OVER_PICTURE: f32 = 0.12;

/// What controls and lists show under the pointer, the same for every kind.
pub(super) trait Feedback {
    /// Shows `hover` under the pointer and a step past it while held. Each is drawn over what is
    /// below it, so a see-through `hover` adds to the fill.
    fn reacts(self, hover: Color) -> El;
    /// [`Self::reacts`] for coloured buttons, which darken so that white words stay readable.
    fn reacts_deep(self, hover: Color) -> El;
    /// A control on a dimmed disc over a picture, which may be anything from black to white. Both
    /// steps lighten: a darker one would be lost on a dark picture.
    fn over_picture(self, dim: f32) -> El;
    /// One of several: filled while it is the chosen one, under the pointer too.
    fn chosen(self, on: bool, p: &Pal) -> El;
    /// [`Self::chosen`] in the accent, for choices standing side by side.
    fn chosen_accent(self, on: bool, p: &Pal) -> El;
    /// For controls that are a picture, which would cover a fill: a frame around it and a light
    /// over it, and it sinks a little while held.
    fn framed(self, p: &Pal) -> El;
    /// For swatches, whose colour must stay as it is: they swell, and shrink while held.
    fn swells(self) -> El;
    /// Dims a control that can't be used now and takes it out of reach.
    fn usable(self, yes: bool) -> El;
    /// A thin scroll bar that shows while the pointer is over the list or it scrolls. It lies over
    /// the list's edge, so nothing moves when it comes.
    fn slim_bar(self, p: &Pal) -> El;
    /// [`Self::slim_bar`] for a list that scrolls sideways.
    fn slim_bar_x(self, p: &Pal) -> El;
    /// [`Self::slim_bar`] both ways, for a picture larger than its frame.
    fn slim_bars_xy(self, p: &Pal) -> El;
    /// A wide scroll bar that stays while there is more than fits. Leave 16 points for it.
    fn wide_bar(self, p: &Pal) -> El;
}

impl Feedback for El {
    fn reacts(self, hover: Color) -> El {
        self.hover(hover).press(held(hover))
    }

    fn reacts_deep(self, hover: Color) -> El {
        self.hover(hover).press(hover.brightness(0.8))
    }

    fn over_picture(self, dim: f32) -> El {
        let step = Color::WHITE.alpha(OVER_PICTURE);
        self.fill(Color::BLACK.alpha(dim)).hover(step).press(step)
    }

    fn chosen(self, on: bool, p: &Pal) -> El {
        if on { self.fill(p.selected).reacts(p.selected) } else { self.reacts(p.hover) }
    }

    fn chosen_accent(self, on: bool, p: &Pal) -> El {
        if on { self.fill(p.blurple).reacts_deep(p.blurple_hover) } else { self.fill(p.input).reacts(p.selected) }
    }

    fn framed(self, p: &Pal) -> El {
        let all = Some(0.0);
        let frame = el().pin(all, all, all, all).radius(sc(6.0)).border(sc(2.0), Color::TRANSPARENT).group_border(p.link);
        let frame = frame.group_fill(Color::WHITE.alpha(OVER_PICTURE));
        self.hover_group().press_scale(0.98).child(frame)
    }

    fn swells(self) -> El {
        self.hover_scale(1.06).press_scale(0.95)
    }

    fn usable(self, yes: bool) -> El {
        if yes { self } else { self.disabled(true).layer_opacity(0.5) }
    }

    fn slim_bar(self, p: &Pal) -> El {
        self.scroll_bar_styled(slim(p))
    }

    fn slim_bar_x(self, p: &Pal) -> El {
        self.scroll_bar_styled(slim(p).horizontal())
    }

    fn slim_bars_xy(self, p: &Pal) -> El {
        self.scroll_bars_xy_styled(slim(p), slim(p).horizontal())
    }

    fn wide_bar(self, p: &Pal) -> El {
        self.scroll_bar_styled(thumb(p).webkit_parts(sc(16.0), sc(4.0), sc(4.0)).always_visible())
    }
}

fn thumb(p: &Pal) -> ScrollBarStyle {
    ScrollBarStyle::native(p.muted.alpha(0.7), p.muted).inside().min_thumb(sc(32.0))
}

fn slim(p: &Pal) -> ScrollBarStyle {
    let style = thumb(p)
        .webkit_parts(sc(8.0), sc(2.0), sc(4.0))
        .hover_width(sc(6.0))
        // Beside the thumb a press still reaches the row under it.
        .thumb_only()
        .hold(Duration::from_millis(800))
        .fade(spring(0.15), spring(0.2));
    if rune::system_scroll_bars() == rune::ScrollBars::Always { style.always_visible() } else { style }
}

/// A zero duration is no motion rather than a very quick one.
fn spring(seconds: f32) -> Spring {
    Spring::try_new(motion(seconds), 0.0).unwrap_or(Spring::NONE)
}

/// Something laid over the window that takes its place or dims it: it fades in and, a little
/// quicker, out. What changes inside it later changes at once.
pub(super) fn layer(e: El) -> El {
    fading(e).instant_changes()
}

/// The dimmed window behind a [`dialog_card`].
pub(super) fn fading(e: El) -> El {
    e.transition(Transition::opacity().springs(layer_springs()))
}

/// The card of a dialog, which grows a little as the window behind it dims.
pub(super) fn dialog_card(e: El) -> El {
    e.transition(Transition::scale(0.95).springs(layer_springs())).instant_changes()
}

fn layer_springs() -> SpringPair {
    SpringPair::new(spring(0.2), spring(0.15))
}

/// A menu or a popout: there at once, and gone at once.
pub(super) fn popup(e: El) -> El {
    e.transition(Transition::none()).instant_changes()
}

/// A bar standing in for words on their way.
fn ghost(width: f32, height: f32, p: &Pal) -> El {
    el().w(sc(width)).max_w_full().h(sc(height)).radius(sc(height / 2.0)).fill(p.selected)
}

fn ghost_disc(size: f32, p: &Pal) -> El {
    el().size(sc(size), sc(size)).radius(sc(size / 2.0)).fill(p.selected)
}

/// Shapes standing in for what is on its way; screen readers hear `label` instead.
fn ghosts(label: &str, rows: impl IntoIterator<Item = El>) -> El {
    col().role("status").label(label.to_owned()).busy(true).w_full().children(rows)
}

/// Messages on their way, laid out as they will be.
pub(super) fn ghost_messages(label: &str, p: &Pal) -> El {
    const LINES: [&[f32]; 5] = [&[420.0, 260.0], &[300.0], &[460.0, 400.0, 180.0], &[220.0], &[380.0, 320.0]];
    let face = crate::config::get().avatar_size;
    let rows = (0..15).map(|i| {
        let name = ghost([96.0, 130.0, 80.0][i % 3], 14.0, p);
        row().w_full().px(sc(16.0)).gap(sc(16.0)).child(ghost_disc(face, p)).child(
            col().w(0.0).grow(1.0).min_w(0.0).gap(sc(8.0)).child(name).children(LINES[i % LINES.len()].iter().map(|w| ghost(*w, 12.0, p))),
        )
    });
    ghosts(label, rows).max_w(sc(960.0)).gap(sc(20.0)).py(sc(16.0))
}

/// People on their way, `height` a row and `gap` apart.
pub(super) fn ghost_people(label: &str, height: f32, gap: f32, p: &Pal) -> El {
    let rows = (0..8).map(|i| {
        row().w_full().h(sc(height)).px(sc(8.0)).gap(sc(12.0)).center_y().child(ghost_disc(32.0, p)).child(
            col().w(0.0).grow(1.0).min_w(0.0).gap(sc(6.0)).child(ghost([110.0, 80.0, 132.0][i % 3], 12.0, p)).child(ghost([70.0, 96.0][i % 2], 10.0, p)),
        )
    });
    ghosts(label, rows).gap(sc(gap))
}

/// Message cards on their way: search results, pins, mentions and posts.
pub(super) fn ghost_cards(label: &str, p: &Pal) -> El {
    let rows = (0..4).map(|i| {
        row().w_full().padding(sc(12.0)).gap(sc(12.0)).radius(sc(8.0)).fill(p.chat).border(1.0, p.edge).child(ghost_disc(32.0, p)).child(
            col().w(0.0).grow(1.0).min_w(0.0).gap(sc(8.0)).child(ghost(110.0, 12.0, p)).child(ghost([240.0, 180.0][i % 2], 12.0, p)),
        )
    });
    ghosts(label, rows).gap(sc(8.0))
}

/// A titled part of a card on its way.
pub(super) fn ghost_section(label: &str, p: &Pal) -> El {
    ghosts(label, [ghost(72.0, 10.0, p), row().w_full().gap(sc(6.0)).children([88.0, 64.0].map(|w| ghost(w, 22.0, p)))]).gap(sc(10.0))
}

/// Pictures on their way in a picker, `across` to a line of `height`.
pub(super) fn ghost_tiles(label: &str, lines: usize, across: usize, height: f32, gap: f32, p: &Pal) -> El {
    let tile = || el().w(0.0).grow(1.0).h(sc(height)).radius(sc(6.0)).fill(p.input);
    ghosts(label, (0..lines).map(|_| row().w_full().gap(sc(gap)).children((0..across).map(|_| tile())))).gap(sc(gap))
}

/// Why something didn't load, and a way to ask again.
pub(super) fn failed(key: impl Into<String>, why: String, p: &Pal, again: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    col()
        .w_full()
        .gap(sc(8.0))
        .child(text(why).font(style(14.0, 400.0)).color(p.danger).w_full().wrap())
        .child(row().child(dialog::button(key, tr("Try again"), dialog::Tone::Plain, p, again)))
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
    // In place: every row that is drawn goes through here, and elements are large to move.
    fn skip(children: &mut [El]) {
        for child in children {
            if child.cold.focus.enabled {
                *child = std::mem::replace(child, el()).tab_index(-1);
            }
            skip(&mut child.children);
        }
    }
    skip(&mut e.children);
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
    outlined(el(), p)
        .key(key.to_owned())
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .w_full()
        .min_h(sc(44.0))
        .center()
        .radius(control_radius())
        .fill(p.blurple)
        .reacts_deep(p.blurple_hover)
        .child(
            text(label.to_owned())
                .font(style(16.0, 500.0))
                .color(Color::WHITE)
                .wrap(),
        )
        .on_press(on)
        .usable(!disabled)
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
        .reacts(p.selected)
        .child(
            text(label.to_owned())
                .font(style(14.0, 500.0))
                .color(p.link)
                .wrap()
                .shrink(),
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
