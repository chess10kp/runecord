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

    pub(in crate::app) fn is_gallery(&self, forum: &Channel) -> bool {
        self.forum_look(forum).1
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
        // The pinned post carries a flag.
        list.sort_by_key(|t| t.flags & 2 == 0);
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

    pub(in crate::app) fn starter(&self, post: &str) -> Option<&Message> {
        self.thread_tools.starters.get(post)?.as_ref()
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

    /// Pictures the forum posts on screen show.
    pub(in crate::app) fn forum_images(&self) -> Vec<String> {
        self.thread_tools.visible_posts.iter().filter_map(|t| self.post_picture(t)).collect()
    }

    pub(in crate::app) fn post_picture(&self, post: &str) -> Option<String> {
        let m = self.starter(post)?;
        m.attachments
            .iter()
            .find(|a| a.has_still())
            .map(|a| a.still_url())
            .or_else(|| m.embeds.iter().find_map(|e| e.image_preview_url()))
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

fn chip(key: String, label: String, on: bool, p: &Pal, press: impl Fn(&mut State) + 'static) -> El {
    el().key(key)
        .role("checkbox")
        .label(label.clone())
        .checked(on)
        .focusable(true)
        .h(sc(26.0))
        .px(sc(10.0))
        .center()
        .radius(sc(13.0))
        .fill(if on { p.blurple } else { p.hover })
        .hover(if on { p.blurple_hover } else { p.selected })
        .child(text(label).font(style(12.0, 600.0)).color(if on { Color::WHITE } else { p.text }))
        .on_press(press)
}

/// Tag filters, sorting and layout over the post list.
pub(in crate::app) fn filter_bar(s: &State, forum: &Channel, p: &Pal) -> El {
    let view = s.thread_tools.forums.get(&forum.id);
    let (created, gallery) = s.forum_look(forum);
    let mut bar = row().w_full().flex_wrap().gap(sc(6.0)).px(sc(16.0)).pb(sc(8.0)).center_y();
    for t in &forum.available_tags {
        let on = view.is_some_and(|v| v.tags.contains(&t.id));
        let (f, id) = (forum.id.clone(), t.id.clone());
        bar = bar.child(chip(format!("filter-{}", t.id), tag_label(t), on, p, move |s| {
            let tags = &mut s.thread_tools.forums.entry(f.clone()).or_default().tags;
            if !tags.remove(&id) {
                tags.insert(id.clone());
            }
        }));
    }
    let f = forum.id.clone();
    let sort = if created { tr("Sort: newest") } else { tr("Sort: recent activity") };
    let g = forum.id.clone();
    let layout = if gallery { tr("View: gallery") } else { tr("View: list") };
    bar.child(button("forum-sort", sort, Tone::Plain, p, move |s, _| {
        s.thread_tools.forums.entry(f.clone()).or_default().by_creation = Some(!created)
    }))
    .child(button("forum-layout", layout, Tone::Plain, p, move |s, _| {
        s.thread_tools.forums.entry(g.clone()).or_default().gallery = Some(!gallery)
    }))
}

/// Tags to put on the post being written, and its files.
pub(in crate::app) fn post_extras(s: &State, forum: &Channel, p: &Pal) -> Vec<El> {
    let picked = &s.thread_tools.post.tags;
    let choices = s.tag_choices(forum, &|id| picked.contains(id));
    let mut out = Vec::new();
    if !choices.is_empty() {
        out.push(row().w_full().flex_wrap().gap(sc(6.0)).children(choices.into_iter().map(|(id, label, on)| {
            chip(format!("post-tag-{id}"), label, on, p, move |s| {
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

/// Has a post's preview fetched when its row comes into view; the tick asks for all at once.
pub(in crate::app) fn wanting_preview(post: El, id: &str) -> El {
    let id = id.to_owned();
    post.on_visible(move |s: &mut State, on, tx: &mut Tx| {
        if on {
            s.thread_tools.visible_posts.insert(id.clone());
            s.request_images();
            tx.wake_after(std::time::Duration::ZERO);
        } else {
            s.thread_tools.visible_posts.remove(&id);
        }
    })
}

/// Posts as cards with their first picture.
pub(in crate::app) fn gallery(s: &State, forum: &Channel, p: &Pal) -> El {
    let cards = s.listed_posts(forum).into_iter().map(|t| {
        let id = t.id.clone();
        let picture = match s.post_picture(&t.id).and_then(|u| s.assets.images.get(&u)) {
            Some(img) => el().w_full().h(sc(130.0)).radius(sc(8.0)).pixels_fit(img.pixels(), SurfaceFit::Fill),
            None => el().w_full().h(sc(130.0)).radius(sc(8.0)).fill(p.panel).center().child(text("▤").font(style(28.0, 500.0)).color(p.muted)),
        };
        let card = col()
            .key(format!("forum-post-{}", t.id))
            .role("button")
            .label(t.title())
            .focusable(true)
            .w(sc(220.0))
            .radius(sc(8.0))
            .fill(p.side)
            .hover(p.hover)
            .child(picture)
            .child(
                col()
                    .w_full()
                    .padding(sc(10.0))
                    .gap(sc(4.0))
                    .child(text(t.title()).font(style(14.0, 600.0)).color(p.text).w_full())
                    .child(text(thread_author(s, t)).font(style(12.0, 400.0)).color(p.muted)),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&id, tx))
            .on_secondary_press({
                let id = t.id.clone();
                move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.channel_menu(&id))
            });
        wanting_preview(card, &t.id)
    });
    row().w_full().flex_wrap().gap(sc(12.0)).padding(sc(16.0)).children(cards)
}

pub(in crate::app) fn scene_forum(s: &mut State) {
    scene_main(s);
    let forum = Channel {
        id: "30".into(),
        kind: 15,
        name: Some("help-and-support".into()),
        parent_id: Some("10".into()),
        topic: Some("Ask questions and share answers.".into()),
        position: 3,
        available_tags: vec![ForumTag {
            id: "tag-q".into(),
            name: "Question".into(),
            emoji_name: Some("❓".into()),
            ..Default::default()
        }],
        ..Default::default()
    };
    s.channels.upsert("100", forum);
    let thread = |id: &str, name: &str, owner: &str, last: &str, count: u32| Channel {
        id: id.into(),
        kind: 11,
        name: Some(name.into()),
        parent_id: Some("30".into()),
        owner_id: Some(owner.into()),
        last_message_id: Some(last.into()),
        message_count: Some(count),
        member_count: Some(4),
        applied_tags: vec!["tag-q".into()],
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
            thread("31", "How do I load a texture?", "9", "9002", 8),
            thread("32", "Renderer crashes on launch", "8", "9004", 3),
        ],
    );
    s.thread_tools.forum_loaded.insert("30".into());
    s.unread.set_unread("32");
    s.location.channel = Some("30".into());
    s.composing.take_reply();
}

pub(in crate::app) fn scene_gallery(s: &mut State) {
    scene_forum(s);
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
