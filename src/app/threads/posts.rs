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
        self.location.panel = Some(ChannelPanel::ArchivedThreads);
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
    let mut body = col()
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
                .w_full()
                .gap(sc(10.0))
                .padding(sc(12.0))
                .center_y()
                .radius(sc(6.0))
                .fill(p.panel)
                .hover(p.hover)
                .child(text("◷").font(style(17.0, 600.0)).color(p.muted))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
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
    col()
        .w_full()
        .grow(1.0)
        .shrink()
        .child(
            row()
                .w_full()
                .h(sc(48.0))
                .px(sc(16.0))
                .center_y()
                .child(
                    text(tr("Archived threads"))
                        .font(style(16.0, 700.0))
                        .color(p.text)
                        .grow(1.0),
                )
                .child(
                    el().key("archived-close")
                        .role("button")
                        .label(tr("Close archived threads"))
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
        .child(body)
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

fn thread_tags(forum: &Channel, thread: &Channel) -> String {
    thread
        .applied_tags
        .iter()
        .filter_map(|id| {
            forum
                .available_tags
                .iter()
                .find(|tag| tag.id == *id)
                .map(|tag| tag.name.as_str())
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

pub(in crate::app) fn forum_view(s: &State, p: &Pal) -> El {
    let Some(forum) = s.current_channel() else {
        return el();
    };
    let forum_id = forum.id.clone();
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
            .h(sc(40.0))
            .padding(sc(10.0))
            .on_edit(|s: &mut State| s.thread_tools.post_title_mut());
        let body_input = text_input(s.thread_tools.post_body(), body_style())
            .key("forum-post-body")
            .label(tr("Post message"))
            .placeholder(tr("Start the conversation"), p.muted)
            .color(p.text)
            .w_full()
            .h(sc(42.0))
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
            .child(title_input)
            .child(body_input)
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
                    el().key("forum-post-submit")
                        .role("button")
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
        list = list.child(
            row()
                .w_full()
                .px(sc(16.0))
                .py(sc(12.0))
                .center_y()
                .child(
                    text(tr("Active posts"))
                        .font(style(13.0, 700.0))
                        .color(p.muted)
                        .grow(1.0),
                )
                .child(
                    el().key("forum-new-post")
                        .role("button")
                        .label(tr("Create a forum post"))
                        .h(sc(30.0))
                        .px(sc(12.0))
                        .center()
                        .radius(sc(4.0))
                        .fill(p.blurple)
                        .hover(p.blurple_hover)
                        .child(
                            text(tr("New post"))
                                .font(style(13.0, 600.0))
                                .color(Color::WHITE),
                        )
                        .on_press(|s: &mut State| s.start_forum_post()),
                ),
        );
    }
    if !s.thread_tools.writing_post() {
        list = list.child(threads::forum::filter_bar(s, forum, p));
    }
    if s.thread_tools.forum_loading(&forum_id) {
        list = list.child(
            text(tr("Loading active posts…"))
                .font(style(15.0, 400.0))
                .color(p.muted)
                .padding(sc(20.0)),
        );
    } else {
        let threads = s.listed_posts(forum);
        if threads.is_empty() {
            let label = if s.thread_tools.forum_loaded(&forum_id) {
                tr("No active posts in this forum.")
            } else {
                tr("Posts have not been loaded yet.")
            };
            let refresh = forum_id.clone();
            list = list.child(
                col()
                    .w_full()
                    .items_center()
                    .gap(sc(8.0))
                    .padding(sc(24.0))
                    .child(text(label).font(style(15.0, 400.0)).color(p.muted))
                    .child(
                        el().key("forum-refresh")
                            .role("button")
                            .label(tr("Refresh posts"))
                            .h(sc(30.0))
                            .px(sc(12.0))
                            .center()
                            .radius(sc(4.0))
                            .fill(p.hover)
                            .hover(p.selected)
                            .child(text(tr("Refresh")).font(style(13.0, 600.0)).color(p.link))
                            .on_press(move |s: &mut State| s.fetch_forum(&refresh)),
                    ),
            );
        } else if s.is_gallery(forum) {
            list = list.child(threads::forum::gallery(s, forum, p));
        } else {
            for thread in threads {
                let id = thread.id.clone();
                let mut details = vec![tf!("Started by {thread_author}", thread_author = thread_author(s, thread))];
                if let Some(count) = thread.message_count {
                    details.push(tf!("{count} messages", count = count));
                }
                if let Some(meta) = &thread.thread_metadata {
                    if meta.locked {
                        details.push(tr("Locked").into());
                    }
                    if meta.archived {
                        details.push(tr("Archived").into());
                    }
                }
                let tags = thread_tags(forum, thread);
                let selected = s.location.channel.as_deref() == Some(thread.id.as_str());
                let unread = s.unread.is_unread(&thread.id);
                list = list.child(threads::forum::wanting_preview(
                    row()
                        .key(format!("forum-post-{}", thread.id))
                        .role("button")
                        .label(thread.title())
                        .w_full()
                        .px(sc(16.0))
                        .py(sc(12.0))
                        .gap(sc(12.0))
                        .center_y()
                        .radius(sc(6.0))
                        .fill(if selected {
                            p.selected
                        } else {
                            Color::TRANSPARENT
                        })
                        .hover(p.hover)
                        .child(
                            text(if unread { "●" } else { "▤" })
                                .font(style(17.0, 600.0))
                                .color(if unread { p.blurple } else { p.muted }),
                        )
                        .child(
                            col()
                                .grow(1.0)
                                .shrink()
                                .gap(sc(4.0))
                                .child(
                                    text(thread.title())
                                        .font(style(16.0, if unread { 700.0 } else { 600.0 }))
                                        .color(p.text)
                                        .w_full()
                                        .wrap(),
                                )
                                .children(s.starter(&thread.id).filter(|m| !m.content.is_empty()).map(|m| {
                                    let line: String = m.content.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect();
                                    text(line).font(style(13.0, 400.0)).color(p.body).w_full()
                                }))
                                .child(
                                    text(details.join(" · "))
                                        .font(style(12.0, 400.0))
                                        .color(p.muted)
                                        .w_full()
                                        .wrap(),
                                )
                                .children((!tags.is_empty()).then(|| {
                                    text(tf!("Tags: {tags}", tags = tags))
                                        .font(style(12.0, 500.0))
                                        .color(p.link)
                                        .w_full()
                                        .wrap()
                                })),
                        )
                        .children(s.post_picture(&thread.id).and_then(|u| s.assets.images.get(&u)).map(|img| {
                            el().size(sc(64.0), sc(64.0)).radius(sc(6.0)).pixels_fit(img.pixels(), SurfaceFit::Fill)
                        }))
                        .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&id, tx))
                        .on_secondary_press({
                            let id = thread.id.clone();
                            move |s: &mut State, at, _: &mut Tx| s.open_menu(at, s.channel_menu(&id))
                        }),
                    &thread.id,
                ));
                list = list.child(divider(p.edge));
            }
        }
    }
    col()
        .key("forum-posts")
        .w_full()
        .grow(1.0)
        .shrink()
        .child(list)
}
