use crate::app::*;

impl State {
    pub(in crate::app) fn fetch_forum(&mut self, id: &str) {
        self.thread_tools.start_forum_load(id, self.now);
        self.cmd(Cmd::OpenForum(id.to_owned()));
    }

    pub(in crate::app) fn remove_thread(&mut self, id: &str, parent: Option<&str>) {
        let parent = self.thread_tools.remove(id, parent);
        if self.location.channel.as_deref() == Some(id) {
            self.set_channel(parent);
            self.assets.players.clear();
            self.composing.cancel_edit();
        }
        self.unread.drop_unread(id);
    }

    pub(in crate::app) fn apply_thread_list_sync(
        &mut self,
        guild: &str,
        channel_ids: Option<Vec<String>>,
        threads: Vec<Channel>,
    ) {
        let parents: HashSet<String> = if let Some(ids) = channel_ids {
            ids.into_iter().collect()
        } else {
            let mut ids: HashSet<String> = self
                .channels
                .get(guild)
                .into_iter()
                .flatten()
                .filter(|c| c.is_forum())
                .map(|c| c.id.clone())
                .collect();
            ids.extend(
                self.thread_tools
                    .active_parents()
                    .filter(|parent| self.channel(parent).is_some_and(Channel::is_forum))
                    .cloned(),
            );
            ids.extend(threads.iter().filter_map(|t| t.parent_id.clone()));
            ids
        };
        for parent in &parents {
            let next: Vec<Channel> = threads
                .iter()
                .filter(|t| t.parent_id.as_deref() == Some(parent.as_str()))
                .cloned()
                .collect();
            self.thread_tools.load_forum(parent, next);
        }
    }

    pub fn open_archived_threads(&mut self, tx: &mut Tx) {
        let Some(channel) = self
            .current_channel()
            .filter(|channel| matches!(channel.kind, 0 | 5 | 15 | 16))
            .map(|channel| channel.id.clone())
        else {
            return;
        };
        self.enter_panel(tx);
        self.show_panel(ChannelPanel::ArchivedThreads);
        self.load_archive(&channel);
        tx.focus_when_shown("archived-close", false);
    }

    pub fn start_forum_post(&mut self) {
        if !self.current_channel().is_some_and(Channel::is_forum) {
            return;
        }
        self.thread_tools.open_post();
    }

    pub fn cancel_forum_post(&mut self) {
        if self.thread_tools.cancel_post() {
            self.composing.clear_attachments();
        }
    }

    pub fn submit_forum_post(&mut self) {
        let Some(forum) = self
            .current_channel()
            .filter(|channel| channel.is_forum())
            .map(|channel| channel.id.clone())
        else {
            return;
        };
        if !self.thread_tools.writing_post() || self.thread_tools.post_sending() {
            return;
        }
        let title = self.thread_tools.post_title().text.trim().to_owned();
        let content = self.thread_tools.post_body().text.trim().to_owned();
        let error = if title.is_empty() || title.chars().count() > 100 {
            Some(tr("Post titles must be 1–100 characters.").into())
        } else if content.is_empty() && self.composing.attachments().is_empty() {
            Some(tr("Add a message to start the post.").into())
        } else if let Some(error) = self.tag_error() {
            Some(error.into())
        } else if let Some(error) = self.composing.attachments().iter().find_map(|f| self.attachment_error(f)) {
            Some(error)
        } else if content.chars().count() > 2000 {
            Some(tr("Post messages must be 2,000 characters or less.").into())
        } else {
            None
        };
        if let Some(error) = error {
            return self.thread_tools.reject_post(error);
        }
        let Some(tags) = self.thread_tools.send_post() else { return };
        self.cmd(Cmd::CreateForumPost {
            forum,
            title,
            content,
            tags,
            files: self.upload_files(),
            limits: self.upload_limits().bytes(),
        });
    }

    pub(in crate::app) fn forum_post_created(&mut self, forum: String, mut thread: Channel, tx: &mut Tx) {
        if thread.parent_id.is_none() {
            thread.parent_id = Some(forum.clone());
        }
        if thread.starter_author.is_none() {
            thread.starter_author = self.session.me.clone();
        }
        let should_open = self.location.channel.as_deref() == Some(forum.as_str());
        let thread_id = thread.id.clone();
        self.thread_tools.upsert(thread);
        self.thread_tools.post_sent();
        self.composing.clear_attachments();
        if should_open {
            self.open_channel(&thread_id, tx);
        }
    }
}

pub(in crate::app) fn archived_threads_panel(s: &State, p: &Pal) -> El {
    let channel = s.location.channel.clone().unwrap_or_default();
    let mut body = arrow_list(col())
        .w_full()
        .grow(1.0)
        .shrink()
        .gap(sc(6.0))
        .padding(sc(16.0))
        .scroll(ScrollSpec::default());
    let archive = s.thread_tools.archive(&channel);
    let note = |words: &str, color| text(words.to_owned()).font(style(14.0, 500.0)).color(color).w_full().wrap().padding(sc(8.0));
    if archive.is_some_and(|a| a.waiting == 0 && a.error.is_none()) && s.thread_tools.archived(&channel).is_empty() {
        body = body.child(note(tr("No archived threads in this channel."), p.muted));
    }
    for thread in s.thread_tools.archived(&channel) {
        let id = thread.id.clone();
        let details = tf!("Started by {thread_author}", thread_author = thread_author(s, thread));
        body = body.child(
            row()
                .key(format!("archived-thread-{}", thread.id))
                .role("button")
                .label(format!("{} · {details}", thread.title()))
                .focusable(true)
                .w_full()
                .gap(sc(10.0))
                .padding(sc(12.0))
                .center_y()
                .radius(sc(8.0))
                .fill(p.chat)
                .border(1.0, p.edge)
                .hover(p.hover)
                .child(text("◷").font(style(17.0, 600.0)).color(p.muted))
                .child(
                    col()
                        .w(0.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(sc(3.0))
                        .child(
                            text(thread.title())
                                .font(style(15.0, 600.0))
                                .color(p.text)
                                .w_full()
                                .wrap(),
                        )
                        .child(
                            text(details)
                                .font(style(12.0, 400.0))
                                .color(p.muted)
                                .w_full()
                                .wrap(),
                        ),
                )
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&id, tx)),
        );
    }
    if let Some(archive) = archive {
        body = body.children(archive.error.as_ref().map(|error| note(error, p.danger)));
        if archive.waiting > 0 {
            body = body.child(note(tr("Loading archived threads…"), p.muted));
        } else if archive.more() {
            let label = if archive.error.is_some() { tr("Try again") } else { tr("Load more") };
            body = body.child(row().child(dialog::button("archived-more", label, dialog::Tone::Plain, p, move |s: &mut State, _| s.load_more_archive(&channel))));
        }
    }
    shell::panel_frame(tr("Archived threads"), "archived-close", tr("Close archived threads"), p).child(body)
}

pub(in crate::app) fn thread_author(s: &State, thread: &Channel) -> String {
    if let Some(author) = &thread.starter_author {
        return author.display().to_owned();
    }
    if let Some(owner) = thread.owner_id.as_deref() {
        if let Some(name) = s
            .location.guild
            .as_ref()
            .and_then(|g| s.guilds.members(g))
            .into_iter()
            .flatten()
            .find_map(|item| match item {
                MemberItem::Member { user, .. } if user.id == owner => {
                    Some(user.display().to_owned())
                }
                _ => None,
            })
        {
            return name;
        }
        return tf!("user {owner}", owner = owner);
    }
    tr("Unknown author").into()
}

/// The forum's posts, or the form for a new one over them. `room` is the pane's width before scale.
pub(in crate::app) fn forum_view(s: &State, p: &Pal, room: f32) -> El {
    let Some(forum) = s.current_channel() else {
        return el();
    };
    let mut list = col()
        .w_full()
        .grow(1.0)
        .shrink()
        .scroll(ScrollSpec::default());
    if s.thread_tools.writing_post() {
        let title_input = text_input(s.thread_tools.post_title(), body_style())
            .key("forum-post-title")
            .label(tr("Post title"))
            .placeholder(tr("Post title (1–100 characters)"), p.muted)
            .color(p.text)
            .w_full()
            .padding(sc(10.0))
            .on_edit(|s: &mut State| s.thread_tools.post_title_mut());
        let body_input = text_input(s.thread_tools.post_body(), body_style())
            .key("forum-post-body")
            .label(tr("Post message"))
            .placeholder(tr("Start the conversation"), p.muted)
            .color(p.text)
            .w_full()
            .padding(sc(10.0))
            .on_edit(|s: &mut State| s.thread_tools.post_body_mut())
            .on_submit(|s: &mut State, _: &mut Tx| s.submit_forum_post());
        let (title, message) = (&s.thread_tools.post_title().text, &s.thread_tools.post_body().text);
        let valid = !s.thread_tools.post_sending()
            && !title.trim().is_empty()
            && title.chars().count() <= 100
            && (!message.trim().is_empty() || !s.composing.attachments().is_empty());
        let mut form = col()
            .w_full()
            .gap(sc(8.0))
            .padding(sc(12.0))
            .radius(sc(6.0))
            .fill(p.panel)
            .child(auto_grow(title_input, 2, 4))
            .child(auto_grow(body_input, 3, 8))
            .children(threads::forum::post_extras(s, forum, p));
        if let Some(error) = s.thread_tools.post_error() {
            form = form.child(
                text(error.to_owned())
                    .font(style(12.0, 500.0))
                    .color(p.danger)
                    .w_full()
                    .wrap(),
            );
        }
        form = form.child(
            row()
                .w_full()
                .gap(sc(8.0))
                .child(
                    outlined(el(), p)
                        .key("forum-post-submit")
                        .role("button")
                        .focusable(true)
                        .label(if s.thread_tools.post_sending() {
                            tr("Creating forum post")
                        } else {
                            tr("Create forum post")
                        })
                        .disabled(!valid)
                        .h(sc(32.0))
                        .px(sc(12.0))
                        .center()
                        .radius(sc(4.0))
                        .fill(if valid {
                            p.blurple
                        } else {
                            p.blurple.alpha(0.45)
                        })
                        .child(
                            text(if s.thread_tools.post_sending() {
                                tr("Creating…")
                            } else {
                                tr("Create post")
                            })
                            .font(style(13.0, 600.0))
                            .color(Color::WHITE),
                        )
                        .on_press(|s: &mut State| s.submit_forum_post()),
                )
                .child(
                    el().key("forum-post-cancel")
                        .role("button")
                        .label(tr("Cancel forum post"))
                        .focusable(true)
                        .disabled(s.thread_tools.post_sending())
                        .h(sc(32.0))
                        .px(sc(12.0))
                        .center()
                        .radius(sc(4.0))
                        .hover(p.hover)
                        .child(text(tr("Cancel")).font(style(13.0, 500.0)).color(p.muted))
                        .on_press(|s: &mut State| s.cancel_forum_post()),
                ),
        );
        list = list.child(form);
    } else {
        list = list.child(threads::forum::toolbar(s, forum, p));
    }
    let posts = s.listed_posts(forum);
    list = list.child(if !posts.is_empty() {
        threads::forum::posts_view(s, forum, &posts, room, p)
    } else if s.thread_tools.forum_loading(&forum.id) {
        text(tr("Loading active posts…"))
            .font(style(15.0, 400.0))
            .color(p.muted)
            .w_full()
            .wrap()
            .padding(sc(20.0))
    } else {
        threads::forum::empty_view(s, forum, p)
    });
    col()
        .key("forum-posts")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .child(list)
}
