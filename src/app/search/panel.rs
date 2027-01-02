use super::card::MessageCard;
use crate::app::*;

impl State {
    pub(in crate::app) fn current_search_target(&self) -> Option<worker::SearchTarget> {
        match self.location.guild.as_deref()? {
            DMS => self
                .current_channel()
                .filter(|channel| channel.is_dm())
                .map(|channel| worker::SearchTarget::Channel(channel.id.clone())),
            FRIENDS => None,
            guild => Some(match &self.location.channel {
                Some(channel) if self.search.in_channel() => worker::SearchTarget::GuildChannel {
                    guild: guild.to_owned(),
                    channel: channel.clone(),
                },
                _ => worker::SearchTarget::Guild(guild.to_owned()),
            }),
        }
    }

    pub fn open_search(&mut self, tx: &mut Tx) {
        if self.current_search_target().is_none() {
            return;
        }
        self.search.open();
        self.show_panel(ChannelPanel::Search);
        tx.focus_when_shown("search-input", false);
    }
}

pub(in crate::app) fn channel_label(s: &State, id: &str) -> String {
    s.channel(id)
        .map(|c| {
            if c.is_dm() {
                format!("@{}", c.title())
            } else {
                format!("#{}", c.title())
            }
        })
        .unwrap_or_else(|| tf!("channel {id}", id = id))
}

/// The search box: what to look for, and where.
fn search_box(s: &State, p: &Pal) -> El {
    let hint = if s.location.guild.as_deref() == Some(DMS) {
        tr("Search this conversation").to_owned()
    } else if s.search.in_channel() {
        let title = s.current_channel().map(Channel::title).unwrap_or_default();
        tf!("Search #{title}", title = title)
    } else {
        tr("Search this server").to_owned()
    };
    let input = text_input(s.search.query(), style(14.0, 400.0))
        .key("search-input")
        .label(tr("Search messages"))
        .placeholder(hint, p.muted)
        .color(p.text)
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .h(sc(36.0))
        .px(sc(12.0))
        .py(sc(8.0))
        .on_edit(|s: &mut State| s.search.query_mut())
        .on_input_change(|s: &mut State, _: &mut Tx| search::input_changed(s))
        .on_submit(|s: &mut State, _: &mut Tx| s.search());
    row()
        .w_full()
        .pr(sc(2.0))
        .center_y()
        .radius(control_radius())
        .fill(p.composer)
        .child(input)
        .child(icons::icon_button("search-submit", tr("Search"), &icons::SEARCH, false, p, |s, _| s.search()))
}

/// Results in order, those of one channel in a row under its name.
fn results_view(s: &State, results: &[Message], p: &Pal) -> Vec<El> {
    let mut views = Vec::with_capacity(results.len() + 4);
    let mut channel = None;
    for m in results {
        if channel != Some(&m.channel_id) {
            channel = Some(&m.channel_id);
            views.push(place_view(s, &m.channel_id, p));
        }
        let card = MessageCard {
            key: format!("search-result-{}", m.id),
            label: tf!("{display} in {channel_id}", display = m.author.display(), channel_id = channel_label(s, &m.channel_id)),
            message: m,
            terms: s.search.terms(),
            marked: s.location.panel_jump.as_deref() == Some(m.id.as_str()),
            action: None,
        };
        let (channel, id) = (m.channel_id.clone(), m.id.clone());
        views.push(message_card(s, card, p).on_press(move |s: &mut State, tx: &mut Tx| s.jump_from_panel(&channel, &id, tx)));
    }
    views
}

/// A channel's name, with the category or channel it is under.
fn place_view(s: &State, id: &str, p: &Pal) -> El {
    let parent = s.channel(id).and_then(|c| c.parent_id.as_deref()).and_then(|id| s.channel(id));
    row()
        .w_full()
        .pt(sc(8.0))
        .gap(sc(8.0))
        .center_y()
        .child(text(channel_label(s, id)).font(style(14.0, 600.0)).color(p.text).shrink().min_w(0.0).max_lines(1))
        .children(parent.map(|c| text(c.title()).font(style(12.0, 400.0)).color(p.muted).w(0.0).grow(1.0).min_w(0.0).max_lines(1)))
}

pub(in crate::app) fn search_panel(s: &State, p: &Pal) -> El {
    let menu = search::menu_view(s, p);
    let words = |words: &str, color| text(words.to_owned()).font(style(14.0, 500.0)).color(color).w_full().wrap();
    let mut body = col()
        .key("search-results")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .gap(sc(8.0))
        .px(sc(16.0))
        .pb(sc(16.0))
        .scroll(ScrollSpec::default());
    if let Some(error) = s.search.error() {
        body = body.child(words(error, p.danger)).children(s.search.can_retry().then(|| {
            row().child(dialog::button("search-retry", tr("Retry"), dialog::Tone::Plain, p, |s, _| s.search()))
        }));
    }
    let idle = menu.is_none();
    body = body.children(menu);
    if s.search.loading() {
        body = body.child(words(tr("Searching…"), p.muted));
    } else if let Some(results) = s.search.results() {
        body = if results.is_empty() {
            body.child(
                col()
                    .w_full()
                    .items_center()
                    .gap(sc(8.0))
                    .py(sc(32.0))
                    .child(rune::icon(&icons::SEARCH, sc(32.0)).color(p.muted))
                    .child(words(tr("No messages found."), p.text).align(rune::Align::Center))
                    .child(words(tr("Try other words or fewer filters."), p.muted).align(rune::Align::Center)),
            )
        } else {
            body.children(results_view(s, results, p)).children(search::pages_view(s, p))
        };
    } else if idle && s.search.error().is_none() {
        body = body.child(words(tr("Press Enter to search."), p.muted));
    }
    shell::panel_frame(tr("Search messages"), "search-close", tr("Close search"), p)
        .child(row().w_full().px(sc(16.0)).py(sc(12.0)).child(search_box(s, p)))
        .child(search::bar_view(s, p))
        .child(body)
}
