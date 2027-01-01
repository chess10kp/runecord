use crate::app::*;

impl State {
    pub fn load_friends(&mut self) {
        if let Some(request) = self.people.start_friends_load() {
            self.cmd(Cmd::LoadFriends { request });
        }
    }

    pub fn open_dm_for(&mut self, user: &User, tx: &mut Tx) {
        if let Some(channel) = self
            .location.dms
            .iter()
            .find(|c| c.kind == 1 && c.recipients.iter().any(|u| u.id == user.id))
            .map(|c| c.id.clone())
        {
            self.location.guild = Some(DMS.into());
            self.open_channel(&channel, tx);
        } else if self.people.begin_dm(&user.id) {
            self.cmd(Cmd::CreateDm {
                user_id: user.id.clone(),
            });
        }
    }

    pub fn toggle_group_dm_member(&mut self, user: &User) {
        if !self.is_me(&user.id) {
            self.people.toggle_group_dm_member(user);
        }
    }

    pub fn create_group_dm(&mut self) {
        if let Some(user_ids) = self.people.begin_group_dm() {
            self.cmd(Cmd::CreateGroupDm { user_ids });
        }
    }

    pub fn respond_friend_request(&mut self, user_id: &str, accept: bool) {
        if !self.people.begin_friend_update(user_id) {
            return;
        }
        self.cmd(if accept {
            Cmd::AcceptFriendRequest {
                user_id: user_id.to_owned(),
            }
        } else {
            Cmd::DeclineFriendRequest {
                user_id: user_id.to_owned(),
            }
        });
    }

    pub fn show_profile(&mut self, user: User) {
        let user_id = user.id.clone();
        let request = self.people.open_profile(user);
        let guild_id = self
            .location.guild
            .as_deref()
            .filter(|id| self.guilds.list().iter().any(|guild| guild.id == *id))
            .map(str::to_owned);
        self.cmd(Cmd::Profile {
            user_id,
            guild_id,
            request,
        });
    }

    pub fn close_profile(&mut self) {
        self.people.close_profile();
    }
}

pub(in crate::app) fn profile_layout(viewport_height: f32, scale: f32) -> (f32, f32) {
    let viewport_height = viewport_height / scale.max(0.01);
    let card_height = (viewport_height - 32.0).clamp(240.0, 560.0);
    let top_padding = ((viewport_height - card_height).max(0.0) / 2.0).min(96.0);
    (card_height, top_padding)
}

pub(in crate::app) fn profile_view(s: &State, dark: bool, viewport_height: f32) -> El {
    let p = pal(crate::config::get().theme, dark);
    let Some(user) = s.people.profile() else {
        return el();
    };
    let (card_height, top_padding) =
        profile_layout(viewport_height, crate::config::get().scale);
    let accent = user
        .accent_color
        .map(|c| {
            Color::srgb_u8(
                ((c >> 16) & 0xff) as u8,
                ((c >> 8) & 0xff) as u8,
                (c & 0xff) as u8,
            )
        })
        .unwrap_or(p.blurple);
    let banner = user.banner_url().and_then(|url| s.assets.images.get(&url));
    let banner_el = match banner {
        Some(img) => el()
            .w_full()
            .h(sc(112.0))
            .pixels_fit(img.pixels(), SurfaceFit::Fill),
        None => el().w_full().h(sc(112.0)).fill(accent),
    };
    let can_message = s.session.me.as_ref().is_none_or(|me| me.id != user.id);
    let mut card = col()
        .w(sc(420.0))
        .h(sc(card_height))
        .radius(sc(10.0))
        .fill(p.side)
        .border(1.0, p.hover)
        .child(banner_el)
        .child(
            row()
                .w_full()
                .px(sc(20.0))
                .pt(sc(12.0))
                .gap(sc(14.0))
                .center_y()
                .child(people::flair::decorated(s, user, 68.0, avatar(s, user.display(), &user.id, 68.0, user.avatar_url(), &p)))
                .child(
                    col()
                        .grow(1.0)
                        .gap(sc(2.0))
                        .child(
                            text(user.display().to_owned())
                                .font(style(20.0, 700.0))
                                .color(p.text)
                                .w_full()
                                .wrap(),
                        )
                        .child(
                            text(format!(
                                "@{}{}",
                                user.username,
                                user.discriminator
                                    .as_deref()
                                    .filter(|d| !d.is_empty() && *d != "0")
                                    .map(|d| format!("#{d}"))
                                    .unwrap_or_default()
                            ))
                            .font(style(14.0, 400.0))
                            .color(p.muted)
                            .w_full()
                            .wrap(),
                        )
                        .children(people::flair::tag(s, user, &p).map(|tag| row().child(tag)))
                        .children(user.profile.as_deref().filter(|d| !d.pronouns.is_empty()).map(|d| {
                            text(d.pronouns.clone()).font(style(13.0, 400.0)).color(p.muted)
                        })),
                ),
        );
    let mut details = col()
        .w_full()
        .grow(1.0)
        .gap(sc(10.0))
        .padding(sc(20.0))
        .scroll(ScrollSpec::default());
    if let Some(bio) = user.bio.as_deref().filter(|b| !b.trim().is_empty()) {
        details = details.child(
            text(bio.to_owned())
                .font(style(15.0, 400.0))
                .color(p.body)
                .w_full()
                .wrap(),
        );
    } else if s.people.profile_loading() {
        details = details.child(
            text(tr("Loading profile details…"))
                .font(style(14.0, 400.0))
                .color(p.muted),
        );
    } else if let Some(error) = s.people.profile_error() {
        details = details.child(
            text(tf!("Profile details unavailable: {error}", error = error))
                .font(style(13.0, 400.0))
                .color(p.danger)
                .w_full()
                .wrap(),
        );
    } else {
        details = details.child(
            text(tr("No bio provided."))
                .font(style(14.0, 400.0))
                .color(p.muted),
        );
    }
    if let Some(profile) = user.profile.as_deref().filter(|p| !p.roles.is_empty()) {
        details = details.child(
            text(tf!("Roles: {join}", join = profile.roles.join(", ")))
                .font(style(13.0, 400.0))
                .color(p.muted)
                .w_full()
                .wrap(),
        );
    }
    if let Some(profile) = user
        .profile
        .as_deref()
        .filter(|p| !p.mutual_guilds.is_empty())
    {
        let mutual = profile
            .mutual_guilds
            .iter()
            .map(|id| {
                s.guilds
                    .get(id)
                    .map(|g| g.name.as_str())
                    .unwrap_or(id)
            })
            .collect::<Vec<_>>()
            .join(", ");
        details = details.child(
            text(tf!("Mutual servers: {mutual}", mutual = mutual))
                .font(style(13.0, 400.0))
                .color(p.muted)
                .w_full()
                .wrap(),
        );
    }
    details = details.children(people::profile::details_view(s, user, &p));
    if let Some(day) = people::profile::created(&user.id) {
        details = details.child(text(tf!("On Discord since {day}", day = day)).font(style(13.0, 400.0)).color(p.muted));
    }
    details = details.children(people::profile::note_view(s, user, &p));
    let close = el()
        .key("profile-close")
        .role("button")
        .label(tr("Close profile"))
        .h(sc(34.0))
        .px(sc(12.0))
        .center()
        .radius(sc(4.0))
        .hover(p.hover)
        .child(text(tr("Close")).font(style(13.0, 600.0)).color(p.muted))
        .on_press(|s: &mut State| s.close_profile());
    let more = user.clone();
    let mut actions = row()
        .w_full()
        .gap(sc(8.0))
        .justify_end()
        .child(dialog::button("profile-more", tr("More"), dialog::Tone::Plain, &p, move |s, tx| {
            let at = tx.press_point().map_or(rune::PointerPress { x: 520.0, y: 400.0 }, |p| p.window());
            s.open_menu(at, s.user_menu(&more))
        }))
        .child(close);
    if can_message {
        let target = user.clone();
        actions = actions.child(
            el().key("profile-message")
                .role("button")
                .label(tr("Message"))
                .h(sc(34.0))
                .px(sc(14.0))
                .center()
                .radius(sc(4.0))
                .fill(p.blurple)
                .hover(p.blurple_hover)
                .child(text(tr("Message")).font(style(13.0, 600.0)).color(Color::WHITE))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.close_profile();
                    s.open_dm_for(&target, tx);
                }),
        );
    }
    card = card.child(details).child(
        row()
            .w_full()
            .justify_end()
            .padding(sc(18.0))
            .child(actions),
    );
    col()
        .key("profile-overlay")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(Color::BLACK.alpha(0.58))
        .items_center()
        .pt(sc(top_padding))
        .child(card.on_press(|_: &mut State| {}))
        .on_press(|s: &mut State| s.close_profile())
}
