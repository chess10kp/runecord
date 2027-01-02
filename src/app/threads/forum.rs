//! Forum tags, sorting, previews and the post form's tags and files.

use super::*;
use crate::model::ForumTag;

/// How a forum is shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::app) struct View {
    /// Posts with any of these tags; all posts when empty.
    tags: HashSet<String>,
    by_creation: Option<bool>,
    gallery: Option<bool>,
}

/// The forum refuses posts without a tag.
const NEEDS_TAG: u64 = 1 << 4;
/// A post kept on top.
const PINNED: u64 = 1 << 1;
/// Between cards, before scale.
const GAP: f32 = 8.0;
/// The narrowest gallery card, before scale.
const CARD_MIN: f32 = 210.0;
/// Tags a card names before it only counts them.
const TAGS_SHOWN: usize = 3;

impl State {
    /// Whether posts sort by creation, and whether they show as a gallery.
    fn forum_look(&self, forum: &Channel) -> (bool, bool) {
        let v = self.thread_tools.forums.get(&forum.id);
        (
            v.and_then(|v| v.by_creation).unwrap_or(forum.default_sort_order == Some(1)),
            // Media channels are galleries unless told otherwise.
            v.and_then(|v| v.gallery).unwrap_or(forum.default_forum_layout == 2 || forum.kind == 16),
        )
    }

    /// The forum's active posts as asked for: pinned first, filtered and sorted.
    pub(in crate::app) fn listed_posts(&self, forum: &Channel) -> Vec<&Channel> {
        let tags = self.thread_tools.forums.get(&forum.id).map(|v| &v.tags);
        let mut list: Vec<&Channel> = self
            .thread_tools
            .active(&forum.id)
            .iter()
            .filter(|t| tags.is_none_or(|tags| tags.is_empty() || t.applied_tags.iter().any(|a| tags.contains(a))))
            .collect();
        if self.forum_look(forum).0 {
            list.sort_by(|a, b| snowflake_cmp(&b.id, &a.id));
        }
        list.sort_by_key(|t| t.flags & PINNED == 0);
        list
    }

    /// Tags to offer; moderated ones only with permission.
    pub(in crate::app) fn tag_choices(&self, forum: &Channel, on: &dyn Fn(&str) -> bool) -> Vec<(String, String, bool)> {
        let all = self.can(&forum.id, perm::MANAGE_THREADS);
        forum
            .available_tags
            .iter()
            .filter(|t| all || !t.moderated)
            .map(|t| (t.id.clone(), tag_label(t), on(&t.id)))
            .collect()
    }

    /// Why the post's tags aren't acceptable, if so.
    pub(in crate::app) fn tag_error(&self) -> Option<&'static str> {
        let forum = self.current_channel()?;
        let n = self.thread_tools.post.tags.len();
        if n > 5 {
            Some(tr("Choose at most 5 tags."))
        } else if n == 0 && forum.flags & NEEDS_TAG != 0 {
            Some(tr("This forum wants at least one tag."))
        } else {
            None
        }
    }

    fn starter(&self, post: &str) -> Option<&Message> {
        self.thread_tools.starters.get(post)?.as_ref()
    }

    /// The posts on screen changed: their previews are asked for together.
    fn see_posts(&mut self, seen: HashSet<String>) {
        if self.thread_tools.visible_posts != seen {
            self.thread_tools.visible_posts = seen;
            self.request_starters();
        }
    }

    /// Ways to order and show the posts, those in use checked.
    fn forum_menu(&self, forum: &str) -> Vec<MenuItem> {
        let Some(c) = self.channel(forum) else { return Vec::new() };
        let (created, gallery) = self.forum_look(c);
        let item = |on: bool, label: &str, change: fn(&mut View)| {
            let id = forum.to_owned();
            let label = if on { format!("✓ {label}") } else { label.to_owned() };
            MenuItem::new(label, move |s, _| change(s.thread_tools.forums.entry(id.clone()).or_default()))
        };
        vec![
            item(!created, tr("Sort by recent activity"), |v| v.by_creation = Some(false)),
            item(created, tr("Sort by date posted"), |v| v.by_creation = Some(true)),
            MenuItem::Separator,
            item(!gallery, tr("View as list"), |v| v.gallery = Some(false)),
            item(gallery, tr("View as gallery"), |v| v.gallery = Some(true)),
        ]
    }

    /// Fetches the first messages of the forum posts on screen, for previews.
    pub(super) fn request_starters(&mut self) {
        let Some(forum) = self.current_channel().filter(|c| c.is_forum()) else { return };
        let id = forum.id.clone();
        let tools = &self.thread_tools;
        let new: Vec<String> = tools
            .active(&id)
            .iter()
            .map(|t| &t.id)
            .filter(|t| tools.visible_posts.contains(*t) && !tools.starters_asked.contains(*t))
            .take(100)
            .cloned()
            .collect();
        if new.is_empty() || self.session.me.is_none() {
            return;
        }
        self.thread_tools.starters_asked.extend(new.iter().cloned());
        self.call(Request::post(format!("/channels/{id}/post-data"), json!({"thread_ids": new})), |s, result, _| {
            // Previews are extra: a failure leaves the titles.
            let Ok(v) = result else { return };
            for (id, data) in v["threads"].as_object().into_iter().flatten() {
                let message: Option<Message> = serde_json::from_value(data["first_message"].clone()).ok();
                if let Some(author) = message.as_ref().map(|m| m.author.clone()) {
                    s.thread_tools.set_starter_author(id, author);
                }
                s.thread_tools.starters.insert(id.clone(), message);
            }
        });
    }

    fn post_picture(&self, post: &str) -> Option<String> {
        message_picture(self.starter(post)?)
    }

    pub(in crate::app) fn pick_post_files(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions { title: tr("Attach files to the post").into(), ..Default::default() };
        tx.open_files(options, |s: &mut State, result, _| match result {
            Ok(Some(paths)) => s.add_attachment_paths(paths),
            Ok(None) => {}
            Err(e) => s.overlays.notice = Some(tf!("File picker failed: {e}", e = e)),
        });
    }
}

fn tag_label(t: &crate::model::ForumTag) -> String {
    match t.emoji_name.as_deref().filter(|_| t.emoji_id.is_none()) {
        Some(e) => format!("{e} {}", t.name),
        None => t.name.clone(),
    }
}

/// A tag's own server emoji, which its label can't hold.
fn tag_mark(s: &State, t: &ForumTag) -> Option<El> {
    let emoji = Emoji { id: Some(t.emoji_id.clone()?), name: t.emoji_name.clone(), animated: false };
    let url = emoji.image_url()?;
    let frame = el().key(format!("tag-emoji-{}", t.id)).size(sc(14.0), sc(14.0));
    let frame = match s.assets.images.get(&url) {
        Some(img) => frame.pixels_fit(img.pixels(), SurfaceFit::Fit),
        None => frame,
    };
    Some(composing::emoji::wanting(frame, url))
}

fn chip(key: String, mark: Option<El>, label: String, on: bool, p: &Pal, press: impl Fn(&mut State) + 'static) -> El {
    row()
        .key(key)
        .role("checkbox")
        .label(label.clone())
        .checked(on)
        .focusable(true)
        .h(sc(26.0))
        .max_w_full()
        .px(sc(10.0))
        .gap(sc(6.0))
        .center_y()
        .radius(sc(13.0))
        .fill(if on { p.blurple } else { p.hover })
        .hover(if on { p.blurple_hover } else { p.selected })
        .children(mark)
        .child(text(label).font(style(12.0, 600.0)).color(if on { Color::WHITE } else { p.text }).shrink().min_w(0.0).max_lines(1))
        .on_press(press)
}

/// How posts are ordered and shown, the way to write one, and the tags to filter by.
pub(in crate::app) fn toolbar(s: &State, forum: &Channel, p: &Pal) -> El {
    let view = s.thread_tools.forums.get(&forum.id);
    let id = forum.id.clone();
    let controls = row()
        .w_full()
        .gap(sc(8.0))
        .center_y()
        .child(icons::tool_button("forum-view", tr("Sort and view"), &icons::SORT, false, p, move |s, tx| {
            let at = tx.press_point().map_or(rune::PointerPress { x: 340.0, y: 120.0 }, |p| p.window());
            s.open_menu(at, s.forum_menu(&id))
        }))
        .child(el().grow(1.0))
        .child(button("forum-new-post", tr("New post"), Tone::Primary, p, |s, tx| {
            s.start_forum_post();
            tx.focus_when_shown("forum-post-title", false);
        }));
    let chips = forum.available_tags.iter().map(|t| {
        let on = view.is_some_and(|v| v.tags.contains(&t.id));
        let (f, id) = (forum.id.clone(), t.id.clone());
        chip(format!("filter-{}", t.id), tag_mark(s, t), tag_label(t), on, p, move |s| {
            let tags = &mut s.thread_tools.forums.entry(f.clone()).or_default().tags;
            if !tags.remove(&id) {
                tags.insert(id.clone());
            }
        })
    });
    col()
        .w_full()
        .px(sc(16.0))
        .pt(sc(12.0))
        .pb(sc(8.0))
        .gap(sc(8.0))
        .child(controls)
        .children((!forum.available_tags.is_empty()).then(|| row().w_full().flex_wrap().gap(sc(6.0)).children(chips)))
}

/// Why no posts are listed, and what to do about it.
pub(in crate::app) fn empty_view(s: &State, forum: &Channel, p: &Pal) -> El {
    let id = forum.id.clone();
    let (words, action) = if !s.thread_tools.active(&forum.id).is_empty() {
        let clear = button("forum-clear-tags", tr("Clear filters"), Tone::Plain, p, move |s, _| {
            s.thread_tools.forums.entry(id.clone()).or_default().tags.clear()
        });
        (tr("No posts match these tags."), clear)
    } else {
        let words = if s.thread_tools.forum_loaded(&forum.id) {
            tr("No active posts in this forum.")
        } else {
            tr("Posts have not been loaded yet.")
        };
        (words, button("forum-refresh", tr("Refresh posts"), Tone::Plain, p, move |s, _| s.fetch_forum(&id)))
    };
    col()
        .w_full()
        .items_center()
        .gap(sc(12.0))
        .px(sc(24.0))
        .py(sc(48.0))
        .child(rune::icon(&icons::THREADS, sc(40.0)).color(p.muted))
        .child(text(words).font(style(16.0, 600.0)).color(p.text).w_full().align(rune::Align::Center).wrap())
        .child(action)
}

/// Tags to put on the post being written, and its files.
pub(in crate::app) fn post_extras(s: &State, forum: &Channel, p: &Pal) -> Vec<El> {
    let picked = &s.thread_tools.post.tags;
    let choices = s.tag_choices(forum, &|id| picked.contains(id));
    let mut out = Vec::new();
    if !choices.is_empty() {
        out.push(row().w_full().flex_wrap().gap(sc(6.0)).children(choices.into_iter().map(|(id, label, on)| {
            chip(format!("post-tag-{id}"), None, label, on, p, move |s| {
                if !s.thread_tools.post.tags.remove(&id) {
                    s.thread_tools.post.tags.insert(id.clone());
                }
            })
        })));
    }
    out.extend(composer_attachments(s, p));
    if s.can(&forum.id, perm::ATTACH_FILES) {
        out.push(row().child(button("post-attach", tr("Attach files"), Tone::Plain, p, |s, tx| s.pick_post_files(tx))));
    }
    out
}

/// The tags of a post, then how many more it has.
fn tags_view(s: &State, forum: &Channel, t: &Channel, p: &Pal) -> Option<El> {
    let tags: Vec<&ForumTag> = t.applied_tags.iter().filter_map(|id| forum.available_tags.iter().find(|tag| tag.id == *id)).collect();
    let small = |mark: Option<El>, label: String| {
        row()
            .h(sc(20.0))
            .max_w_full()
            .px(sc(8.0))
            .gap(sc(4.0))
            .center_y()
            .radius(sc(10.0))
            .fill(p.rail)
            .children(mark)
            .child(text(label).font(style(11.0, 600.0)).color(p.text).shrink().min_w(0.0).max_lines(1))
    };
    let more = tags.len().saturating_sub(TAGS_SHOWN);
    (!tags.is_empty()).then(|| {
        row()
            .w_full()
            .flex_wrap()
            .gap(sc(4.0))
            .children(tags.iter().take(TAGS_SHOWN).map(|tag| small(tag_mark(s, tag), tag_label(tag))))
            .children((more > 0).then(|| small(None, format!("+{more}"))))
    })
}

/// Who started a post and its first words, as far as they are known.
fn preview_view(s: &State, t: &Channel, lines: usize, p: &Pal) -> El {
    let (words, name) = match s.thread_tools.starters.get(&t.id) {
        Some(Some(m)) => {
            let name = format!("{}:", s.name_here(&m.author));
            (format!("{name} {}", plain_text(s, m)), name.len())
        }
        Some(None) => (tr("The original message was deleted.").to_owned(), 0),
        None => (tf!("Started by {thread_author}", thread_author = thread_author(s, t)), 0),
    };
    let bold = (name > 0).then(|| Span::new(0, name).weight(600.0).color(p.body)).into_iter().collect();
    rich(words, bold).font(style(13.0, 400.0)).color(p.muted).w_full().wrap_anywhere().max_lines(lines)
}

/// A post as a card: in the list its picture is beside the words, in a gallery of cards `width`
/// wide it is on top.
fn post_card(s: &State, forum: &Channel, t: &Channel, width: Option<f32>, p: &Pal) -> El {
    let unread = s.unread.is_unread(&t.id);
    let meta = t.thread_metadata.clone().unwrap_or_default();
    // The order says which time matters.
    let at = if s.forum_look(forum).0 { &t.id } else { t.last_message_id.as_ref().unwrap_or(&t.id) };
    let ago = people::profile::made(at).map(|at| markdown::relative(at.timestamp() - chrono::Utc::now().timestamp()));
    let marks = [(t.flags & PINNED != 0, tr("Pinned")), (meta.locked, tr("Locked")), (meta.archived, tr("Archived"))];
    let facts: Vec<String> = ago.into_iter().chain(marks.into_iter().filter(|m| m.0).map(|m| m.1.to_owned())).collect();
    let small = |words: String| text(words).font(style(12.0, 500.0)).color(p.muted);
    let facts_view = row()
        .w_full()
        .flex_wrap()
        .gap(sc(6.0))
        .center_y()
        .children(t.message_count.map(|n| {
            row()
                .gap(sc(4.0))
                .center_y()
                .child(rune::icon(&icons::MESSAGE, sc(14.0)).color(if unread { p.text } else { p.muted }))
                .child(small(n.to_string()))
        }))
        .child(small(facts.join(" · ")));
    let title = row()
        .w_full()
        .gap(sc(8.0))
        .center_y()
        .children(unread.then(|| el().size(sc(8.0), sc(8.0)).radius(sc(4.0)).fill(p.text)))
        .child(
            text(t.title())
                .font(style(16.0, if unread { 700.0 } else { 600.0 }))
                .color(if unread { p.text } else { p.body })
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .wrap_anywhere()
                .max_lines(2),
        );
    let picture = s.post_picture(&t.id);
    let words = col().gap(sc(6.0)).children(tags_view(s, forum, t, p)).child(title);
    let card = match width {
        None => row()
            .w_full()
            .padding(sc(12.0))
            .gap(sc(12.0))
            .center_y()
            .child(words.w(0.0).grow(1.0).min_w(0.0).child(preview_view(s, t, 2, p)).child(facts_view))
            .children(picture.map(|url| wanted_picture(s, url, p).size(sc(72.0), sc(72.0)))),
        Some(width) => {
            let pictured = picture.is_some();
            // Without a picture, more of the message takes its place.
            let top = match picture {
                Some(url) => wanted_picture(s, url, p).w_full().h(sc(130.0)),
                None => el().w_full().h(sc(130.0)).padding(sc(12.0)).radius(sc(8.0)).fill(p.panel).child(preview_view(s, t, 6, p)),
            };
            col().w(sc(width)).child(top).child(
                words.w_full().padding(sc(12.0)).children(pictured.then(|| preview_view(s, t, 1, p))).child(facts_view),
            )
        }
    };
    let mut label = vec![t.title()];
    label.extend(t.message_count.map(|count| tf!("{count} messages", count = count)));
    label.extend(facts);
    let (id, menu) = (t.id.clone(), t.id.clone());
    card.key(format!("forum-post-{}", t.id))
        .role("button")
        .label(label.join(", "))
        .focusable(true)
        .radius(sc(8.0))
        .fill(p.composer)
        .hover(p.selected)
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&id, tx))
        .on_secondary_press(move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.channel_menu(&menu)))
}

/// How many gallery cards fit next to each other in a pane `room` wide, and how wide each gets.
fn gallery_cells(room: f32) -> (usize, f32) {
    let inner = room - 32.0;
    let across = ((inner + GAP) / (CARD_MIN + GAP)).floor().max(1.0);
    // A point less than fits, so that rounding never pushes the last card out.
    (across as usize, (inner - GAP * (across - 1.0)) / across - 1.0)
}

/// The listed posts as cards, built as they come near the screen. `room` is the pane's width
/// before scale.
pub(in crate::app) fn posts_view(s: &State, forum: &Channel, posts: &[&Channel], room: f32, p: &Pal) -> El {
    let cells = s.forum_look(forum).1.then(|| gallery_cells(room));
    let (across, width) = cells.map_or((1, None), |(across, width)| (across, Some(width)));
    let ids: Rc<[String]> = posts.iter().map(|t| t.id.clone()).collect();
    let (keys, shown, colors, forum) = (ids.clone(), ids.clone(), p.clone(), forum.id.clone());
    col()
        .key("forum-rows")
        .w_full()
        .px(sc(16.0))
        .pb(sc(16.0))
        .gap(sc(GAP))
        .growth(rune::GrowthSpec::default())
        .virtual_rows(
            ids.len().div_ceil(across),
            sc(if width.is_some() { 250.0 } else { 120.0 }),
            move |_: &State, i| format!("forum-row-{}", keys[i * across]).into(),
            move |s: &State, i| {
                let Some(forum) = s.channel(&forum) else { return el() };
                let active = s.thread_tools.active(&forum.id);
                let posts = ids[i * across..].iter().take(across).filter_map(|id| active.iter().find(|t| t.id == *id));
                row().w_full().gap(sc(GAP)).children(posts.map(|t| post_card(s, forum, t, width, &colors)))
            },
        )
        .on_visible_rows(move |s: &mut State, rows| {
            let end = (rows.end * across).min(shown.len());
            s.see_posts(shown.get(rows.start * across..end).unwrap_or_default().iter().cloned().collect());
            false
        })
}

/// A message id from this long ago.
fn minutes_ago(minutes: i64) -> String {
    let ms = chrono::Utc::now().timestamp_millis() - 1_420_070_400_000 - minutes * 60_000;
    ((ms as u64) << 22).to_string()
}

pub(in crate::app) fn scene_forum(s: &mut State) {
    scene_main(s);
    let tag = |id: &str, name: &str, emoji: &str| ForumTag { id: id.into(), name: name.into(), emoji_name: Some(emoji.into()), ..Default::default() };
    let forum = Channel {
        id: "30".into(),
        kind: 15,
        name: Some("help-and-support".into()),
        parent_id: Some("10".into()),
        topic: Some("Ask questions and share answers.".into()),
        position: 3,
        available_tags: vec![tag("tag-q", "Question", "❓"), tag("tag-b", "Bug", "🐛"), tag("tag-i", "Idea", "💡")],
        ..Default::default()
    };
    s.channels.upsert("100", forum);
    let thread = |id: &str, name: &str, owner: &str, last: String, count: u32, tags: &[&str]| Channel {
        id: id.into(),
        kind: 11,
        name: Some(name.into()),
        parent_id: Some("30".into()),
        owner_id: Some(owner.into()),
        last_message_id: Some(last),
        message_count: Some(count),
        member_count: Some(4),
        applied_tags: tags.iter().map(|t| t.to_string()).collect(),
        thread_metadata: Some(ThreadMetadata {
            locked: id == "32",
            ..Default::default()
        }),
        starter_author: Some(demo_user(owner, if owner == "9" { "Bob" } else { "Cleo" })),
        ..Default::default()
    };
    s.thread_tools.active.insert(
        "30".into(),
        vec![
            thread("32", "Renderer crashes on launch", "8", minutes_ago(5), 3, &["tag-b", "tag-q"]),
            thread("31", "How do I load a texture?", "9", minutes_ago(190), 8, &["tag-q"]),
        ],
    );
    let picture = s.timeline.messages["20"][4].attachments[..1].to_vec();
    for (id, author, content, attachments) in [
        ("31", demo_user("9", "Bob"), "What's the expected URL shape for textures?", picture),
        ("32", demo_user("8", "Cleo"), "It **closes** right after the window shows. The log ends at `device lost`, and the same build works on another machine.", vec![]),
    ] {
        let first = Message { id: id.into(), channel_id: id.into(), author, content: content.into(), attachments, ..Default::default() };
        s.thread_tools.starters.insert(id.into(), Some(first));
    }
    s.thread_tools.forum_loaded.insert("30".into());
    s.unread.set_unread("32");
    s.location.channel = Some("30".into());
    s.composing.take_reply();
}

/// Long titles and tags, a pinned post, and posts whose first message is deleted or unknown.
pub(in crate::app) fn scene_forum_long(s: &mut State) {
    scene_forum(s);
    let long = "a tag with a name far longer than most servers would ever give one";
    let tags = ["one", "two", "three", long];
    let mut forum = s.channel("30").expect("scene forum").clone();
    forum.available_tags.extend(tags.iter().enumerate().map(|(i, name)| ForumTag { id: format!("tag-{i}"), name: (*name).into(), ..Default::default() }));
    s.channels.upsert("100", forum);
    let template = s.thread_tools.active("30")[0].clone();
    let post = |id: &str, name: &str, ago: i64, flags: u64, tags: &[&str]| Channel {
        id: id.into(),
        name: Some(name.into()),
        last_message_id: Some(minutes_ago(ago)),
        flags,
        applied_tags: tags.iter().map(|t| t.to_string()).collect(),
        thread_metadata: None,
        ..template.clone()
    };
    let wordy = "Is there any way to keep the texture atlas from being rebuilt every single time a window moves between two screens with different scales?";
    for thread in [
        post("33", wordy, 20, 0, &["tag-3", "tag-q", "tag-0", "tag-1", "tag-2"]),
        post("34", "Read this first", 60 * 24 * 40, PINNED, &[]),
        post("35", "Pneumonoultramicroscopicsilicovolcanoconiosis-and-other-unbroken-words", 60 * 30, 0, &["tag-i"]),
    ] {
        s.thread_tools.upsert(thread);
    }
    s.thread_tools.starters.insert("34".into(), None);
}

/// Tags picked that no post has.
pub(in crate::app) fn scene_forum_filtered(s: &mut State) {
    scene_forum(s);
    s.thread_tools.forums.entry("30".into()).or_default().tags.insert("tag-i".into());
}

pub(in crate::app) fn scene_forum_loading(s: &mut State) {
    scene_forum(s);
    s.thread_tools.load_forum("30", vec![]);
    s.thread_tools.start_forum_load("30", 0.0);
}

pub(in crate::app) fn scene_gallery(s: &mut State) {
    scene_forum_long(s);
    s.thread_tools.forums.entry("30".into()).or_default().gallery = Some(true);
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    #[test]
    fn posts_filter_by_tag_and_sort_by_creation() {
        let (mut s, mut rx) = testing::state();
        let forum = json!({"id": "30", "type": 15, "name": "f", "flags": 16, "available_tags": [{"id": "a", "name": "A"}, {"id": "m", "name": "M", "moderated": true}]});
        let forum: Channel = serde_json::from_value(forum).unwrap();
        s.channels.upsert("100", forum.clone());
        for (id, last, tags) in [("41", "99", json!(["a"])), ("42", "50", json!([])), ("43", "60", json!(["a"]))] {
            s.note_thread(&json!({"id": id, "type": 11, "parent_id": "30", "name": id, "last_message_id": last, "applied_tags": tags}));
        }
        let ids = |s: &State| s.listed_posts(&forum).iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&s), ["41", "43", "42"]);
        s.thread_tools.forums.entry("30".into()).or_default().by_creation = Some(true);
        assert_eq!(ids(&s), ["43", "42", "41"]);
        s.thread_tools.forums.entry("30".into()).or_default().tags.insert("a".into());
        assert_eq!(ids(&s), ["43", "41"]);
        s.location.channel = Some("30".into());
        assert!(s.tag_error().is_some(), "this forum requires a tag");
        s.thread_tools.post.tags.insert("a".into());
        assert!(s.tag_error().is_none());
        s.request_starters();
        assert!(testing::next_call(&mut rx).is_none(), "nothing is on screen");
        s.thread_tools.visible_posts.extend(["41".to_owned(), "42".to_owned()]);
        s.request_starters();
        s.request_starters();
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.path.as_str(), r.body.unwrap()["thread_ids"].as_array().unwrap().len()), ("/channels/30/post-data", 2));
        assert!(testing::next_call(&mut rx).is_none());
        let first = json!({"id": "41", "channel_id": "41", "content": "hi", "author": {"id": "9", "username": "bob"}, "timestamp": "2026-12-20T05:59:03+00:00",
            "attachments": [{"id": "1", "filename": "a.png", "url": "https://cdn.discordapp.com/a.png", "content_type": "image/png", "width": 10, "height": 10}]});
        s.answer_call(id, Ok(json!({"threads": {"41": {"first_message": first}, "42": {"first_message": null}}})), &mut Tx::default());
        assert!(s.post_picture("41").is_some() && s.post_picture("42").is_none());
        assert_eq!(s.channel("41").unwrap().starter_author.as_ref().unwrap().id, "9");
    }
}
