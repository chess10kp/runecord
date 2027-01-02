use super::*;
use super::shell::ResponsiveLayout;

pub(super) const MEMBERS_WIDTH: f32 = 240.0;

impl State {
    // Leave room for the conversation even when a wide saved layout moves to a smaller screen.
    fn sidebar_limit(&self, layout: ResponsiveLayout, width: f32, scale: f32) -> f32 {
        let members = layout.members_visible && self.location.channel.is_some()
            && self.location.guild.as_deref().is_some_and(|g| g != DMS && g != FRIENDS);
        let reserved = if members { MEMBERS_WIDTH } else { 0.0 };
        ((width - layout.rail_width) / scale - reserved - 320.0).clamp(Config::SIDEBAR_MIN, Config::SIDEBAR_MAX)
    }

    pub(super) fn desktop_layout(&self, width: f32, cfg: &Config) -> ResponsiveLayout {
        let mut layout = responsive_layout(width, cfg);
        if layout.members_available {
            let scale = fit_scale(cfg.scale);
            let limit = self.sidebar_limit(layout, width, scale);
            layout.sidebar_width = self.sidebar_preview.unwrap_or(cfg.sidebar_width).min(limit) * scale;
        }
        layout
    }

    pub(super) fn sidebar_divider(&self, p: &Pal, layout: ResponsiveLayout) -> El {
        if !layout.members_available {
            return divider_v(p.edge);
        }
        let scale = sc(1.0);
        let limit = self.sidebar_limit(layout, self.admin.width.get() * scale, scale);
        // Extend the grab area over the list padding without changing the chat's origin.
        row().key("sidebar-resize").role("separator").label(tr("Resize channel list"))
            .w(sc(7.0)).ml(-sc(6.0)).h_full().pl(sc(6.0))
            .cursor(rune::Cursor::ResizeColumn).hover(p.hover)
            .keyboard_focus_only()
            .range_value(f64::from(layout.sidebar_width / scale), f64::from(Config::SIDEBAR_MIN), f64::from(limit))
            .on_step(move |s: &mut State, steps, _: &mut Tx| {
                let width = (layout.sidebar_width / scale + steps as f32 * 10.0).round().clamp(Config::SIDEBAR_MIN, limit);
                tweak(s, |cfg| cfg.sidebar_width = width);
            })
            .child(divider_v(if self.sidebar_preview.is_some() { p.blurple } else { p.edge }))
            .on_drag(move |s: &mut State, drag, _| {
                let width = ((drag.data + drag.dx) / scale).round().clamp(Config::SIDEBAR_MIN, limit);
                match drag.phase {
                    rune::Phase::Down => drag.data = layout.sidebar_width,
                    rune::Phase::Move => s.sidebar_preview = Some(width),
                    rune::Phase::Up => {
                        s.sidebar_preview = None;
                        if !drag.cancelled() && width * scale != drag.data && drag.dx != 0.0 {
                            tweak(s, |cfg| cfg.sidebar_width = width);
                        }
                    }
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_preview_respects_zoom_and_narrow_windows_without_losing_saved_width() {
        let cfg = Config { scale: 1.5, sidebar_width: 400.0, show_members: true, ..Config::default() };
        let mut s = State::default();
        s.location.guild = Some("10".into());
        s.location.channel = Some("20".into());
        s.sidebar_preview = Some(300.0);
        let width = |s: &State, w: f32| s.desktop_layout(w * cfg.scale, &cfg).sidebar_width / cfg.scale;
        assert_eq!(width(&s, 679.0), 160.0);
        assert_eq!(width(&s, 680.0), 200.0);
        assert_eq!(width(&s, 899.0), 200.0);
        assert_eq!(width(&s, 900.0), 268.0);
        assert_eq!(width(&s, 1280.0), 300.0);
        s.sidebar_preview = None;
        assert_eq!(width(&s, 1280.0), 400.0);
    }
}
