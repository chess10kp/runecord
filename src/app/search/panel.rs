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
        self.location.panel = Some(ChannelPanel::Search);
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

pub(in crate::app) fn result_snippet(m: &Message) -> String {
    if let Some(summary) = content::summary(m) {
        return summary;
    }
    let snippet: String = m
        .content
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(180)
        .collect();
    if snippet.is_empty() {
        if !m.attachments.is_empty() {
            tr("Attachment").into()
        } else if !m.embeds.is_empty() {
            tr("Embed").into()
        } else {
            tr("(no text)").into()
        }
    } else {
        snippet
    }
}

pub(in crate::app) fn search_panel(s: &State, p: &Pal) -> El {
    let dm_search = s.location.guild.as_deref() == Some(DMS);
    let input = text_input(s.search.query(), body_style())
        .key("search-input")
        .label(tr("Search messages"))
        .placeholder(
            if dm_search {
                tr("Search this conversation").to_owned()
            } else if s.search.in_channel() {
                let title = s.current_channel().map(Channel::title).unwrap_or_default();
                tf!("Search #{title}", title = title)
            } else {
                tr("Search this server").to_owned()
            },
            p.muted,
        )
        .color(p.text)
        .grow(1.0)
        .h(sc(42.0))
        .padding(sc(12.0))
        .on_edit(|s: &mut State| s.search.query_mut())
        .on_input_change(|s: &mut State, _: &mut Tx| search::input_changed(s))
        .on_submit(|s: &mut State, _: &mut Tx| s.search());
    let form = row().w_full().gap(sc(8.0)).center_y().child(input).child(
        el().key("search-submit")
            .role("button")
            .label(tr("Search"))
            .h(sc(42.0))
            .px(sc(14.0))
            .center()
            .radius(sc(5.0))
            .fill(p.blurple)
            .hover(p.blurple_hover)
            .child(text(tr("Search")).font(style(14.0, 600.0)).color(Color::WHITE))
            .on_press(|s: &mut State| s.search()),
    );
    let mut body = col()
        .key("search-results")
        .w_full()
        .grow(1.0)
        .shrink()
        .gap(sc(6.0))
        .padding(sc(16.0))
        .scroll(ScrollSpec::default());
    if s.search.loading() {
        body = body.child(
            text(tr("Searching…"))
                .font(style(14.0, 500.0))
                .color(p.muted)
                .padding(sc(8.0)),
        );
    } else if let Some(error) = s.search.error() {
        body = body.child(
            text(error.to_owned())
                .font(style(14.0, 500.0))
                .color(p.danger)
                .w_full()
                .wrap()
                .padding(sc(8.0)),
        );
    } else if let Some(results) = s.search.results() {
        if results.is_empty() {
            body = body.child(
                text(tr("No messages found."))
                    .font(style(14.0, 400.0))
                    .color(p.muted)
                    .padding(sc(8.0)),
            );
        }
        let guild = s.location.guild.clone().unwrap_or_default();
        for m in results {
            let channel = m.channel_id.clone();
            let id = m.id.clone();
            let guild_for_jump = guild.clone();
            body = body.child(
                col()
                    .key(format!("search-result-{}", m.id))
                    .role("button")
                    .label(tf!("{display} in {channel_id}", display = m.author.display(), channel_id = channel_label(s, &m.channel_id)))
                    .w_full()
                    .gap(sc(4.0))
                    .padding(sc(12.0))
                    .radius(sc(6.0))
                    .fill(p.panel)
                    .hover(p.hover)
                    .child(
                        row()
                            .w_full()
                            .flex_wrap()
                            .gap(sc(8.0))
                            .center_y()
                            .child(
                                text(m.author.display().to_owned())
                                    .font(style(14.0, 600.0))
                                    .color(p.text)
                                    .grow(1.0),
                            )
                            .child(
                                text(channel_label(s, &m.channel_id))
                                    .font(style(12.0, 500.0))
                                    .color(p.link),
                            )
                            .child(
                                text(format!("{} · {}", m.date_label(), m.clock()))
                                    .font(style(11.0, 400.0))
                                    .color(p.muted),
                            ),
                    )
                    .child(
                        text(result_snippet(m))
                            .font(style(14.0, 400.0))
                            .color(p.body)
                            .w_full()
                            .wrap(),
                    )
                    .on_press(move |s: &mut State, _: &mut Tx| {
                        s.jump_to_message(&channel, &id, Some(&guild_for_jump))
                    }),
            );
        }
    } else {
        body = body.child(
            text(if dm_search {
                tr("Search messages in this conversation. Search runs only when you submit the query.")
            } else if s.search.in_channel() {
                tr("Search messages in this channel. Search runs only when you submit the query.")
            } else {
                tr("Search messages across this server. Search runs only when you submit the query.")
            })
            .font(style(14.0, 400.0))
            .color(p.muted)
            .w_full()
            .wrap()
            .padding(sc(8.0)),
        );
    }
    col()
        .w_full()
        .grow(1.0)
        .shrink()
        .child(
            row()
                .w_full()
                .h(sc(48.0))
                .px(sc(16.0))
                .gap(sc(8.0))
                .center_y()
                .child(
                    text(tr("Search messages"))
                        .font(style(16.0, 700.0))
                        .color(p.text)
                        .grow(1.0),
                )
                .child(
                    el().key("search-close")
                        .role("button")
                        .label(tr("Close search"))
                        .h(sc(28.0))
                        .px(sc(10.0))
                        .center()
                        .radius(sc(4.0))
                        .hover(p.hover)
                        .child(text(tr("Close")).font(style(13.0, 500.0)).color(p.muted))
                        .on_press(|s: &mut State| s.close_panel()),
                ),
        )
        .child(divider(p.edge))
        .child(row().w_full().px(sc(16.0)).py(sc(12.0)).child(form))
        .child(search::toolbar_view(s, p))
        .child(body)
}
