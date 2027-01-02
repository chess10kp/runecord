//! Editing our profile and per-server profiles, and notes on others.

use super::*;

/// 0xRRGGBB from `#rrggbb`; `None` when it isn't one.
pub(in crate::app) fn parse_color(s: &str) -> Option<u32> {
    let hex = s.trim().trim_start_matches('#');
    (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| u32::from_str_radix(hex, 16).ok()).flatten()
}

/// When an account, message or server was made, from its id.
pub(in crate::app) fn created(id: &str) -> Option<String> {
    Some(i18n::date(&made(id)?, "%B %-d, %Y"))
}

/// The month and year of [`created`].
pub(in crate::app) fn created_in(id: &str) -> Option<String> {
    Some(i18n::date(&made(id)?, "%b %Y"))
}

/// [`created`] with the time of day.
pub(in crate::app) fn created_at(id: &str) -> Option<String> {
    Some(i18n::date(&made(id)?, "%B %-d, %Y %H:%M"))
}

pub(in crate::app) fn made(id: &str) -> Option<chrono::DateTime<chrono::Local>> {
    let ms = (id.parse::<u64>().ok()? >> 22) + 1_420_070_400_000;
    Some(chrono::DateTime::from_timestamp_millis(ms as i64)?.with_timezone(&chrono::Local))
}

impl People {
    /// Shows someone's profile card as we know them, and returns the request id for the details.
    pub(in crate::app) fn open_profile(&mut self, user: User) -> u64 {
        self.profile_user = Some(user);
        self.profile_request = self.profile_request.wrapping_add(1);
        self.profile_loading = true;
        self.profile_error = None;
        self.profile_at = None;
        self.profile_request
    }

    pub(in crate::app) fn close_profile(&mut self) {
        self.profile_user = None;
        self.profile_loading = false;
        self.profile_error = None;
        self.profile_at = None;
    }

    fn answers_profile(&self, user: &str, request: u64) -> bool {
        self.profile_request == request && self.profile_user.as_ref().is_some_and(|u| u.id == user)
    }

    /// The details for the card; false when they answer a card no longer shown.
    pub(in crate::app) fn profile_loaded(&mut self, user_id: &str, request: u64, user: User) -> bool {
        if !self.answers_profile(user_id, request) {
            return false;
        }
        self.profile_user = Some(user);
        self.profile_loading = false;
        self.profile_error = None;
        true
    }

    pub(in crate::app) fn profile_failed(&mut self, user_id: &str, request: u64, error: String) {
        if self.answers_profile(user_id, request) {
            self.profile_loading = false;
            self.profile_error = Some(error);
        }
    }

    /// The person whose card is open.
    pub(in crate::app) fn profile(&self) -> Option<&User> {
        self.profile_user.as_ref()
    }

    pub(in crate::app) fn profile_loading(&self) -> bool {
        self.profile_loading
    }

    pub(in crate::app) fn profile_error(&self) -> Option<&str> {
        self.profile_error.as_deref()
    }
}

impl State {
    pub(super) fn own_profile_items(&self) -> Vec<MenuItem> {
        let mut items = vec![
            MenuItem::new(tr("Edit profile"), |s, _| s.edit_profile(None)),
            MenuItem::new(tr("Change avatar"), |s, tx| {
                s.pick_image(tr("Choose an avatar"), tx, |s, data, _| s.patch_me(json!({"avatar": data})))
            }),
        ];
        let me = self.session.me.as_ref();
        if me.is_some_and(|m| m.avatar.is_some()) {
            items.push(MenuItem::new(tr("Remove avatar"), |s, _| s.patch_me(json!({"avatar": null}))));
        }
        if me.is_some_and(|m| m.premium_type > 0) {
            items.push(MenuItem::new(tr("Change banner"), |s, tx| {
                s.pick_image(tr("Choose a banner"), tx, |s, data, _| s.patch_me(json!({"banner": data})))
            }));
        }
        items
    }

    pub(super) fn server_profile_items(&self, guild: &str, items: &mut Vec<MenuItem>) {
        let g = guild.to_owned();
        items.push(MenuItem::new(tr("Edit server profile"), move |s, _| s.edit_profile(Some(g.clone()))));
        if self.session.me.as_ref().is_some_and(|m| m.premium_type == 2) {
            let g = guild.to_owned();
            items.push(MenuItem::new(tr("Change server avatar"), move |s, tx| {
                let path = format!("/guilds/{g}/members/@me");
                s.pick_image(tr("Choose an avatar for this server"), tx, move |s, data, _| {
                    s.call_or_notice(tr("Could not change the avatar"), Request::patch(path, json!({"avatar": data})))
                })
            }));
        }
    }

    /// Changes our account and takes in what came back.
    fn patch_me(&mut self, change: Value) {
        self.call(Request::patch("/users/@me", change), |s, result, _| match result {
            Ok(v) => {
                s.note_me(&v);
                s.toast(tr("Profile saved"));
            }
            Err(e) => s.overlays.notice = Some(tf!("Could not save your profile: {e}", e = e)),
        });
    }

    pub(in crate::app) fn note_me(&mut self, v: &Value) {
        if let (Some(me), Ok(new)) = (&mut self.session.me, serde_json::from_value::<User>(v.clone()))
            && me.id == new.id
        {
            *me = User { premium_type: me.premium_type.max(new.premium_type), ..new };
        }
    }

    /// Opens the editor once the current profile is known, so saving can't blank a field.
    pub(in crate::app) fn edit_profile(&mut self, guild: Option<String>) {
        let Some(me) = self.session.me.clone() else { return };
        let query = guild.as_ref().map(|g| format!("?guild_id={g}")).unwrap_or_default();
        self.call(Request::get(format!("/users/{}/profile{query}", me.id)), move |s, result, tx| {
            let v = match result {
                Ok(v) => v,
                Err(e) => return s.overlays.notice = Some(tf!("Could not load your profile: {e}", e = e)),
            };
            match guild {
                Some(g) => s.open_server_editor(g, &v, tx),
                None => s.open_editor(&me, &v, tx),
            }
        });
    }

    fn open_editor(&mut self, me: &User, v: &Value, tx: &mut Tx) {
        let p = &v["user_profile"];
        let get = |k: &str| p[k].as_str().unwrap_or_default().to_owned();
        let color = p["accent_color"].as_u64().map(|c| format!("#{c:06x}")).unwrap_or_default();
        let old = (me.global_name.clone().unwrap_or_default(), get("pronouns"), get("bio"), color);
        let was = [("name", old.0.clone()), ("pronouns", old.1.clone()), ("bio", old.2.clone()), ("color", old.3.clone())];
        let fields = vec![
            Field::text("name", tr("Display name"), &old.0),
            Field::text("pronouns", tr("Pronouns"), &old.1),
            Field::area("bio", tr("About me"), &old.2),
            Field::text("color", tr("Banner colour, like #5865f2"), &old.3),
        ];
        let editor = Dialog::new(tr("Edit profile"), tr("Save"), fields, move |s, v, _| {
            let color = v.text("color").trim();
            let parsed = parse_color(color);
            if !color.is_empty() && parsed.is_none() {
                return s.dialog_error(tr("Write the colour as # and six hex digits."));
            }
            if v.text("bio").chars().count() > 190 {
                return s.dialog_error(tr("About me has at most 190 characters."));
            }
            let profile = json!({"pronouns": v.text("pronouns").trim(), "bio": v.text("bio"), "accent_color": parsed});
            let name = v.text("name").trim().to_owned();
            let renamed = name != old.0;
            // The display name belongs to the account, the rest to its profile.
            s.submit_call(Request::patch("/users/@me/profile", profile), move |s, _, _| {
                if renamed {
                    s.patch_me(json!({"global_name": Some(name).filter(|n| !n.is_empty())}));
                } else {
                    s.toast(tr("Profile saved"));
                }
            });
        });
        let shop = move |s: &mut State, v: &crate::app::dialog::Values, _: &mut Tx| {
            // The shop takes the editor's place.
            if was.iter().any(|(key, old)| v.text(key) != old.trim()) {
                return s.dialog_error(tr("Save or cancel your changes first."));
            }
            s.close_dialog();
            s.open_shop();
        };
        self.open_dialog(editor.side_way(tr("Decorations, effects and nameplates"), shop), tx);
    }

    fn open_server_editor(&mut self, guild: String, v: &Value, tx: &mut Tx) {
        let p = &v["guild_member_profile"];
        let nick = v["guild_member"]["nick"].as_str().unwrap_or_default().to_owned();
        let nitro = self.session.me.as_ref().is_some_and(|m| m.premium_type == 2);
        let mut fields = vec![
            Field::text("nick", tr("Server nickname"), &nick),
            Field::text("pronouns", tr("Server pronouns"), p["pronouns"].as_str().unwrap_or_default()),
        ];
        if nitro {
            fields.push(Field::area("bio", tr("About me in this server"), p["bio"].as_str().unwrap_or_default()));
        }
        let name = self.guilds.list().iter().find(|g| g.id == guild).map_or(tr("this server").into(), |g| g.name.clone());
        self.open_dialog(Dialog::new(tf!("Your profile in {name}", name = name), tr("Save"), fields, move |s, v, _| {
            let mut profile = json!({"pronouns": v.text("pronouns").trim()});
            if nitro {
                profile["bio"] = v.text("bio").into();
            }
            let new = v.text("nick").trim().to_owned();
            let (g, renamed) = (guild.clone(), new != nick);
            s.submit_call(Request::patch(format!("/guilds/{g}/profile/@me"), profile), move |s, _, _| {
                if !renamed {
                    return s.toast(tr("Profile saved"));
                }
                let nick = Some(new).filter(|n| !n.is_empty());
                let request = Request::patch(format!("/guilds/{g}/members/@me"), json!({"nick": nick}));
                s.call(request, move |s, result, _| match result {
                    Ok(_) => {
                        if let Some(me) = s.session.me.as_ref().map(|m| m.id.clone()) {
                            s.member_mut(&g, &me).nick = nick;
                        }
                        s.toast(tr("Profile saved"));
                    }
                    Err(e) => s.overlays.notice = Some(tf!("Could not change your nickname: {e}", e = e)),
                });
            });
        }), tx);
    }

    /// Our private note about someone, fetched when their profile opens.
    pub(in crate::app) fn load_note(&mut self, user: &str) {
        if self.is_me(user) || self.people.notes.contains_key(user) {
            return;
        }
        let id = user.to_owned();
        self.call(Request::get(format!("/users/@me/notes/{id}")), move |s, result, _| {
            // Without a note Discord answers 404.
            let note = result.ok().and_then(|v| v["note"].as_str().map(str::to_owned));
            s.people.notes.insert(id, note.unwrap_or_default());
        });
    }

    pub(in crate::app) fn note_on(&self, user: &str) -> Option<&str> {
        self.people.notes.get(user).map(String::as_str)
    }

    pub(in crate::app) fn edit_note(&mut self, user: &User, tx: &mut Tx) {
        let id = user.id.clone();
        let fields = vec![Field::area("note", tr("Only you can see this"), self.note_on(&id).unwrap_or_default())];
        self.open_dialog(Dialog::new(tf!("Note about {display}", display = user.display()), tr("Save"), fields, move |s, v, _| {
            let note = v.text("note").trim().to_owned();
            let id = id.clone();
            s.submit_call(Request::put(format!("/users/@me/notes/{id}"), json!({"note": note})), move |s, _, _| {
                s.people.notes.insert(id, note);
            });
        }), tx);
    }
}

pub(in crate::app) fn note_view(s: &State, user: &User, p: &Pal) -> Option<El> {
    let note = s.note_on(&user.id)?;
    let target = user.clone();
    let words = if note.is_empty() { tr("Add a note").to_owned() } else { tf!("Note: {note}", note = note) };
    Some(
        el().key("profile-note")
            .role("button")
            .label(words.clone())
            .focusable(true)
            .w_full()
            .padding(sc(8.0))
            .radius(sc(4.0))
            .fill(p.panel)
            .reacts(p.hover)
            .child(text(words).font(style(13.0, 400.0)).color(p.muted).w_full().wrap())
            .on_press(move |s: &mut State, tx: &mut Tx| s.edit_note(&target, tx)),
    )
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    #[test]
    fn saving_a_profile_sends_the_name_apart_and_updates_me() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        let me = s.session.me.clone().unwrap();
        s.edit_profile(None);
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!(r.path, format!("/users/{}/profile", me.id));
        s.answer_call(id, Ok(json!({"user_profile": {"bio": "hello", "pronouns": "", "accent_color": 255}})), &mut tx);
        s.submit_dialog(&mut tx);
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.path.as_str(), r.body.unwrap()), ("/users/@me/profile", json!({"pronouns": "", "bio": "hello", "accent_color": 255})));
        s.answer_call(id, Ok(json!({})), &mut tx);
        assert!(testing::next_call(&mut rx).is_none(), "the name didn't change");
        s.patch_me(json!({"global_name": "New"}));
        let (id, _) = testing::next_call(&mut rx).unwrap();
        s.answer_call(id, Ok(json!({"id": me.id, "username": "ann", "global_name": "New"})), &mut tx);
        assert_eq!(s.session.me.as_ref().unwrap().display(), "New");
    }

    #[test]
    fn the_editor_leads_to_the_shop_without_losing_changes() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.edit_profile(None);
        let (id, _) = testing::next_call(&mut rx).unwrap();
        s.answer_call(id, Ok(json!({"user_profile": {"bio": "hello "}})), &mut tx);
        let bio = |s: &mut State, text: &str| s.overlays.dialog.as_mut().unwrap().fields[2] = Field::area("bio", "", text);
        bio(&mut s, "new");
        s.take_other_way(&mut tx);
        assert!(s.overlays.pages.is_empty() && s.overlays.dialog.as_ref().unwrap().error.is_some());
        bio(&mut s, "hello ");
        s.take_other_way(&mut tx);
        assert!(s.overlays.dialog.is_none() && s.overlays.pages.len() == 1);
    }

    #[test]
    fn colours_need_six_digits() {
        assert_eq!(parse_color("#5865F2"), Some(0x5865f2));
        assert_eq!(parse_color("#fff"), None);
        assert_eq!(parse_color("#+12345"), None);
    }
}
