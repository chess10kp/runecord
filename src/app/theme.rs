//! The colour themes, and choosing one.

use super::menu::MenuItem;
use super::*;

/// Rail, sidebar, chat, panel, input, composer, hover, selected, text, body, muted, edge, accent,
/// accent when hovered, online, danger and link, each `0xRRGGBB`.
type Colors = [u32; 17];

const DARK: Colors = [0x121214, 0x121214, 0x1a1a1e, 0x161618, 0x121214, 0x222226, 0x242428, 0x2c2c31, 0xfbfbfb, 0xdbdee1, 0x94959c, 0x29292d, 0x5865f2, 0x4752c4, 0x23a55a, 0xfa777c, 0x00a8fc];
const ASH: Colors = [0x202024, 0x28282d, 0x323339, 0x2a2a2f, 0x202024, 0x3b3c42, 0x3a3b41, 0x45464d, 0xfbfbfb, 0xdbdee1, 0xa5a7ae, 0x3e3f45, 0x5865f2, 0x4752c4, 0x23a55a, 0xfa777c, 0x00a8fc];
const ONYX: Colors = [0x000000, 0x0a0a0c, 0x070709, 0x0c0c0e, 0x000000, 0x141417, 0x18181b, 0x222226, 0xfbfbfb, 0xdbdee1, 0x94959c, 0x202024, 0x5865f2, 0x4752c4, 0x23a55a, 0xfa777c, 0x00a8fc];
const LIGHT: Colors = [0xf3f3f5, 0xf3f3f5, 0xffffff, 0xf9f9fa, 0xe8e8eb, 0xf1f1f3, 0xe8e8ec, 0xdddde2, 0x121214, 0x323237, 0x595960, 0xdcdce0, 0x5865f2, 0x4752c4, 0x198754, 0xc93238, 0x005fc7];
const AMOLED: Colors = [0x000000, 0x000000, 0x000000, 0x08090b, 0x0b0c0e, 0x111214, 0x17181b, 0x202126, 0xf2f3f5, 0xdbdee1, 0x949ba4, 0x1b1c1f, 0x5865f2, 0x4752c4, 0x23a55a, 0xfa777c, 0x00a8fc];

struct Scheme {
    mode: Mode,
    name: &'static str,
    dark: bool,
    colors: Colors,
}

/// Known colour schemes. Their accents are shades that white text stays readable on.
const SCHEMES: [Scheme; 12] = [
    Scheme { mode: Mode::CatppuccinMocha, name: "Catppuccin Mocha", dark: true, colors: [0x11111b, 0x181825, 0x1e1e2e, 0x161622, 0x11111b, 0x282839, 0x2a2b3d, 0x3b3c52, 0xcdd6f4, 0xbac2de, 0x9399b2, 0x11111b, 0x8a63d2, 0x7850bd, 0xa6e3a1, 0xf38ba8, 0x89b4fa] },
    Scheme { mode: Mode::CatppuccinLatte, name: "Catppuccin Latte", dark: false, colors: [0xdce0e8, 0xe6e9ef, 0xeff1f5, 0xe6e9ef, 0xdce0e8, 0xe2e5ec, 0xdfe2ea, 0xccd0da, 0x35384f, 0x4c4f69, 0x6c6f85, 0xd5d9e2, 0x8839ef, 0x7529d6, 0x40a02b, 0xd20f39, 0x1e66f5] },
    Scheme { mode: Mode::Dracula, name: "Dracula", dark: true, colors: [0x191a21, 0x21222c, 0x282a36, 0x1e1f29, 0x191a21, 0x343746, 0x313341, 0x44475a, 0xf8f8f2, 0xe6e6e0, 0xa0a6c8, 0x191a21, 0x7d5fc4, 0x6b4db1, 0x50fa7b, 0xff6e6e, 0x8be9fd] },
    Scheme { mode: Mode::Nord, name: "Nord", dark: true, colors: [0x242933, 0x292e39, 0x2e3440, 0x272c36, 0x242933, 0x3b4252, 0x353c4a, 0x434c5e, 0xeceff4, 0xd8dee9, 0x9aa5ba, 0x242933, 0x5e81ac, 0x4c6d95, 0xa3be8c, 0xd8828a, 0x88c0d0] },
    Scheme { mode: Mode::GruvboxDark, name: "Gruvbox Dark", dark: true, colors: [0x1d2021, 0x252423, 0x282828, 0x1f2021, 0x1d2021, 0x3c3836, 0x32302f, 0x45403d, 0xfbf1c7, 0xebdbb2, 0xa89984, 0x1d2021, 0xd65d0e, 0xb44e0b, 0xb8bb26, 0xfb4934, 0x83a598] },
    Scheme { mode: Mode::GruvboxLight, name: "Gruvbox Light", dark: false, colors: [0xebdbb2, 0xf2e5bc, 0xfbf1c7, 0xf2e5bc, 0xebdbb2, 0xf0e2b6, 0xebdbb2, 0xddcba5, 0x282828, 0x3c3836, 0x7c6f64, 0xe0cfa5, 0xaf3a03, 0x922f02, 0x79740e, 0x9d0006, 0x076678] },
    Scheme { mode: Mode::TokyoNight, name: "Tokyo Night", dark: true, colors: [0x111118, 0x16161e, 0x1a1b26, 0x15161f, 0x111118, 0x24283b, 0x202331, 0x2c3148, 0xc0caf5, 0xa9b1d6, 0x828bb8, 0x101014, 0x4f73c9, 0x3f61b3, 0x9ece6a, 0xf7768e, 0x7dcfff] },
    Scheme { mode: Mode::SolarizedDark, name: "Solarized Dark", dark: true, colors: [0x00212b, 0x00252f, 0x002b36, 0x002029, 0x001e27, 0x073642, 0x04323e, 0x0d4452, 0xeee8d5, 0xa5b1b1, 0x839496, 0x001c24, 0x268bd2, 0x1f75b1, 0x9bb000, 0xe8605c, 0x46a9e8] },
    Scheme { mode: Mode::SolarizedLight, name: "Solarized Light", dark: false, colors: [0xe4ddc8, 0xeee8d5, 0xfdf6e3, 0xeee8d5, 0xe6dfca, 0xf2ebd8, 0xe6dfca, 0xd9d2bd, 0x073642, 0x4a5f68, 0x657b83, 0xddd6c1, 0x268bd2, 0x1f75b1, 0x859900, 0xdc322f, 0x1a6fb0] },
    Scheme { mode: Mode::OneDark, name: "One Dark", dark: true, colors: [0x1b1d23, 0x21252b, 0x282c34, 0x1f2329, 0x1b1d23, 0x333842, 0x2e333c, 0x3e4451, 0xe6e9ef, 0xc0c6d0, 0x8b93a1, 0x181a1f, 0x4078c8, 0x3366b0, 0x98c379, 0xe06c75, 0x61afef] },
    Scheme { mode: Mode::RosePine, name: "Rosé Pine", dark: true, colors: [0x12101a, 0x16141f, 0x191724, 0x1a1826, 0x12101a, 0x26233a, 0x21202e, 0x312d49, 0xe0def4, 0xcdcae3, 0x908caa, 0x100e17, 0x7f62bd, 0x6b50a6, 0x9ccfd8, 0xeb6f92, 0xc4a7e7] },
    Scheme { mode: Mode::Everforest, name: "Everforest", dark: true, colors: [0x1e2326, 0x272e33, 0x2d353b, 0x232a2e, 0x1e2326, 0x3d484d, 0x343f44, 0x434f55, 0xe9e0c9, 0xd3c6aa, 0x9da9a0, 0x1e2326, 0x5f8a4e, 0x4f763f, 0xa7c080, 0xe67e80, 0x7fbbb3] },
];

fn scheme(mode: Mode) -> Option<&'static Scheme> {
    SCHEMES.iter().find(|s| s.mode == mode)
}

/// Whether a theme is dark, given what the system prefers.
pub(super) fn is_dark(mode: Mode, system: bool) -> bool {
    match mode {
        Mode::Auto => system,
        Mode::Dark | Mode::Ash | Mode::Onyx | Mode::Amoled => true,
        Mode::Light => false,
        named => scheme(named).is_none_or(|s| s.dark),
    }
}

fn rgb_of(n: u32) -> Color {
    c(&format!("#{n:06x}"))
}

/// A theme as it comes, without the changes of the configuration.
fn own(mode: Mode, dark: bool) -> Pal {
    let colors = match mode {
        Mode::Amoled => &AMOLED,
        Mode::Ash => &ASH,
        Mode::Onyx => &ONYX,
        named => match scheme(named) {
            Some(s) => &s.colors,
            None if is_dark(mode, dark) => &DARK,
            None => &LIGHT,
        },
    };
    let [rail, side, chat, panel, input, composer, hover, selected, text, body, muted, edge, blurple, blurple_hover, green, danger, link] = colors.map(rgb_of);
    let avatars = [0x5865f2, 0x747f8d, 0x3ba55d, 0xfaa61a, 0xed4245, 0xeb459e].map(rgb_of);
    Pal { rail, side, chat, panel, input, composer, hover, selected, text, body, muted, edge, blurple, blurple_hover, green, danger, link, avatars, accent_text: blurple, outline: None }
}

thread_local! {
    /// Whether the window is drawn in high contrast, as of its last drawing.
    static STRONG: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Takes in whether the system asks for more contrast; the configuration may say otherwise.
pub(super) fn note_contrast(system: bool) {
    STRONG.set(crate::config::get().high_contrast.or_system(system));
}

/// WCAG's contrast of two opaque colours.
fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (a.luminance(), b.luminance());
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The least change of `color` towards `far` that `fits`.
fn towards(color: Color, far: Color, fits: impl Fn(Color) -> bool) -> Color {
    (0..=100u8).map(|i| color.mix(far, f32::from(i) / 100.0)).find(|color| fits(*color)).unwrap_or(far)
}

/// How much of a colour lies under words of the same colour in high contrast.
const WASH: f32 = 0.05;

impl Pal {
    fn surfaces(&self) -> [Color; 8] {
        [self.rail, self.side, self.chat, self.panel, self.input, self.composer, self.hover, self.selected]
    }

    /// Black or white, whichever is further from the surfaces.
    fn far(&self) -> Color {
        if contrast(self.chat, Color::WHITE) > contrast(self.chat, Color::BLACK) { Color::WHITE } else { Color::BLACK }
    }

    /// The colours for high contrast: surfaces closer to black or white, words of at least 4.5:1
    /// on all of them, and controls outlined with at least 3:1. What is under the pointer or chosen
    /// keeps its colour, and so stands out more from what is around it.
    fn strong(mut self) -> Self {
        let far = self.far();
        let near = if far == Color::WHITE { Color::BLACK } else { Color::WHITE };
        for surface in [&mut self.rail, &mut self.side, &mut self.chat, &mut self.panel, &mut self.input, &mut self.composer] {
            *surface = surface.mix(near, 0.5);
        }
        // Colours of one's own can be on both sides, where no words would be readable on all.
        for surface in [&mut self.rail, &mut self.side, &mut self.chat, &mut self.panel, &mut self.input, &mut self.composer, &mut self.hover, &mut self.selected] {
            *surface = towards(*surface, near, |c| contrast(c, far) >= 8.0);
        }
        let surfaces = self.surfaces();
        let clear = |color: Color, ratio: f32| towards(color, far, |c| surfaces.iter().all(|s| contrast(c, *s) >= ratio));
        self.text = clear(self.text, 7.0);
        self.body = clear(self.body, 7.0);
        self.edge = clear(self.edge, 3.1);
        self.outline = Some(self.edge);
        for words in [&mut self.muted, &mut self.accent_text, &mut self.green, &mut self.danger, &mut self.link] {
            *words = on_all(*words, far, &surfaces);
        }
        let under_white = |color: Color| towards(color, Color::BLACK, |c| contrast(Color::WHITE, c) >= 4.6);
        self.blurple = under_white(self.blurple);
        let hover = under_white(self.blurple_hover);
        self.blurple_hover = if contrast(hover, self.blurple) >= 1.15 { hover } else { self.blurple.mix(Color::BLACK, 0.3) };
        self
    }

    /// A colour someone chose for words, kept readable in high contrast.
    pub(super) fn legible(&self, color: Color) -> Color {
        if self.outline.is_some() { on_all(color, self.far(), &self.surfaces()) } else { color }
    }

    /// What words on `back`, a bright colour, are drawn in: white as on Discord, or in high
    /// contrast whichever of black and white is readable.
    pub(super) fn words_on(&self, back: Color) -> Color {
        if self.outline.is_some() && contrast(Color::BLACK, back) > contrast(Color::WHITE, back) { Color::BLACK } else { Color::WHITE }
    }

    /// `color` as the fill under words of the same colour, `amount` strong.
    pub(super) fn wash(&self, color: Color, amount: f32) -> Color {
        color.alpha(if self.outline.is_some() { WASH } else { amount })
    }

    /// What a control with words of `color` shows under the pointer. A wash light enough for the
    /// words in high contrast is too light to be noticed.
    pub(super) fn wash_hover(&self, color: Color, amount: f32) -> Color {
        if self.outline.is_some() { self.selected } else { color.alpha(amount) }
    }
}

/// `color` moved towards `far` until words in it are readable on every surface, washed or not.
fn on_all(color: Color, far: Color, surfaces: &[Color]) -> Color {
    towards(color, far, |c| surfaces.iter().all(|s| contrast(c, *s) >= 4.5 && contrast(c, s.mix(c, WASH)) >= 4.5))
}

/// The part of the configuration that changes a theme's colours.
fn changes(cfg: &Config, mode: Mode, dark: bool) -> &crate::config::Colors {
    if scheme(mode).is_some() {
        &cfg.scheme
    } else if is_dark(mode, dark) {
        &cfg.dark
    } else {
        &cfg.light
    }
}

/// A theme's colours with the changes of the configuration, and in high contrast if asked for.
pub(super) fn pal(mode: Mode, dark: bool) -> Pal {
    let cfg = crate::config::get();
    let mut p = own(mode, dark);
    let o = changes(&cfg, mode, dark);
    let set = |slot: &mut Color, v: &Option<String>| {
        if let Some(col) = v.as_deref().and_then(rune::hex) {
            *slot = col;
        }
    };
    set(&mut p.rail, &o.rail);
    set(&mut p.side, &o.sidebar);
    set(&mut p.chat, &o.chat);
    set(&mut p.panel, &o.panel);
    set(&mut p.input, &o.input);
    set(&mut p.composer, &o.composer);
    set(&mut p.hover, &o.hover);
    set(&mut p.selected, &o.selected);
    set(&mut p.text, &o.text);
    set(&mut p.body, &o.body);
    set(&mut p.muted, &o.muted);
    set(&mut p.edge, &o.edge);
    set(&mut p.blurple, &o.accent);
    set(&mut p.blurple_hover, &o.accent_hover);
    set(&mut p.green, &o.online);
    set(&mut p.danger, &o.danger);
    set(&mut p.link, &o.link);
    p.accent_text = p.blurple;
    if STRONG.get() { p.strong() } else { p }
}

/// The default themes in Discord's order, "Auto" (following the system) last, then AMOLED.
fn base() -> [(Mode, &'static str); 6] {
    [(Mode::Light, tr("Light")), (Mode::Ash, tr("Ash")), (Mode::Dark, tr("Dark")), (Mode::Onyx, tr("Onyx")), (Mode::Auto, tr("Sync with system")), (Mode::Amoled, "AMOLED")]
}

/// Every theme with its name, the default ones first.
fn all() -> impl Iterator<Item = (Mode, &'static str)> {
    base().into_iter().chain(SCHEMES.iter().map(|s| (s.mode, s.name)))
}

impl State {
    pub(super) fn set_theme(&mut self, mode: Mode) {
        tweak(self, |c| c.theme = mode);
    }

    /// Lists the themes to pick from, from anywhere.
    pub(super) fn choose_theme(&mut self) {
        let now = crate::config::get().theme;
        let items = all().map(|(mode, name)| {
            MenuItem::choice(name, mode == now, move |s, _| s.set_theme(mode))
        });
        self.open_menu(rune::PointerPress { x: 400.0, y: 80.0 }, items.collect());
    }
}

fn mini(p: &Pal, width: f32) -> El {
    row()
        .size(sc(width), sc(38.0))
        .radius(sc(3.0))
        .fill(p.chat)
        .child(el().w(sc(6.0)).h_full().fill(p.rail))
        .child(
            col()
                .w(sc(20.0))
                .h_full()
                .padding(sc(3.0))
                .gap(sc(3.0))
                .fill(p.side)
                .child(el().w(sc(10.0)).h(sc(2.0)).fill(p.muted))
                .child(el().w(sc(12.0)).h(sc(2.0)).fill(p.body)),
        )
        .child(
            col()
                .grow(1.0)
                .h_full()
                .padding(sc(4.0))
                .gap(sc(3.0))
                .child(
                    row()
                        .w_full()
                        .gap(sc(3.0))
                        .child(el().w(sc(3.0)).h(sc(8.0)).fill(p.blurple))
                        .child(el().w(sc(24.0)).h(sc(2.0)).fill(p.body)),
                )
                .child(el().w(sc(34.0)).h(sc(2.0)).fill(p.muted)),
        )
}

fn theme_choice(mode: Mode, label: &str, selected: bool, p: &Pal) -> El {
    el().key(format!("theme-preview-{mode:?}").to_lowercase())
        .role("radio")
        .checked(selected)
        .focus_selected(selected)
        .focusable(true)
        .label(tf!("Select {label} theme", label = label))
        .reacts(p.hover)
        .on_press(move |s: &mut State| s.set_theme(mode))
}

/// A colour scheme, previewed as a small window.
fn tile(mode: Mode, label: &str, selected: bool, p: &Pal) -> El {
    let preview = row().child(mini(&pal(mode, is_dark(mode, true)), 122.0));
    theme_choice(mode, label, selected, p)
        .w(sc(134.0))
        .h(sc(70.0))
        .padding(sc(5.0))
        .radius(sc(5.0))
        .fill(p.panel)
        .border(if selected { 2.0 } else { 1.0 }, match p.outline {
            _ if !selected => p.edge,
            Some(_) => p.text,
            None => p.blurple,
        })
        .child(
            col()
                .w_full()
                .gap(sc(4.0))
                .items_center()
                .child(text(label.to_owned()).font(style(12.0, 600.0)).color(p.text).max_lines(1))
                .child(preview),
        )
}

/// Base themes use their chat colour rather than a miniature layout.
fn swatch(mode: Mode, label: &str, selected: bool, p: &Pal) -> El {
    let size = 44.0;
    let disc = |d: f32, fill: Color| el().size(sc(d), sc(d)).radius(sc(d / 2.0)).fill(fill).center();
    let check = || {
        disc(18.0, p.blurple).child(text("✓").font(style(12.0, 700.0)).color(Color::WHITE))
    };
    let face = match mode {
        Mode::Auto => disc(size, Color::WHITE).child(if selected {
            check()
        } else {
            text("↻").font(style(22.0, 600.0)).color(rgb_of(LIGHT[8]))
        }),
        mode => {
            let face = disc(size, pal(mode, is_dark(mode, true)).chat);
            if selected { face.child(check()) } else { face }
        }
    };
    let face = face.border(1.0, p.edge);
    theme_choice(mode, label, selected, p)
        .help(label.to_owned())
        .padding(sc(3.0))
        .radius(sc(size / 2.0 + 3.0))
        .border(2.0, match p.outline {
            _ if !selected => Color::TRANSPARENT,
            Some(_) => p.text,
            None => p.blurple,
        })
        .child(face)
}

/// The theme and accent rows of the settings.
pub(super) fn settings(p: &Pal, dark: bool) -> El {
    let now = crate::config::get().theme;
    let words = |label: &str, hint: &str| {
        col()
            .gap(sc(2.0))
            .child(text(label.to_owned()).font(style(16.0, 600.0)).color(p.text))
            .child(text(hint.to_owned()).font(style(13.0, 400.0)).color(p.muted))
    };
    let pick = |label: &str| row().role("radiogroup").label(label.to_owned()).focus_group().no_focus_follows();
    let swatches = pick(tr("Theme")).w_full().flex_wrap().gap(sc(12.0)).center_y()
        .children(base().into_iter().map(|(mode, name)| swatch(mode, name, mode == now, p)));
    let tiles = pick(tr("Colour schemes")).w_full().flex_wrap().gap(sc(6.0)).children(SCHEMES.iter().map(|s| tile(s.mode, s.name, s.mode == now, p)));
    let plain = own(now, dark).blurple;
    let mut accents = pick(tr("Accent colour")).max_w_full().flex_wrap().gap(sc(8.0)).center_y();
    let accent_options = [None, Some("#5865f2"), Some("#3ba55d"), Some("#eb459e"), Some("#faa61a"), Some("#ed4245"), Some("#00a8fc")];
    let chosen = changes(&crate::config::get(), now, dark).accent.clone();
    for (i, hex) in accent_options.into_iter().enumerate() {
        // The first is the theme's own; Discord's blue is that already in the plain themes.
        if hex.is_some_and(|h| c(h) == plain) {
            continue;
        }
        let on = match hex {
            None => chosen.as_deref().is_none_or(|h| c(h) == plain),
            Some(h) => chosen.as_deref() == Some(h),
        };
        accents = accents.child(
            ring_outside(el(), p)
                .key(format!("accent-{i}"))
                .role("radio")
                .checked(on)
                .focus_selected(on)
                .focusable(true)
                .label(hex.map_or_else(|| tr("The theme's own accent").to_owned(), |hex| tf!("Accent {hex}", hex = hex)))
                .size(sc(28.0), sc(28.0))
                .radius(sc(14.0))
                .fill(hex.map_or(plain, c))
                .border(if on { 3.0 } else if p.outline.is_some() { 1.0 } else { 0.0 }, if on { p.text } else { p.edge })
                .swells()
                .on_press(move |s: &mut State| {
                    tweak(s, |cfg| {
                        // Light and dark share their accent, as "Auto" goes between them.
                        let Config { dark, light, scheme: named, .. } = cfg;
                        let slots = if scheme(now).is_some() { vec![named] } else { vec![dark, light] };
                        for slot in slots {
                            slot.accent = hex.map(str::to_owned);
                            slot.accent_hover = hex.map(darken);
                        }
                    })
                }),
        );
    }
    col()
        .w_full()
        .child(
            col()
                .w_full()
                .py(sc(12.0))
                .gap(sc(10.0))
                .child(words(tr("Theme"), tr("Auto follows the system.")))
                .child(swatches)
                .child(text(tr("Colour schemes").to_owned()).font(style(12.0, 700.0)).color(p.muted))
                .child(tiles),
        )
        .child(divider(p.edge))
        .child(setting_row(tr("Accent colour"), tr("Buttons, selection and links."), p, accents))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: u32, b: u32) -> f32 {
        super::contrast(rgb_of(a), rgb_of(b))
    }

    #[test]
    fn high_contrast_is_readable_and_outlined_in_every_theme() {
        for (mode, name) in all() {
            let own = own(mode, is_dark(mode, true));
            let dark = super::contrast(own.chat, Color::WHITE) > super::contrast(own.chat, Color::BLACK);
            let p = own.strong();
            readable(name, &p);
            assert_eq!(dark, super::contrast(p.chat, Color::WHITE) > super::contrast(p.chat, Color::BLACK), "{name} keeps its side");
        }
    }

    #[test]
    fn high_contrast_makes_the_users_own_colours_readable_and_keeps_those_that_are() {
        let some = |hex: &str| Some(hex.to_owned());
        let own = |colors: crate::config::Colors| {
            crate::config::set(Config { theme: Mode::Dark, high_contrast: crate::config::Follow::On, dark: colors, ..Config::default() });
            note_contrast(false);
            pal(Mode::Dark, true)
        };
        // A light chat in a dark theme, words as grey as what is behind them, a pale accent.
        let odd = crate::config::Colors {
            chat: some("#ffffff"),
            selected: some("#777777"),
            text: some("#808080"),
            accent: some("#ffe100"),
            accent_hover: some("#fff6b0"),
            online: some("#00ff00"),
            ..Default::default()
        };
        readable("odd colours", &own(odd));
        let p = own(crate::config::Colors { accent: some("#1d6f42"), accent_hover: some("#0d3b22"), ..Default::default() });
        readable("a green accent", &p);
        assert_eq!((p.blurple.hex(), p.blurple_hover.hex()), (c("#1d6f42").hex(), c("#0d3b22").hex()));
    }

    #[test]
    fn initials_are_readable_on_every_avatar_in_high_contrast() {
        let p = own(Mode::Dark, true);
        assert!(p.avatars.iter().all(|a| p.words_on(*a) == Color::WHITE), "as on Discord otherwise");
        let p = p.strong();
        for avatar in p.avatars {
            assert!(super::contrast(p.words_on(avatar), avatar) >= 4.5, "{}", avatar.hex());
        }
    }

    /// Checks a palette for high contrast.
    fn readable(name: &str, p: &Pal) {
        for back in p.surfaces() {
            let words = [("text", p.text), ("body", p.body), ("muted", p.muted), ("accent", p.accent_text), ("green", p.green), ("danger", p.danger), ("link", p.link)];
            for (what, color) in words {
                assert!(super::contrast(color, back) >= 4.5, "{name}: {what}");
            }
            for color in [p.danger, p.green, p.link] {
                let washed = back.mix(color, p.wash(color, 0.3).a);
                assert!(super::contrast(color, washed) >= 4.5, "{name}: on its own colour");
            }
            assert!(super::contrast(p.outline.unwrap(), back) >= 3.0, "{name}: outline");
            // A role's colour may be anything.
            for role in [0x000000, 0xffffff, 0x1f2023, 0xf1c40f, 0x7f7f7f] {
                assert!(super::contrast(p.legible(rgb_of(role)), back) >= 4.5, "{name}: role {role:06x}");
            }
        }
        for button in [p.blurple, p.blurple_hover, c("#da373c"), c("#248046")] {
            assert!(super::contrast(Color::WHITE, button) >= 4.5, "{name}: button");
        }
    }

    #[test]
    fn every_theme_is_readable_and_keeps_its_name_in_the_configuration() {
        let plain = [(Mode::Light, false, LIGHT), (Mode::Ash, true, ASH), (Mode::Dark, true, DARK), (Mode::Onyx, true, ONYX), (Mode::Amoled, true, AMOLED)];
        let named = SCHEMES.iter().map(|s| (s.mode, s.dark, s.colors));
        for (mode, dark, colors) in plain.into_iter().chain(named) {
            let [rail, side, chat, panel, input, composer, hover, selected, text, body, muted, _, accent, accent_hover, _, danger, link] = colors;
            for back in [rail, side, chat, panel, input, composer, hover, selected] {
                assert!(contrast(text, back) >= 4.5, "{mode:?}: text on {back:06x}");
                assert!(contrast(body, back) >= 4.0, "{mode:?}: body on {back:06x} {}", contrast(body, back));
            }
            for back in [side, chat, panel, input, composer] {
                assert!(contrast(muted, back) >= 3.0, "{mode:?}: muted on {back:06x} {}", contrast(muted, back));
            }
            assert!(contrast(danger, chat) >= 3.0 && contrast(link, chat) >= 4.0, "{mode:?}");
            assert!(contrast(0xffffff, accent) >= 3.0 && contrast(0xffffff, accent_hover) >= 3.0, "{mode:?}: button text");
            assert_eq!(dark, contrast(chat, 0xffffff) > contrast(chat, 0), "{mode:?}");
            assert_eq!(is_dark(mode, !dark), dark, "{mode:?} ignores the system");
            let saved = toml::to_string(&Config { theme: mode, ..Default::default() }).unwrap();
            assert_eq!(toml::from_str::<Config>(&saved).unwrap().theme, mode);
        }
        for (name, mode) in [("tokyo-night", Mode::TokyoNight), ("ash", Mode::Ash), ("onyx", Mode::Onyx), ("amoled", Mode::Amoled)] {
            assert_eq!(toml::from_str::<Config>(&format!("theme = \"{name}\"")).unwrap().theme, mode);
        }
        assert_eq!(all().count(), SCHEMES.len() + 6);
    }

    #[test]
    fn controls_answer_the_pointer_visibly_in_every_theme() {
        let apart = |a: Color, b: Color| {
            let (a, b) = (a.luminance(), b.luminance());
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        let palettes = all().flat_map(|(mode, name)| {
            let own = own(mode, true);
            let strong = own.clone().strong();
            [(name.to_owned(), own), (format!("{name} in high contrast"), strong)]
        });
        for (name, p) in palettes {
            for back in [p.side, p.chat, p.panel] {
                assert!(apart(p.hover, back) >= 1.05, "{name}: a row under the pointer {}", apart(p.hover, back));
            }
            // Buttons stand on these too, where the colour of a row would be lost.
            for back in [p.rail, p.input, p.composer] {
                assert!(apart(p.selected, back) >= 1.08, "{name}: a button under the pointer {}", apart(p.selected, back));
            }
            for under in [p.hover, p.selected] {
                assert!(apart(held(under), under) >= 1.12, "{name}: held {}", apart(held(under), under));
                assert!(apart(p.text, held(under)) >= 4.5, "{name}: words on what is held {}", apart(p.text, held(under)));
            }
            assert!(apart(Color::WHITE, p.blurple_hover.brightness(0.8)) >= 4.5, "{name}: words on a held button");
        }
    }

    #[test]
    fn controls_over_a_picture_answer_on_black_and_on_white() {
        // As the window mixes them, by their sRGB values.
        let grey = |v: f64| {
            let n = (v * 255.0).round() as u32;
            n << 16 | n << 8 | n
        };
        for picture in [0.0, 0.25, 0.5, 0.75, 1.0] {
            for dim in [0.55, 0.65] {
                let lighter = |v: f64| v + (1.0 - v) * f64::from(OVER_PICTURE);
                let rest = picture * (1.0 - dim);
                let (pointed, held) = (lighter(rest), lighter(lighter(rest)));
                assert!(contrast(grey(rest), grey(pointed)) >= 1.15 && contrast(grey(pointed), grey(held)) >= 1.15, "{picture} {dim}");
                assert!(contrast(0xffffff, grey(held)) >= 3.0, "{picture} {dim}: the icon");
            }
        }
    }

    #[test]
    fn the_dark_themes_step_from_ash_to_onyx_and_amoled_stays_black() {
        let (ash, dark, onyx) = (contrast(ASH[2], 0), contrast(DARK[2], 0), contrast(ONYX[2], 0));
        assert!(ash > dark && dark > onyx, "{ash} {dark} {onyx}");
        assert_eq!(AMOLED[..3], [0; 3]);
    }

    #[test]
    fn auto_follows_the_system_and_the_dark_overrides_reach_every_dark_base() {
        assert!(is_dark(Mode::Auto, true) && !is_dark(Mode::Auto, false));
        let [light, dark] = [false, true].map(|system| own(Mode::Auto, system).chat);
        assert_eq!((light, dark), (rgb_of(LIGHT[2]), rgb_of(DARK[2])));
        let cfg = Config::default();
        assert!(std::ptr::eq(changes(&cfg, Mode::Auto, false), &cfg.light));
        assert!(std::ptr::eq(changes(&cfg, Mode::Auto, true), &cfg.dark));
        for mode in [Mode::Ash, Mode::Dark, Mode::Onyx, Mode::Amoled] {
            // The system's preference doesn't pull a forced dark theme onto the light overrides.
            assert!(std::ptr::eq(changes(&cfg, mode, false), &cfg.dark), "{mode:?}");
        }
        assert!(std::ptr::eq(changes(&cfg, Mode::Nord, true), &cfg.scheme));
    }
}
