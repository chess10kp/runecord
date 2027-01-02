use super::*;

pub(super) fn cfg_code_size() -> f32 {
    let cfg = crate::config::get();
    sc((cfg.font_size - 1.0).max(10.0))
}

pub(super) fn code_color(kind: markdown::CodeKind, p: &Pal) -> Color {
    match kind {
        markdown::CodeKind::Keyword => p.accent_text,
        markdown::CodeKind::String => p.green,
        markdown::CodeKind::Number => p.danger,
        markdown::CodeKind::Comment => p.muted,
        markdown::CodeKind::Function => p.link,
        markdown::CodeKind::Type if p.outline.is_some() => p.accent_text,
        markdown::CodeKind::Type => p.blurple_hover,
        markdown::CodeKind::Punctuation => p.muted,
    }
}

/// Compact mode's author, drawn as the start of a message's first line so the text wraps under
/// it. Pressing the name opens the profile, as a mention does.
pub(super) struct Lead {
    pub name: String,
    pub color: Color,
    pub user: String,
}

/// Discord markdown as styled, link-aware text.
pub(super) fn markdown_el(s: &State, scope: &str, src: &str, mentions: &[User], p: &Pal) -> El {
    markdown_el_led(s, scope, src, mentions, p, None)
}

/// [`markdown_el`] starting with `lead`, when there is one.
pub(super) fn markdown_el_led(
    s: &State,
    scope: &str,
    src: &str,
    mentions: &[User],
    p: &Pal,
    lead: Option<&Lead>,
) -> El {
    let resolve = |kind: char, id: &str| s.mention_name(kind, id, mentions);
    let (parsed, runs) = markdown::parse(src, &resolve);
    let mut spans = Vec::new();
    let mut strikes = Vec::new();
    let mut links = Vec::new();
    // Markdown ranges move past the author, who is followed by a space.
    let (shown, off) = match lead {
        Some(l) => {
            spans.push(Span::new(0, l.name.len()).color(l.color).weight(600.0));
            links.push(Link::new(0..l.name.len(), format!("mention:@{}", l.user)));
            let shown = if parsed.is_empty() { l.name.clone() } else { format!("{} {parsed}", l.name) };
            (shown, l.name.len() + 1)
        }
        None => (parsed, 0),
    };
    for r in &runs {
        let f = r.flags;
        let (start, end) = (r.start + off, r.end + off);
        let mut sp = Span::new(start, end);
        if s.spoiler_hidden(scope, src, f.spoiler) {
            // Invisible until pressed, links and mentions included.
            spans.push(sp.color(Color::TRANSPARENT).bg(p.muted.alpha(0.55), 3.0));
            let key = reading::spoiler_key(scope, src, f.spoiler);
            links.push(Link::new(start..end, format!("spoiler:{key}")));
            continue;
        }
        if f.spoiler != 0 || f.time {
            sp = sp.bg(p.hover, 3.0);
        }
        if f.bold {
            sp = sp.bold();
        }
        if f.italic {
            sp = sp.italic();
        }
        if f.underline {
            sp = sp.underline(p.body);
        }
        if f.code {
            sp = sp.mono().bg(p.rail, 3.0);
        }
        if f.link {
            sp = sp.color(p.link).underline(p.link);
            let url = r
                .href
                .clone()
                .unwrap_or_else(|| shown[start..end].to_owned());
            links.push(Link::new(start..end, url.clone()).href(url));
        }
        if f.mention {
            let target = r.href.as_deref().unwrap_or("");
            let color = target
                .strip_prefix("mention:&")
                .and_then(|id| s.role(id))
                .filter(|role| role.color != 0)
                .map_or(p.link, |role| p.legible(rgb(role.color)));
            sp = sp.color(color).bg(p.wash(color, 0.18), 1.0).weight(500.0);
            if !target.is_empty() && !target.starts_with("mention:&") {
                links.push(Link::new(start..end, target.to_owned()));
            }
        }
        if f.strike {
            strikes.push((start, end, None));
        }
        spans.push(sp);
    }
    let mut t = rich(shown, spans)
        .font(body_style())
        .color(p.body)
        .w_full()
        .wrap_anywhere();
    let hidden = |r: &markdown::Run| s.spoiler_hidden(scope, src, r.flags.spoiler);
    for r in runs.iter().filter(|r| r.emoji.is_some() && !hidden(r)) {
        let emoji = r.emoji.as_ref().expect("filtered emoji run");
        if let Some(img) = emoji.image_url().and_then(|url| s.assets.images.get(&url)) {
            let size = body_style().size * 1.1;
            t = t.inline_image(
                r.start + off..r.end + off,
                InlineImage::new(img.pixels().clone(), size, size * 0.82, size * 0.18)
                    .label(emoji.label()),
            );
        }
    }
    for l in links {
        t = t.link(l);
    }
    t = t.on_link(|s: &mut State, url: &str, tx: &mut Tx| s.follow_link(url, tx));
    if !strikes.is_empty() {
        t = t.strikes(strikes);
    }
    t
}

pub(super) fn rgb(c: u32) -> Color {
    Color::srgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

pub(super) fn is_web_url(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// A rich embed: colour bar, author/provider, title link, description, fields, media. Media
/// with no text of its own (a bare image, GIF, video or audio link) is drawn without the card.
fn embed_view(s: &State, message: &str, e: &Embed, p: &Pal) -> El {
    if e.is_bare()
        && let Some(media) = embed_media(s, message, e, p)
    {
        return media;
    }
    let mut inner = col().grow(1.0).shrink().gap(sc(6.0)).padding(sc(12.0));
    if let Some(n) = e
        .provider
        .as_ref()
        .and_then(|x| x.name.as_deref())
        .filter(|_| e.author.is_none())
    {
        inner = inner.child(text(n.to_owned()).font(style(12.0, 500.0)).color(p.muted));
    }
    if let Some(n) = e.author.as_ref().and_then(|x| x.name.as_deref()) {
        inner = inner.child(text(n.to_owned()).font(style(13.0, 600.0)).color(p.text));
    }
    if let Some(t) = &e.title {
        let mut title = text(t.clone())
            .font(style(16.0, 700.0))
            .color(if e.url.is_some() { p.link } else { p.text })
            .w_full()
            .wrap();
        if let Some(url) = e.url.clone().filter(|u| is_web_url(u)) {
            title = title
                .link(Link::new(0..t.len(), url.clone()).href(url))
                .on_link(|s: &mut State, u: &str, tx: &mut Tx| s.follow_link(u, tx));
        }
        inner = inner.child(title);
    }
    if let Some(d) = e.description.as_deref().filter(|d| !d.is_empty()) {
        inner = inner.child(markdown_el(s, "embed", d, &[], p));
    }
    for f in &e.fields {
        inner = inner.child(
            col()
                .w_full()
                .gap(sc(2.0))
                .child(
                    text(f.name.clone())
                        .font(style(13.0, 700.0))
                        .color(p.text)
                        .w_full()
                        .wrap(),
                )
                .child(markdown_el(s, "embed", &f.value, &[], p)),
        );
    }
    if let Some(media) = embed_media(s, message, e, p) {
        inner = inner.child(media);
    }
    if let Some(t) = e.footer.as_ref().and_then(|f| f.text.as_deref()) {
        inner = inner.child(text(t.to_owned()).font(style(12.0, 500.0)).color(p.muted));
    }
    let mut card = row()
        .w_full()
        .radius(sc(4.0))
        .fill(p.rail)
        .child(el().w(sc(4.0)).h_full().fill(e.color.map_or(p.hover, rgb)))
        .child(inner);
    // The side thumbnail; a video shows it as its still instead.
    if e.video.is_none()
        && let Some(pixels) = e.thumb_preview_url().and_then(|url| s.assets.images.pixels(&url))
    {
        card = card.child(
            col().padding(sc(12.0)).child(
                el().size(sc(72.0), sc(72.0))
                    .radius(sc(4.0))
                    .pixels_fit(&pixels, SurfaceFit::Fit),
            ),
        );
    }
    el().w_full().max_w(sc(520.0)).child(card)
}

/// Message text (Discord markdown) followed by its attachments.
pub(super) fn message_body(s: &State, m: &Message, p: &Pal) -> El {
    message_body_led(s, m, p, None)
}

/// [`message_body`] whose first line starts with compact mode's author.
pub(super) fn message_body_led(s: &State, m: &Message, p: &Pal, lead: Option<&Lead>) -> El {
    if let Some(e) = s.composing.editing().filter(|e| e.id == m.id) {
        let input = text_input(&e.edit, body_style())
            .key("edit-input")
            .label(tr("Edit message"))
            .color(p.text)
            .w_full()
            .padding(sc(10.0))
            .on_edit(|s: &mut State| s.composing.edit_box())
            .on_submit(|s: &mut State, tx: &mut Tx| s.commit_edit(tx));
        let mut field = col().w_full().radius(sc(6.0)).fill(p.composer);
        for a in m.attachments.iter().filter(|a| !e.removed.contains(&a.id)) {
            let id = a.id.clone();
            field = field.child(
                row()
                    .key(format!("edit-file-{id}"))
                    .w_full()
                    .gap(sc(8.0))
                    .padding(sc(10.0))
                    .child(col().w(0.0).grow(1.0).min_w(0.0).child(media::edit_preview(s, m, a, p)))
                    .child(
                        el().key(format!("edit-remove-{id}"))
                            .role("button")
                            .label(tf!("Remove {name}", name = a.shown_name()))
                            .help(tr("Remove"))
                            .focusable(true)
                            .size(sc(28.0), sc(28.0))
                            .center()
                            .radius(sc(4.0))
                            .fill(p.hover)
                            .reacts(p.selected)
                            .child(text("✕").font(style(13.0, 600.0)).color(p.text))
                            .on_press(move |s: &mut State| {
                                s.composing.drop_edit_file(id.clone());
                            }),
                    ),
            );
        }
        let id = m.id.clone();
        let hints = row()
            .w_full()
            .flex_wrap()
            .gap(sc(10.0))
            .center_y()
            .child(
                text(tr("Enter to save · Esc to cancel"))
                    .font(style(12.0, 400.0))
                    .color(p.muted),
            )
            .child(
                el().key("edit-delete")
                    .role("button")
                    .label(tr("Delete message"))
                    .focusable(true)
                    .px(sc(4.0))
                    .radius(sc(3.0))
                    .reacts(p.wash_hover(p.danger, 0.2))
                    .child(text(tr("Delete message")).font(style(12.0, 600.0)).color(p.danger))
                    .on_press(move |s: &mut State, tx: &mut Tx| s.ask_delete_message(&id, tx)),
            );
        let lead = lead.map(|l| markdown_el_led(s, &m.id, "", &[], p, Some(l)));
        return col().w_full().gap(sc(4.0)).children(lead).child(field.child(input)).child(hints);
    }
    if m.kind == 21
        && let Some(starter) = m.referenced_message.as_deref()
    {
        return message_body_led(s, starter, p, lead);
    }
    // A notice's text is in its own line.
    let (content, embeds) = if m.is_notice() && m.kind != 24 {
        ("", &[][..])
    } else {
        (m.content.as_str(), m.embeds.as_slice())
    };
    let mut body = col()
        .w_full()
        .gap(sc(4.0))
        .children(reading::prose_led(s, &m.id, content, &m.mentions, p, lead));
    if m.is_loading() && m.content.is_empty() && m.embeds.is_empty() && m.attachments.is_empty() {
        body = body.child(
            text(tf!("{display} is thinking…", display = m.author.display()))
                .font(style(14.0, 400.0))
                .color(p.muted),
        );
    }
    body = body.children(content::parts(s, m, p));
    let carded = gifts::embedded(m);
    for e in embeds.iter().enumerate().filter(|(i, e)| !e.is_empty() && !carded.contains(i)).map(|(_, e)| e) {
        let covered = e.url.as_deref().and_then(|url| s.spoilered_link(&m.id, content, url));
        body = body.child(match covered {
            Some(key) => reading::cover(key, p),
            None => embed_view(s, &m.id, e, p),
        });
    }
    body = body.children(components::view::message_components(s, m, p));
    body = body.children(servers::invites::cards(s, m, p));
    body = body.children(gifts::cards(s, m, p));
    if !m.reactions.is_empty() {
        let mut chips = row().gap(sc(6.0));
        for r in &m.reactions {
            let (id, emoji) = (m.id.clone(), r.emoji.clone());
            let glyph = match r.emoji.image_url().and_then(|u| s.assets.images.get(&u)) {
                Some(img) => el()
                    .size(sc(18.0), sc(18.0))
                    .pixels_fit(img.pixels(), SurfaceFit::Fit),
                None => text(r.emoji.label()).font(style(15.0, 500.0)).color(p.text),
            };
            let mut chip = keyed(outlined(row(), p))
                .key(format!("react-{}-{}", m.id, r.emoji.api_key()))
                .role("button")
                .label(tf!("React {label}", label = r.emoji.label()))
                .a11y_value(r.count.to_string())
                .checked(r.me || r.me_burst)
                .h(sc(26.0))
                .px(sc(8.0))
                .gap(sc(6.0))
                .center_y()
                .radius(sc(6.0))
                .fill(if r.me || r.me_burst { p.wash(p.blurple, 0.25) } else { p.hover })
                .border(1.0, reactions::burst_color(r).unwrap_or(if r.me || r.me_burst { p.blurple } else { Color::TRANSPARENT }))
                .reacts(p.selected)
                .child(glyph)
                .children((r.count_details.burst > 0).then(|| text("✦").font(style(12.0, 700.0)).color(reactions::burst_color(r).unwrap_or(p.link))))
                .child(
                    text(r.count.to_string())
                        .font(style(13.0, 600.0))
                        .color(if r.me { p.link } else { p.muted }),
                );
            // Anyone may join a reaction that is already there.
            if !s.is_closed_channel() {
                chip = chip.on_press(move |s: &mut State| s.toggle_reaction(&id, &emoji));
            }
            chips = chips.child(reactions::chip_details(s, chip, &m.id, r));
        }
        body = body.child(chips);
    }
    if m.edited_timestamp.is_some() {
        body = body.child(text(tr("(edited)")).font(style(11.0, 400.0)).color(p.muted));
    }
    body = body.children(m.attachments.iter().map(|a| media::attachment_view(s, m, a, p)));
    if s.composing.emoji_picker
        .as_ref()
        .is_some_and(|picker| picker.message.as_deref() == Some(m.id.as_str()))
    {
        body = body.child(composing::emoji::picker_view(s, p));
    }
    if m.is_ephemeral() {
        body = body.child(ephemeral_footer(m, p));
    }
    body
}
