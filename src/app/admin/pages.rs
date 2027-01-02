//! The server settings pages that are a form or a plain list.

use super::settings::*;
use super::*;

/// The backgrounds a server profile offers.
const BRANDS: [&str; 10] = ["#ae5c3e", "#ff1a8c", "#e8211d", "#ea6a1f", "#e2b52c", "#6b2f86", "#0a9bff", "#45e0c0", "#3b6b0c", "#3a3b40"];

const BADGES: [&str; 10] = ["Sword", "Water drop", "Skull", "Toadstool", "Moon", "Lightning", "Leaf", "Heart", "Fire", "Compass"];

fn number(v: &Value, key: &str) -> u64 {
    v[key].as_u64().unwrap_or(0)
}

fn server<'a>(s: &'a State, guild: &str) -> &'a Value {
    static NONE: Value = Value::Null;
    s.admin.lists.get(&format!("/guilds/{guild}")).and_then(|r| r.as_ref().ok()).unwrap_or(&NONE)
}

/// The server's channels of some kinds as answers, after "None".
pub(super) fn channel_choices(s: &State, guild: &str, none: &str, fits: impl Fn(&Channel) -> bool) -> Vec<(Value, String)> {
    let all = s.channels.get(guild).unwrap_or_default();
    let named = sidebar_order(all, &HashSet::new()).into_iter().filter(|c| fits(c)).map(|c| {
        let mark = if c.is_voice() { "🔊 " } else { "#" };
        (Value::from(c.id.clone()), format!("{mark}{}", c.title()))
    });
    std::iter::once((Value::Null, none.to_owned())).chain(named).collect()
}

fn level_note(level: u64, p: &Pal) -> El {
    row().child(
        el().px(sc(8.0)).py(sc(3.0)).radius(sc(10.0)).fill(p.panel).child(text(tf!("LVL {level}", level = level)).font(style(11.0, 700.0)).color(p.text)),
    )
}

fn picture(s: &State, url: Option<String>, size: f32, p: &Pal) -> El {
    let frame = el().size(sc(size), sc(size)).radius(sc(4.0));
    let Some(url) = url else { return frame.fill(p.hover) };
    let frame = match s.assets.images.get(&url) {
        Some(img) => frame.pixels_fit(img.pixels(), SurfaceFit::Fit),
        None => frame.fill(p.hover),
    };
    composing::emoji::wanting(frame, url)
}

// Server Profile

/// How the server shows in invites, with the draft's changes.
fn preview(s: &State, guild: &str, p: &Pal) -> El {
    let d = &s.admin.draft;
    let dark = c("#111214");
    let brand = d.value("brand_color_primary").as_str().and_then(rune::hex).unwrap_or(c("#3a3b40"));
    let name = d.typed("name");
    let tile = el().size(sc(64.0), sc(64.0)).radius(sc(16.0)).border(sc(4.0), dark);
    let changed = d.changes().get("icon").cloned();
    let hash = d.value("icon_hash").as_str().filter(|_| changed != Some(Value::Null));
    let url = hash.map(|h| format!("https://cdn.discordapp.com/icons/{guild}/{h}.png?size=128"));
    let shown = s.assets.images.get(NEW_ICON).filter(|_| changed.is_some()).or_else(|| s.assets.images.get(url.as_deref()?));
    let tile = match shown {
        Some(img) => tile.pixels_fit(img.pixels(), SurfaceFit::Fill),
        None => tile.center().fill(p.side).child(text(initials(name)).font(style(20.0, 600.0)).color(p.text)),
    };
    let tile = match url {
        Some(u) => composing::emoji::wanting(tile, u),
        None => tile,
    };
    let dot = |color: Color, words: String| {
        row()
            .gap(sc(4.0))
            .center_y()
            .child(el().size(sc(8.0), sc(8.0)).radius(sc(4.0)).fill(color))
            .child(text(words).font(style(12.0, 500.0)).color(c("#b5bac1")))
    };
    let traits = d.value("traits").as_array().into_iter().flatten().map(|t| {
        let words = format!("{} {}", str_of(t, "emoji_name"), str_of(t, "label"));
        el().px(sc(8.0)).py(sc(4.0)).radius(sc(6.0)).fill(c("#1e1f22")).child(text(words).font(style(12.0, 500.0)).color(c("#dbdee1")))
    });
    let about = d.typed("description").trim();
    col()
        .w(sc(260.0))
        .radius(sc(12.0))
        .fill(dark)
        .child(el().w_full().h(sc(104.0)).radius(sc(12.0)).fill(brand))
        .child(
            col()
                .w_full()
                .px(sc(14.0))
                .pb(sc(18.0))
                .gap(sc(6.0))
                .child(row().h(sc(36.0)).child(tile.pin(Some(0.0), Some(-sc(32.0)), None, None)))
                .child(text(name.to_owned()).font(style(16.0, 700.0)).color(Color::WHITE).w_full().wrap())
                .child(
                    row()
                        .gap(sc(10.0))
                        .child(dot(c("#80848e"), tf!("{n} Members", n = d.value("member_count").as_u64().unwrap_or(0))).key("preview-members"))
                        .child(dot(c("#23a55a"), tf!("{n} Online", n = d.value("online_count").as_u64().unwrap_or(0)))),
                )
                .children(people::profile::created_in(guild).map(|w| text(tf!("Est. {when}", when = w)).font(style(12.0, 500.0)).color(c("#b5bac1"))))
                .children((!about.is_empty()).then(|| text(about.to_owned()).font(style(13.0, 400.0)).color(c("#dbdee1")).w_full().wrap()))
                .child(row().w_full().flex_wrap().gap(sc(4.0)).children(traits)),
        )
}

pub(super) fn profile(s: &State, guild: &str, p: &Pal) -> El {
    let head = |out: El| out.child(title(tr("Server Profile"), p)).child(para(tr("Customize how your server appears in invite links and, if enabled, in Server Discovery and Announcement Channel messages"), p));
    if let Some(note) = waiting(s, &format!("/guilds/{guild}/profile"), p) {
        return head(sheet()).child(note);
    }
    let d = &s.admin.draft;
    let has_icon = match d.changes().get("icon") {
        Some(v) => !v.is_null(),
        None => d.value("icon_hash").is_string(),
    };
    let icon = row()
        .child(primary("profile-icon", tr("Change Server Icon"), p, |s, tx| s.pick_server_icon(tx)))
        .children(has_icon.then(|| {
            link("profile-icon-remove", tr("Remove Icon"), p.danger, |s, _| {
                s.assets.images.remove(NEW_ICON);
                s.admin.draft.replace("icon", Value::Null);
            })
        }));
    let now = d.value("brand_color_primary").as_str().unwrap_or_default().to_lowercase();
    let brands = BRANDS.iter().map(|hex| {
        let on = now == *hex;
        el().p_ring(on, p).child(
            el().key(format!("brand-{hex}"))
                .role("radio")
                .label(tf!("Banner {hex}", hex = hex))
                .checked(on)
                .focusable(true)
                .size(sc(96.0), sc(58.0))
                .radius(sc(8.0))
                .fill(c(hex))
                .swells()
                .on_press(move |s: &mut State| s.admin.draft.put("brand_color_primary", (*hex).into())),
        )
    });
    let listed: Vec<Value> = d.value("traits").as_array().cloned().unwrap_or_default();
    let count = listed.len();
    let chip = |key: String, words: String| {
        el().key(key)
            .role("button")
            .label(words.clone())
            .focusable(true)
            .h(sc(36.0))
            .px(sc(12.0))
            .center()
            .radius(sc(8.0))
            .fill(p.panel)
            .reacts(p.hover)
            .child(text(words).font(style(14.0, 500.0)).color(p.text))
    };
    let mut traits = row().w_full().flex_wrap().gap(sc(8.0)).children(listed.iter().enumerate().map(|(i, t)| {
        let rest: Vec<Value> = listed.iter().enumerate().filter(|(n, _)| *n != i).map(|(_, t)| t.clone()).collect();
        chip(format!("trait-{i}"), format!("{} {}  ✕", str_of(t, "emoji_name"), str_of(t, "label"))).on_press(move |s: &mut State| s.put_traits(rest.clone()))
    }));
    if count < 5 {
        traits = traits.child(chip("trait-add".into(), tr("+ Add trait").into()).on_press(|s: &mut State, tx: &mut Tx| s.ask_trait(tx)));
    }
    let private = d.value("visibility") == 2;
    let beside = room(s) >= 560.0;
    let form = head(if beside { sheet().w(0.0).grow(1.0).min_w(0.0) } else { sheet() })
        .child(part(tr("Name"), "", p, input(s, "name", tr("Name"), p)).children(fault(s, "name", p)))
        .child(rule(p))
        .child(part(tr("Icon"), tr("We recommend an image of at least 512x512."), p, icon))
        .child(rule(p))
        .child(part(tr("Banner"), "", p, row().w_full().flex_wrap().gap(sc(4.0)).children(brands)))
        .child(rule(p))
        .child(part(tr("Traits"), tr("Add up to 5 traits to show off your server's interests and personality."), p, traits))
        .child(rule(p))
        .child(part(tr("Description"), tr("How did your server get started? Why should people join?"), p, area(s, "description", tr("Description"), 300, p)))
        .child(rule(p))
        .child(switch_row(
            "profile-private",
            tr("Private Profile"),
            tr("When enabled, only server members can view profile content. Non-members won't be able to see this content unless they have an invite."),
            private,
            p,
            move |s, _| s.admin.draft.put("visibility", if private { 1 } else { 2 }.into()),
        ));
    let whole = if beside { row() } else { col() };
    whole.w_full().gap(sc(24.0)).child(form).child(col().child(preview(s, guild, p)))
}

/// The ring around a chosen swatch.
trait Ring {
    fn p_ring(self, on: bool, p: &Pal) -> El;
}

impl Ring for El {
    fn p_ring(self, on: bool, p: &Pal) -> El {
        self.padding(sc(2.0)).radius(sc(11.0)).border(sc(2.0), if on { p.blurple } else { Color::TRANSPARENT })
    }
}

impl State {
    fn pick_server_icon(&mut self, tx: &mut Tx) {
        self.pick_image(tr("Choose a server icon"), tx, |s, data, _| {
            use base64::Engine;
            let bytes = data.split_once(',').and_then(|d| base64::engine::general_purpose::STANDARD.decode(d.1).ok());
            if let (Some(bytes), Some(cache)) = (bytes, &s.assets.cache) {
                s.assets.images.insert_local(NEW_ICON, cache.load_scaled(bytes, 128.0, 1.0));
            }
            s.admin.draft.replace("icon", data.into());
        });
    }

    fn put_traits(&mut self, mut list: Vec<Value>) {
        for (i, t) in list.iter_mut().enumerate() {
            t["position"] = i.into();
        }
        self.admin.draft.put("traits", list.into());
    }

    fn ask_trait(&mut self, tx: &mut Tx) {
        let fields = vec![Field::text("emoji", tr("Emoji"), ""), Field::text("label", tr("Trait"), "")];
        self.open_dialog(Dialog::new(tr("Add a trait"), tr("Add"), fields, |s, v, _| {
            let label = v.text("label");
            if label.is_empty() {
                return s.dialog_error(tr("Write the trait."));
            }
            let emoji = Some(v.text("emoji")).filter(|e| !e.is_empty());
            let mut list = s.admin.draft.value("traits").as_array().cloned().unwrap_or_default();
            list.push(json!({"emoji_id": null, "emoji_name": emoji, "emoji_animated": false, "label": label, "position": 0}));
            s.put_traits(list);
            s.close_dialog();
        }), tx);
    }
}

// Server Tag

pub(super) fn tag(s: &State, guild: &str, p: &Pal) -> El {
    let out = sheet().child(title(tr("Server Tag"), p)).child(para(tr("A short tag members can show next to their name everywhere on Discord."), p));
    if let Some(note) = waiting(s, &format!("/guilds/{guild}/profile"), p) {
        return out.child(note);
    }
    if !has_feature(server(s, guild), "GUILD_TAGS") {
        return out.child(
            card(p)
                .padding(sc(16.0))
                .gap(sc(12.0))
                .child(strong(tr("Locked"), p))
                .child(para(tr("Unlock a Server Tag by using 3 Server Boosts."), p))
                .child(row().child(primary("tag-unlock", tr("Open Server Boosts"), p, |s, _| s.open_tab(Tab::BoostStatus)))),
        );
    }
    let d = &s.admin.draft;
    let badges = BADGES.iter().enumerate().map(|(i, b)| (Value::from(i), tr(b).to_owned())).collect();
    let tint = d.typed("badge_color_primary").parse_hex().unwrap_or(p.muted);
    out.child(part(tr("Tag"), tr("2 to 4 characters"), p, input(s, "tag", tr("Tag"), p)).children(fault(s, "tag", p)))
        .child(part(tr("Badge"), "", p, choose(s, "badge", tr("Badge"), badges, p)))
        .child(halves(
            s,
            part(tr("Primary colour"), "", p, input(s, "badge_color_primary", tr("Primary colour"), p)).children(fault(s, "badge_color_primary", p)),
            part(tr("Secondary colour"), "", p, input(s, "badge_color_secondary", tr("Secondary colour"), p)).children(fault(s, "badge_color_secondary", p)),
        ))
        .child(part(tr("Preview"), "", p, row().child(
            row()
                .gap(sc(6.0))
                .center_y()
                .px(sc(6.0))
                .py(sc(2.0))
                .radius(sc(4.0))
                .fill(p.panel)
                .child(el().size(sc(12.0), sc(12.0)).radius(sc(3.0)).fill(tint))
                .child(text(d.typed("tag").to_owned()).font(style(12.0, 600.0)).color(p.text)),
        )))
}

trait Hex {
    fn parse_hex(&self) -> Option<Color>;
}

impl Hex for str {
    fn parse_hex(&self) -> Option<Color> {
        people::profile::parse_color(self).map(rgb)
    }
}

// Engagement

pub(super) fn engagement(s: &State, guild: &str, p: &Pal) -> El {
    let out = sheet().child(title(tr("Engagement"), p)).child(para(tr("Manage settings that help keep your server active."), p));
    if let Some(note) = waiting(s, &format!("/guilds/{guild}"), p) {
        return out.child(note);
    }
    let d = &s.admin.draft;
    let flags = d.value("system_channel_flags").as_u64().unwrap_or(0);
    let sends = !d.value("system_channel_id").is_null();
    let flag = |key: &str, bit: u64, name: &str| {
        let on = flags & bit == 0;
        let row = switch_row(format!("system-{key}"), name, "", on && sends, p, move |s, _| {
            s.admin.draft.put("system_channel_flags", (flags ^ bit).into());
        });
        locked(row, !sends)
    };
    let text_channel = |ch: &Channel| ch.kind == 0;
    let rows = card(p)
        .padding(sc(16.0))
        .gap(sc(16.0))
        .children((!sends).then(|| para(tr("Choose a system messages channel first. They are sent there."), p)))
        .child(flag("join", 1, tr("Send a random welcome message when someone joins this server.")))
        .child(divider(p.selected))
        .child(flag("reply", 8, tr("Prompt members to reply to welcome messages with a sticker.")))
        .child(divider(p.selected))
        .child(flag("boost", 2, tr("Send a message when someone boosts this server.")))
        .child(divider(p.selected))
        .child(flag("tips", 4, tr("Send helpful tips for server setup.")));
    let notify = d.value("default_message_notifications").as_u64().unwrap_or(0);
    let level = |n: u64, name: &str, hint: &str| {
        answer(format!("notify-{n}"), name, hint, None, notify == n, p, move |s, _| s.admin.draft.put("default_message_notifications", n.into()))
    };
    let waits = [(60, tr("1 minute")), (300, tr("5 minutes")), (900, tr("15 minutes")), (1800, tr("30 minutes")), (3600, tr("1 hour"))];
    let afk = !d.value("afk_channel_id").is_null();
    out.child(rows)
        .child(part(
            tr("System Messages Channel"),
            tr("This is the channel we send system event messages to."),
            p,
            choose(s, "system_channel_id", tr("System Messages Channel"), channel_choices(s, guild, tr("No System Messages"), text_channel), p),
        ))
        .child(rule(p))
        .child(part(
            tr("Default Notification Settings"),
            tr("This will determine whether members who have not explicitly set their notification settings receive a notification for every message sent in this server or not."),
            p,
            col()
                .w_full()
                .gap(sc(8.0))
                .child(level(0, tr("All Messages"), tr("Members are notified of every message.")))
                .child(level(1, tr("Only @mentions"), tr("Members are notified when they are mentioned."))),
        ))
        .child(rule(p))
        .child(halves(
            s,
            part(tr("Inactive Channel"), "", p, choose(s, "afk_channel_id", tr("Inactive Channel"), channel_choices(s, guild, tr("No Inactive Channel"), |ch| ch.kind == 2), p)),
            part(
                tr("Inactive Timeout"),
                "",
                p,
                locked(choose(s, "afk_timeout", tr("Inactive Timeout"), waits.iter().map(|w| (Value::from(w.0), w.1.to_owned())).collect(), p), !afk),
            ),
        ))
        .child(para(tr("Automatically move members to this channel and mute them when they have been idle for longer than the inactive timeout."), p))
}

// Boost Perks

pub(super) fn boosts(s: &State, guild: &str, p: &Pal) -> El {
    let out = sheet().child(title(tr("Boost Perks"), p)).child(para(tr("Customize your server with perks unlocked by Server Boosts."), p));
    if let Some(note) = waiting(s, &format!("/guilds/{guild}"), p) {
        return out.child(note);
    }
    let g = server(s, guild);
    let tier = number(g, "premium_tier");
    let d = &s.admin.draft;
    let image = |key: &'static str, name: &'static str, hint: &str, level: u64| {
        let open = tier >= level;
        let set = !d.value(key).is_null();
        let mut line = row();
        if open {
            line = line
                .child(primary(format!("boost-{key}"), tr("Upload Background"), p, move |s, tx| {
                    s.pick_image(name, tx, move |s, data, _| s.admin.draft.replace(key, data.into()))
                }))
                .children(set.then(|| link(format!("boost-{key}-remove"), tr("Remove"), p.danger, move |s, _| s.admin.draft.replace(key, Value::Null))));
            if d.changes().get(key).is_some_and(|v| v.is_string()) {
                line = line.child(para(tr("New picture chosen. Save to use it."), p));
            }
        } else {
            line = line.gap(sc(8.0)).center_y().child(level_note(level, p)).child(para(tf!("Unlocks at Level {level}", level = level), p));
        }
        part(name, hint, p, line)
    };
    let count = number(g, "premium_subscription_count");
    let on = d.on("premium_progress_bar_enabled");
    out.child(
        card(p)
            .padding(sc(16.0))
            .gap(sc(4.0))
            .child(strong(&tf!("Level {tier}", tier = tier), p))
            .child(para(tf!("{count} Boosts", count = count), p)),
    )
    .child(image("banner", tr("Server Banner Background"), tr("This image will display at the top of your channels list. The recommended minimum size is 960x540."), 2))
    .child(rule(p))
    .child(image("splash", tr("Server Invite Background"), tr("This image will display when users receive an invite to your server. The recommended size is 1920x1080."), 1))
    .child(rule(p))
    .child(switch_row("boost-bar", tr("Show Boost progress bar"), tr("This progress bar will display in your channel list."), on, p, move |s, _| {
        s.admin.draft.put("premium_progress_bar_enabled", (!on).into())
    }))
}

// Emoji, stickers and sounds

/// What we may do with the server's emoji, stickers and sounds.
pub(super) struct Expressions {
    add: bool,
    change_all: bool,
}

impl Expressions {
    pub(super) fn of(s: &State, guild: &str) -> Self {
        let powers = s.powers(guild);
        Self { add: powers & CREATE_EXPRESSIONS != 0, change_all: powers & perm::MANAGE_GUILD_EXPRESSIONS != 0 }
    }

    pub(super) fn change(&self, s: &State, e: &Value) -> bool {
        self.change_all || self.add && e["user"]["id"].as_str().is_some_and(|id| s.is_me(id))
    }

    fn note(&self, p: &Pal) -> Option<El> {
        match (self.add, self.change_all) {
            (true, false) => Some(lock_note(tr("You can change only what you added yourself."), p)),
            (false, true) => Some(lock_note(tr("You can change what is here, but your roles don't let you add more."), p)),
            // With neither, the page itself is closed and says so.
            (true, true) | (false, false) => None,
        }
    }
}

/// Whether a table has room for who uploaded each thing.
fn shows_by(s: &State) -> bool {
    room(s) >= 480.0
}

fn by(s: &State, v: &Value, p: &Pal) -> El {
    if v["user"].is_object() { person(s, &v["user"], 20.0, p) } else { el() }
}

/// Deletes an entry of `list` after asking.
fn cross(list: &str, id: &str, name: &str, ask: &'static str, p: &Pal) -> El {
    let (path, list, name) = (format!("{list}/{id}"), list.to_owned(), name.to_owned());
    round(format!("delete-{id}"), tr("Delete"), &icons::DELETE, p.danger, p, move |s, tx| {
        s.ask_delete(ask, tf!("Delete {name}?", name = name), Request::delete(path.clone()), &list, tx)
    })
}

pub(super) fn emoji(s: &State, guild: &str, p: &Pal) -> El {
    let path = format!("/guilds/{guild}/emojis");
    let g = guild.to_owned();
    let (may, by_too) = (Expressions::of(s, guild), shows_by(s));
    let out = sheet()
        .child(title(tr("Emoji"), p))
        .child(para(tr("Add custom emoji that anyone can use in this server. Animated GIF emoji may be used by members with Discord Nitro. Emoji names must be at least 2 characters long and can only contain alphanumeric characters and underscores. Emoji must be under 256 KB in size."), p))
        .child(row().child(locked(primary("emoji-add", tr("Upload Emoji"), p, move |s, tx| s.add_emoji(&g, tx)), !may.add)))
        .children(may.note(p));
    if let Some(note) = waiting(s, &path, p) {
        return out.child(note);
    }
    let info = server(s, guild);
    let slots = super::boosts::room(info, number(info, "premium_tier")).emoji;
    let all: Vec<&Value> = s.admin.lists[&path].as_ref().ok().and_then(Value::as_array).into_iter().flatten().collect();
    let table = |name: &str, animated: bool| {
        let mut list: Vec<&Value> = all.iter().copied().filter(|e| (e["animated"] == true) == animated && e["managed"] != true).collect();
        list.sort_by(|a, b| snowflake_cmp(str_of(b, "id"), str_of(a, "id")));
        let free = (slots as usize).saturating_sub(list.len());
        let rows = list.into_iter().map(|e| {
            let (id, name) = (str_of(e, "id").to_owned(), str_of(e, "name").to_owned());
            let url = serde_json::from_value::<Emoji>(e.clone()).ok().and_then(|e| e.image_url());
            let (target, list, old) = (format!("{path}/{id}"), path.clone(), name.clone());
            let fixed = !may.change(s, e);
            table_row(format!("emoji-{id}"), p)
                .child(cell(48.0, picture(s, url, 32.0, p)))
                .child(cell(0.0, text(format!(":{name}:")).font(style(15.0, 500.0)).color(p.text).w_full().max_lines(1)))
                .children(by_too.then(|| cell(180.0, by(s, e, p))))
                .child(locked(round(format!("rename-{id}"), tr("Rename"), &icons::EDIT, p.muted, p, move |s, tx| s.rename_in_list(tr("Rename"), &old, target.clone(), list.clone(), valid_emoji_name, tx)), fixed))
                .child(locked(cross(&path, &id, &name, tr("Delete emoji"), p), fixed))
        });
        let mut names = vec![(tr("Image"), 48.0), (tr("Name"), 0.0)];
        names.extend(by_too.then(|| (tr("Uploaded By"), 268.0)));
        col()
            .w_full()
            .gap(sc(8.0))
            .child(strong(&tf!("{name} — {free} slots available", name = name, free = free), p))
            .child(heads(&names, p))
            .child(divider(p.selected))
            .children(rows)
    };
    out.child(rule(p)).child(table(tr("Emoji"), false)).child(table(tr("Animated Emoji"), true))
}

pub(super) fn stickers(s: &State, guild: &str, p: &Pal) -> El {
    let path = format!("/guilds/{guild}/stickers");
    let out = sheet().child(title(tr("Stickers"), p)).child(para(tr("Get hyped for stickers! These custom stickers are available for everyone to use in your server. Nitro members can use them in any server."), p));
    let may = Expressions::of(s, guild);
    let out = out.children(may.note(p));
    if let Some(note) = waiting(s, &path, p) {
        return out.child(note);
    }
    let info = server(s, guild);
    let tier = number(info, "premium_tier");
    let mut list = s.admin.lists[&path].as_ref().ok().and_then(Value::as_array).into_iter().flatten().peekable();
    let mut offered = false;
    let mut cards = Vec::new();
    let mut below = 0;
    for (level, boosts) in (0u64..).zip(std::iter::once(0).chain(super::boosts::LEVELS)) {
        let room = super::boosts::room(info, level).stickers;
        let slots = (room - below) as usize;
        below = room;
        // A server with more room from the start gets nothing from its levels.
        if slots == 0 {
            continue;
        }
        let here: Vec<&Value> = std::iter::from_fn(|| list.next()).take(slots).collect();
        let open = tier >= level;
        let name = if level == 0 { tr("Free Slots").to_owned() } else { tf!("Level {level}", level = level) };
        let free = slots - here.len();
        let hint = if open { tf!("{free} of {slots} slots available", free = free, slots = slots) } else { tf!("🔒 {boosts} Boosts", boosts = boosts) };
        let add = (open && free > 0 && !offered).then(|| {
            let g = guild.to_owned();
            locked(primary("sticker-add", tr("Upload Sticker"), p, move |s, tx| s.add_sticker(&g, tx)), !may.add)
        });
        offered |= add.is_some();
        let tiles = here.into_iter().map(|e| {
            let (id, name) = (str_of(e, "id").to_owned(), str_of(e, "name").to_owned());
            let url = (e["format_type"] != 3).then(|| format!("https://media.discordapp.net/stickers/{id}.png?size=160"));
            let fits = |n: &str| (2..=30).contains(&n.chars().count());
            let (target, list, old) = (format!("{path}/{id}"), path.clone(), name.clone());
            col()
                .key(format!("sticker-{id}"))
                .w(sc(116.0))
                .padding(sc(8.0))
                .gap(sc(6.0))
                .items_center()
                .radius(sc(8.0))
                .fill(p.panel)
                .child(picture(s, url, 72.0, p))
                .child(text(name.clone()).font(style(12.0, 600.0)).color(p.text).max_w_full().max_lines(1))
                .child(locked(
                    row()
                        .gap(sc(4.0))
                        .child(round(format!("rename-{id}"), tr("Rename"), &icons::EDIT, p.muted, p, move |s, tx| s.rename_in_list(tr("Rename"), &old, target.clone(), list.clone(), fits, tx)))
                        .child(cross(&path, &id, &name, tr("Delete sticker"), p)),
                    !may.change(s, e),
                ))
        });
        cards.push(
            card(p)
                .padding(sc(16.0))
                .gap(sc(12.0))
                .child(row().w_full().center_y().child(col().grow(1.0).gap(sc(2.0)).child(strong(&name, p)).child(para(hint, p))).children(add))
                .child(row().w_full().flex_wrap().gap(sc(8.0)).children(tiles)),
        );
    }
    out.children(cards)
}

pub(super) fn soundboard(s: &State, guild: &str, p: &Pal) -> El {
    let path = format!("/guilds/{guild}/soundboard-sounds");
    let g = guild.to_owned();
    let (may, by_too) = (Expressions::of(s, guild), shows_by(s));
    let out = sheet()
        .child(title(tr("Soundboard"), p))
        .child(para(tr("Upload custom sound reactions that anyone in this server can use. Nitro members will be able to access these sounds in any server on Discord."), p))
        .child(row().child(locked(primary("sound-add", tr("Upload Sound"), p, move |s, tx| s.add_sound(&g, tx)), !may.add)))
        .children(may.note(p))
        .child(rule(p));
    if let Some(note) = waiting(s, &path, p) {
        return out.child(note);
    }
    let v = s.admin.lists[&path].as_ref().unwrap_or(&Value::Null);
    let list = v["items"].as_array().or(v.as_array()).map_or(&[][..], Vec::as_slice);
    let info = server(s, guild);
    let slots = super::boosts::room(info, number(info, "premium_tier")).sounds as usize;
    let rows = list.iter().map(|e| {
        let (id, name) = (str_of(e, "sound_id").to_owned(), str_of(e, "name").to_owned());
        let (old, sound, g) = (e.clone(), e.clone(), guild.to_owned());
        let fixed = !may.change(s, e);
        table_row(format!("sound-{id}"), p)
            .child(cell(56.0, text(e["emoji_name"].as_str().unwrap_or("🔊").to_owned()).font(style(20.0, 400.0)).color(p.text)))
            .child(cell(0.0, text(name.clone()).font(style(15.0, 500.0)).color(p.text).w_full().max_lines(1)))
            .children(by_too.then(|| cell(180.0, by(s, e, p))))
            .child(round(format!("sound-play-{id}"), tr("Play"), &icons::PLAY, p.muted, p, move |s, _| s.preview_sound(&sound)))
            .child(locked(round(format!("sound-edit-{id}"), tr("Edit"), &icons::EDIT, p.muted, p, move |s, tx| s.edit_sound(&g, Some(&old), None, tx)), fixed))
            .child(locked(cross(&path, &id, &name, tr("Delete sound"), p), fixed))
    });
    let mut names = vec![(tr("Emoji"), 56.0), (tr("Name"), 0.0)];
    names.extend(by_too.then(|| (tr("Uploaded By"), 312.0)));
    out.child(strong(&tf!("{free} Slots of {slots} available", free = slots.saturating_sub(list.len()), slots = slots), p))
        .child(heads(&names, p))
        .child(divider(p.selected))
        .children(rows)
}

impl State {
    fn add_sound(&mut self, guild: &str, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: tr("Choose a sound (MP3 or OGG, up to 512 KB)").into(),
            filters: vec![(tr("Sounds").into(), ["mp3", "ogg"].map(String::from).to_vec())],
            ..Default::default()
        };
        let g = guild.to_owned();
        tx.open_files(options, move |s: &mut State, result, tx| {
            use base64::Engine;
            let file = match result {
                Ok(paths) => paths.and_then(|p| p.into_iter().next()),
                Err(e) => return s.overlays.notice = Some(tf!("File picker failed: {e}", e = e)),
            };
            let Some(file) = file else { return };
            if std::fs::metadata(&file).is_ok_and(|m| m.len() > 512 << 10) {
                return s.overlays.notice = Some(tr("Sounds must be under 512 KB.").into());
            }
            let kind = if file.extension().is_some_and(|e| e.eq_ignore_ascii_case("ogg")) { "ogg" } else { "mpeg" };
            match std::fs::read(&file) {
                Ok(b) => {
                    let sound = format!("data:audio/{kind};base64,{}", base64::engine::general_purpose::STANDARD.encode(b));
                    s.edit_sound(&g, None, Some(sound), tx);
                }
                Err(e) => s.overlays.notice = Some(tf!("Can't use {display}: {e}", display = file.display(), e = e)),
            }
        });
    }

    fn edit_sound(&mut self, guild: &str, old: Option<&Value>, sound: Option<String>, tx: &mut Tx) {
        let list = format!("/guilds/{guild}/soundboard-sounds");
        let id = old.map(|o| str_of(o, "sound_id").to_owned());
        let volume = old.and_then(|o| o["volume"].as_f64()).unwrap_or(1.0);
        let fields = vec![
            Field::text("name", tr("Sound Name"), old.map_or("", |o| str_of(o, "name"))),
            Field::text("emoji", tr("Related Emoji"), old.map_or("", |o| str_of(o, "emoji_name"))),
            Field::text("volume", tr("Sound Volume (0 to 100)"), &format!("{:.0}", volume * 100.0)),
        ];
        let (heading, action) = if id.is_some() { (tr("Edit Sound"), tr("Save")) } else { (tr("Upload a Sound"), tr("Upload")) };
        self.open_dialog(Dialog::new(heading, action, fields, move |s, v, _| {
            let name = v.text("name");
            if !(2..=32).contains(&name.chars().count()) {
                return s.dialog_error(tr("A sound's name has 2 to 32 characters."));
            }
            let Some(volume) = v.text("volume").parse::<f64>().ok().filter(|v| (0.0..=100.0).contains(v)) else {
                return s.dialog_error(tr("The volume is a number from 0 to 100."));
            };
            let emoji = Some(v.text("emoji")).filter(|e| !e.is_empty());
            let mut body = json!({"name": name, "volume": volume / 100.0, "emoji_name": emoji});
            let request = match (&id, &sound) {
                (Some(id), _) => Request::patch(format!("{list}/{id}"), body),
                (None, sound) => {
                    body["sound"] = json!(sound);
                    Request::post(list.clone(), body)
                }
            };
            s.submit_to_list(request, &list);
        }), tx);
    }
}

// Invites

fn paused_until(g: &Value, key: &str) -> Option<i64> {
    let at = crate::model::epoch_seconds(g["incidents_data"][key].as_str()?)?;
    (at > crate::clock::seconds()).then_some(at)
}

fn left(seconds: i64) -> String {
    let (d, h, m, s) = (seconds / 86400, seconds / 3600 % 24, seconds / 60 % 60, seconds % 60);
    format!("{d:02}:{h:02}:{m:02}:{s:02}")
}

pub(super) fn invites(s: &State, guild: &str, p: &Pal) -> El {
    let path = format!("/guilds/{guild}/invites");
    let g = server(s, guild);
    let paused = has_feature(g, "INVITES_DISABLED") || paused_until(g, "invites_disabled_until").is_some();
    let mut tools = row().gap(sc(8.0));
    tools = tools.child(solid("invites-pause", if paused { tr("Enable Invites") } else { tr("Pause Invites") }, c("#da373c"), c("#a12d2f"), |s, tx| s.ask_pause(tx)));
    if let Some(channel) = s.invite_channel(guild) {
        tools = tools.child(primary("invite-new", tr("Create Invite Link"), p, move |s, tx| s.ask_invite(&channel, tx)));
    }
    let out = sheet()
        .child(title(tr("Invites"), p))
        .child(para(tr("Here's a list of all active invite links. You can revoke any one of these."), p))
        .children(paused.then(|| para(tr("Invites are paused. Nobody can join with a link."), p)))
        .child(tools);
    let list = match rows(s, &path, tr("No invites yet."), p) {
        Ok(list) => list,
        Err(note) => return out.child(note),
    };
    let now = crate::clock::seconds();
    let hidden = s.hides_personal();
    // Without room for the columns, what they say goes under the inviter.
    let wide = room(s) >= 520.0;
    let list = list.into_iter().map(|i| {
        let code = str_of(i, "code").to_owned();
        let shown = if hidden { "•••••".to_owned() } else { code.clone() };
        let uses = number(i, "uses");
        let uses = if number(i, "max_uses") > 0 { format!("{uses}/{}", number(i, "max_uses")) } else { uses.to_string() };
        let ends = i["expires_at"].as_str().and_then(crate::model::epoch_seconds).map_or("∞".to_owned(), |t| left((t - now).max(0)));
        let word = |t: String| text(t).font(style(14.0, 500.0)).color(p.body);
        let brief = (!wide).then(|| para(format!("{shown} · {} · {ends}", tf!("{uses} uses", uses = uses)), p));
        let (a, b, reload) = (code.clone(), code.clone(), path.clone());
        let line = table_row(format!("invite-row-{code}"), p)
            .child(cell(0.0, col().gap(sc(2.0)).child(if i["inviter"].is_object() { person(s, &i["inviter"], 24.0, p) } else { el() }).child(text(format!("#{}", str_of(&i["channel"], "name"))).font(style(12.0, 400.0)).color(p.muted)).children(brief)))
            .children(wide.then(|| cell(110.0, word(shown))))
            .children(wide.then(|| cell(60.0, word(uses))))
            .children(wide.then(|| cell(110.0, word(ends))))
            .child(round(format!("invite-copy-{code}"), tr("Copy"), &icons::COPY, p.muted, p, move |_, tx| tx.copy(format!("https://discord.gg/{a}"))))
            .child(round(format!("invite-revoke-{code}"), tr("Revoke"), &icons::DELETE, p.danger, p, move |s, _| s.change_list(Request::delete(format!("/invites/{b}")), &reload)));
        if paused { line.layer_opacity(0.5) } else { line }
    });
    let mut names = vec![(tr("Inviter"), 0.0)];
    if wide {
        names.extend([(tr("Invite Code"), 110.0), (tr("Uses"), 60.0), (tr("Expires"), 198.0)]);
    }
    out.child(heads(&names, p)).child(divider(p.selected)).children(list)
}

impl State {
    /// Security Actions: stops joins and DMs for some hours.
    fn ask_pause(&mut self, tx: &mut Tx) {
        let guild = self.admin.guild.clone();
        let g = server(self, &guild);
        let (joins, dms) = (paused_until(g, "invites_disabled_until").is_some(), paused_until(g, "dms_disabled_until").is_some());
        if has_feature(g, "INVITES_DISABLED") {
            let kept: Vec<Value> = g["features"].as_array().into_iter().flatten().filter(|f| *f != "INVITES_DISABLED").cloned().collect();
            return self.change_server(json!({"features": kept}));
        }
        let hours = [1u32, 2, 4, 8, 12, 24].map(|h| (h.to_string(), if h == 1 { tr("1 hour").to_owned() } else { tf!("{h} hours", h = h) }));
        let fields = vec![
            Field::choice("hours", tr("Duration"), hours, "2"),
            Field::toggle("joins", tr("Pause Invites: temporarily stop new members from joining this server via invite or vanity links."), joins || !dms),
            Field::toggle("dms", tr("Pause DMs: temporarily stop new direct messages from being sent between members in your server."), dms),
        ];
        self.open_dialog(Dialog::new(tr("Security Actions"), tr("Save"), fields, move |s, v, _| {
            let until = chrono::Utc::now() + chrono::Duration::hours(v.text("hours").parse().unwrap_or(2));
            let at = |on: bool| on.then(|| until.to_rfc3339());
            let body = json!({"invites_disabled_until": at(v.on("joins")), "dms_disabled_until": at(v.on("dms"))});
            s.submit_to_list(Request::put(format!("/guilds/{guild}/incident-actions"), body), &format!("/guilds/{guild}"));
        }), tx);
    }
}

// Access

/// The rules page's draft, from the member verification form and the server.
pub(super) fn rules_base(form: &Value, server: &Value) -> Value {
    let fields = form["form_fields"].as_array().cloned().unwrap_or_default();
    let (terms, rest): (Vec<Value>, Vec<Value>) = fields.into_iter().partition(|f| f["field_type"] == "TERMS");
    let rules = terms.first().map_or(json!([]), |t| t["values"].clone());
    json!({"enabled": has_feature(server, "MEMBER_VERIFICATION_GATE_ENABLED"), "rules": rules, "others": rest, "rule": ""})
}

pub(super) fn rules_body(d: &Draft) -> serde_json::Map<String, Value> {
    let mut fields = d.value("others").as_array().cloned().unwrap_or_default();
    let rules = d.value("rules").clone();
    if rules.as_array().is_some_and(|r| !r.is_empty()) {
        fields.insert(0, json!({"field_type": "TERMS", "label": "Read and agree to the server rules", "values": rules, "required": true, "description": null, "automations": null}));
    }
    let mut body = serde_json::Map::new();
    body.insert("enabled".into(), d.value("enabled").clone());
    body.insert("form_fields".into(), fields.into());
    body
}

pub(super) fn access(s: &State, guild: &str, p: &Pal) -> El {
    let g = server(s, guild);
    let now = if has_feature(g, "DISCOVERABLE") { 2 } else { usize::from(has_feature(g, "MEMBER_VERIFICATION_MANUAL_APPROVAL")) };
    let ways = [
        (&icons::LOCK, tr("Invite Only"), tr("People can join your server directly with an invite")),
        (&icons::UNREAD, tr("Apply to Join"), tr("People must submit an application and be approved to join")),
        (&icons::GLOBE, tr("Discoverable"), tr("Anyone can join your server directly through Server Discovery")),
    ];
    let beside = room(s) >= 480.0;
    let ways = ways.into_iter().enumerate().map(|(i, (glyph, name, hint))| {
        let on = i == now;
        let color = if on { p.text } else { p.muted };
        let url = format!("https://discord.com/channels/{guild}");
        let way = if beside { col().w(0.0).grow(1.0).min_w(0.0).min_h(sc(140.0)) } else { col().w_full() };
        let way = way
            .key(format!("access-{i}"))
            .role("radio")
            .label(name)
            .description(hint)
            .checked(on)
            .focusable(true)
            .padding(sc(16.0))
            .gap(sc(8.0))
            .items_center()
            .radius(sc(8.0))
            .chosen(on, p)
            .child(rune::icon(glyph, sc(24.0)).color(color))
            .child(text(name).font(style(16.0, 600.0)).color(color))
            .child(text(hint).font(style(12.0, 500.0)).color(color).w_full().wrap().align(rune::Align::Center));
        // Switching takes steps only Discord's own page has.
        way.on_press(move |s: &mut State, tx: &mut Tx| {
            if !on {
                s.follow_link(&url, tx)
            }
        })
    });
    let mut out = sheet()
        .child(title(tr("Access"), p))
        .child(
            col()
                .w_full()
                .gap(sc(8.0))
                .child(strong(tr("How can people join your server?"), p))
                .child(para(tr("Keep your server private, or open it up for more people to join."), p))
                .child(if beside { row() } else { col() }.w_full().padding(sc(8.0)).radius(sc(10.0)).fill(p.input).children(ways))
                .child(para(tr("Changing this opens Discord in your browser."), p)),
        )
        .child(rule(p));
    if let Some(note) = waiting(s, &format!("/guilds/{guild}/member-verification"), p) {
        return out.child(note);
    }
    let d = &s.admin.draft;
    let on = d.on("enabled");
    out = out.child(switch_row("access-rules", tr("Server Rules"), tr("Members must agree to rules before they can chat or interact in the server."), on, p, move |s, _| {
        s.admin.draft.put("enabled", (!on).into())
    }));
    let rules: Vec<String> = d.value("rules").as_array().into_iter().flatten().filter_map(|r| r.as_str().map(str::to_owned)).collect();
    let full = rules.len() >= 16;
    let listed = rules.iter().enumerate().map(|(i, r)| {
        let rest: Vec<String> = rules.iter().enumerate().filter(|(n, _)| *n != i).map(|(_, r)| r.clone()).collect();
        row()
            .key(format!("rule-{i}"))
            .w_full()
            .min_h(sc(44.0))
            .px(sc(12.0))
            .gap(sc(8.0))
            .center_y()
            .radius(sc(4.0))
            .fill(p.input)
            .child(text(format!("{}. {r}", i + 1)).font(style(16.0, 400.0)).color(p.text).grow(1.0).shrink().wrap())
            .child(round(format!("rule-remove-{i}"), tr("Remove"), &icons::DELETE, p.muted, p, move |s, _| s.admin.draft.put("rules", json!(rest))))
    });
    let examples = [tr("Be civil and respectful"), tr("No spam or self-promotion"), tr("No age-restricted or obscene content"), tr("Help keep things safe")];
    let examples = examples.into_iter().filter(|e| !rules.iter().any(|r| r == e)).map(|e| {
        el().key(format!("example-{e}"))
            .role("button")
            .label(e)
            .focusable(true)
            .max_w_full()
            .px(sc(12.0))
            .py(sc(8.0))
            .radius(sc(16.0))
            .fill(p.panel)
            .reacts(p.hover)
            .child(text(e).font(style(14.0, 500.0)).color(p.muted).wrap().shrink())
            .on_press(move |s: &mut State| s.add_rule(e))
    });
    let mut body = card(p).padding(sc(16.0)).gap(sc(10.0)).child(field_label(tr("Rules"), p)).children(listed);
    if !full {
        body = body
            .child(input(s, "rule", tr("Enter a rule"), p).placeholder(tr("Enter a rule"), p.muted).on_submit(|s: &mut State, _: &mut Tx| s.add_typed_rule()))
            .child(link("rule-new", tr("+  Add a rule"), p.text, |s, _| s.add_typed_rule()).w_full().radius(sc(4.0)).border(1.0, p.hover))
            .child(field_label(tr("Example rules"), p))
            .child(row().w_full().flex_wrap().gap(sc(8.0)).children(examples));
    }
    out.child(body)
}

impl State {
    pub(super) fn add_typed_rule(&mut self) {
        let rule = self.admin.draft.typed("rule").trim().to_owned();
        self.add_rule(&rule);
        self.admin.draft.type_in("rule", "");
    }

    fn add_rule(&mut self, rule: &str) {
        let mut list = self.admin.draft.value("rules").as_array().cloned().unwrap_or_default();
        if !rule.is_empty() && list.len() < 16 {
            list.push(rule.into());
            self.admin.draft.put("rules", list.into());
        }
    }
}

// Integrations

pub(super) fn integrations(s: &State, guild: &str, p: &Pal) -> El {
    let hooks = format!("/guilds/{guild}/webhooks");
    let count = s.admin.lists.get(&hooks).and_then(|r| r.as_ref().ok()).and_then(Value::as_array).map(Vec::len);
    if s.admin.sub {
        return webhooks(s, guild, &hooks, p);
    }
    let mut out = sheet().child(title(tr("Integrations"), p)).child(para(tr("Customize your server with integrations. Manage webhooks, followed channels, and apps, as well as Twitch and YouTube settings for creators."), p)).child(rule(p));
    let line = |key: String, glyph: El, name: &str, hint: String| {
        card(p).key(key).child(
            row()
                .w_full()
                .padding(sc(16.0))
                .gap(sc(16.0))
                .center_y()
                .child(glyph)
                .child(col().grow(1.0).shrink().gap(sc(2.0)).child(strong(name, p)).child(para(hint, p))),
        )
    };
    if s.powers(guild) & perm::MANAGE_WEBHOOKS != 0 {
        let hint = count.map_or(tr("Loading…").to_owned(), |n| tf!("{n} webhooks", n = n));
        out = out.child(
            line("integration-webhooks".into(), rune::icon(&icons::LINK, sc(24.0)).color(p.muted), tr("Webhooks"), hint)
                .role("button")
                .label(tr("Webhooks"))
                .focusable(true)
                .reacts(p.hover)
                .on_press(|s: &mut State| s.admin.sub = true),
        );
    }
    let path = format!("/guilds/{guild}/integrations");
    if s.powers(guild) & perm::MANAGE_GUILD == 0 {
        return out;
    }
    out = out.child(field_label(tr("Bots and Apps"), p));
    let list = match rows(s, &path, tr("No apps in this server yet."), p) {
        Ok(l) => l,
        Err(note) => return out.child(note),
    };
    out.children(list.into_iter().map(|i| {
        let (id, name) = (str_of(i, "id").to_owned(), str_of(i, "name").to_owned());
        let bot = &i["application"]["bot"];
        let face = if bot.is_object() {
            let u: User = serde_json::from_value(bot.clone()).unwrap_or_default();
            avatar(s, &name, &u.id, 40.0, u.avatar_url(), p)
        } else {
            avatar(s, &name, &id, 40.0, None, p)
        };
        let hint = i["user"]["username"].as_str().map_or(String::new(), |u| tf!("Added by {u}", u = u));
        let (target, reload, what) = (format!("{path}/{id}"), path.clone(), name.clone());
        let remove = link(format!("integration-remove-{id}"), tr("Remove"), p.danger, move |s, tx| {
            s.ask_delete(tr("Remove the app"), tf!("Remove {name} from this server? Its webhooks go too, and its bot is kicked.", name = what), Request::delete(target.clone()), &reload, tx)
        });
        card(p).child(row().w_full().pr(sc(8.0)).center_y().child(line(format!("integration-{id}"), face, &name, hint).grow(1.0).shrink()).child(remove))
    }))
}

fn webhooks(s: &State, guild: &str, path: &str, p: &Pal) -> El {
    let g = guild.to_owned();
    let out = sheet()
        .child(
            row()
                .gap(sc(8.0))
                .center_y()
                .child(link("webhooks-back", tr("Integrations"), p.muted, |s, _| s.admin.sub = false).px(0.0))
                .child(text("›").font(style(16.0, 600.0)).color(p.muted))
                .child(title(tr("Webhooks"), p)),
        )
        .child(para(tr("Webhooks are a simple way to post messages from other apps and websites into Discord using internet magic."), p))
        .child(rule(p))
        .child(row().child(primary("webhook-add", tr("New Webhook"), p, move |s, tx| s.edit_webhook(&g, None, tx))));
    let list = match rows(s, path, tr("No webhooks."), p) {
        Ok(l) => l,
        Err(note) => return out.child(note),
    };
    out.children(list.into_iter().map(|w| {
        let id = str_of(w, "id").to_owned();
        let open = s.admin.open_row.as_deref() == Some(&id);
        let place = s.channel(str_of(w, "channel_id")).map_or(String::new(), |c| c.title());
        let name = str_of(w, "name").to_owned();
        let url = w["avatar"].as_str().map(|h| format!("https://cdn.discordapp.com/avatars/{id}/{h}.png?size=64"));
        let mut hint = tf!("Created on {when}", when = people::profile::created(&id).unwrap_or_default());
        if let Some(u) = w["user"]["username"].as_str() {
            hint.push_str(&tf!(" by {who}", who = u));
        }
        let mut body = card(p).child(
            row()
                .key(format!("webhook-{id}"))
                .role("button")
                .label(name.clone())
                .focusable(true)
                .w_full()
                .padding(sc(16.0))
                .gap(sc(16.0))
                .center_y()
                .radius(sc(8.0))
                .reacts(p.hover)
                .child(avatar(s, &name, &id, 40.0, url, p))
                .child(col().grow(1.0).shrink().gap(sc(2.0)).child(strong(&name, p)).child(para(hint, p)))
                .child(text(if open { "⌄" } else { "›" }).font(style(20.0, 600.0)).color(p.muted))
                .on_press({
                    let id = id.clone();
                    move |s: &mut State| s.admin.open_row = (s.admin.open_row.as_deref() != Some(&id)).then(|| id.clone())
                }),
        );
        if open {
            let mut tools = row().gap(sc(8.0));
            if let Some(token) = w["token"].as_str() {
                let url = format!("https://discord.com/api/webhooks/{id}/{token}");
                tools = tools.child(solid(format!("webhook-copy-{id}"), tr("Copy Webhook URL"), c("#4e5058"), c("#6d6f78"), move |s, tx| {
                    tx.copy(url.clone());
                    s.toast(tr("Copied"));
                }));
            }
            let (g, old) = (guild.to_owned(), w.clone());
            tools = tools.child(solid(format!("webhook-edit-{id}"), tr("Edit"), c("#4e5058"), c("#6d6f78"), move |s, tx| s.edit_webhook(&g, Some(&old), tx)));
            let (reload, target, what) = (path.to_owned(), format!("/webhooks/{id}"), name.clone());
            tools = tools.child(link(format!("webhook-delete-{id}"), tr("Delete Webhook"), p.danger, move |s, tx| {
                s.ask_delete(tr("Delete webhook"), tf!("Delete {name}? Whatever posts with it stops working.", name = what), Request::delete(target.clone()), &reload, tx)
            }));
            body = body.child(col().w_full().px(sc(16.0)).pb(sc(16.0)).gap(sc(12.0)).child(divider(p.selected)).child(tools));
        }
        col().w_full().gap(sc(8.0)).child(field_label(&tf!("Posting to #{place}", place = place), p)).child(body)
    }))
}

// Safety Setup and AutoMod

pub(super) fn safety(s: &State, guild: &str, p: &Pal) -> El {
    let out = sheet().child(title(tr("Safety Setup"), p));
    if let Some(note) = waiting(s, &format!("/guilds/{guild}"), p) {
        return out.child(note);
    }
    let g = server(s, guild);
    let community = has_feature(g, "COMMUNITY");
    let levels = [
        (tr("None"), tr("Unrestricted"), None),
        (tr("Low"), tr("Must have a verified email on their Discord account."), Some(c("#4f9a51"))),
        (tr("Medium"), tr("Must also be registered on Discord for longer than 5 minutes."), Some(c("#c9a059"))),
        (tr("High"), tr("Must also be a member of this server for longer than 10 minutes."), Some(c("#c67a42"))),
        (tr("Highest"), tr("Must have a verified phone on their Discord account."), Some(c("#c5423d"))),
    ];
    let now = number(g, "verification_level") as usize;
    let levels = levels.into_iter().enumerate().map(|(i, (name, hint, mark))| {
        let fixed = community && i == 0;
        let hint = if fixed { tr("Community servers need at least the Low level.") } else { hint };
        let row = answer(format!("verify-{i}"), name, hint, mark, now == i, p, move |s, _| s.change_server(json!({"verification_level": i})));
        locked(row, fixed)
    });
    let filter = number(g, "explicit_content_filter");
    let filters = [
        (2u64, tr("Filter messages from all members"), tr("All messages will be filtered for sensitive content.")),
        (1, tr("Filter messages from server members without roles"), tr("Messages from server members without a role will be filtered for sensitive content.")),
        (0, tr("Do not filter"), tr("Messages will not be filtered for sensitive content.")),
    ];
    let filters = filters.into_iter().map(|(n, name, hint)| {
        let fixed = community && n != 2;
        let hint = if fixed { tr("Community servers filter messages from everyone.") } else { hint };
        let row = answer(format!("filter-{n}"), name, hint, None, filter == n, p, move |s, _| s.change_server(json!({"explicit_content_filter": n})));
        locked(row, fixed)
    });
    let owner = g["owner_id"].as_str().is_some_and(|o| s.is_me(o));
    let mfa = number(g, "mfa_level") == 1;
    let (path, reload) = (format!("/guilds/{guild}/mfa"), format!("/guilds/{guild}"));
    let block = |name: &str, hint: &str, list: Vec<El>| col().w_full().gap(sc(8.0)).child(strong(name, p)).child(para(hint, p)).children(list);
    out.child(block(
        tr("Verification Level"),
        tr("Members of the server must meet the following criteria before they can send messages in text channels or initiate a direct message conversation. If a member has an assigned role and server onboarding is not enabled, this does not apply."),
        levels.collect(),
    ))
    .child(rule(p))
    .child(locked(
        switch_row(
            "safety-mfa",
            tr("Require 2FA for moderator actions"),
            if owner { tr("Moderators must have two-factor authentication enabled to ban, kick, time out, or delete messages.") } else { tr("This setting can only be changed by a server owner with 2FA enabled on their account.") },
            mfa,
            p,
            move |s, _| s.change_list(Request::post(path.clone(), json!({"level": u8::from(!mfa)})), &reload),
        ),
        !owner,
    ))
    .child(rule(p))
    .child(block(tr("Sensitive content filters"), tr("Choose if server members can share image-based media detected by our sensitive content filters. This setting will apply to channels that are not age-restricted."), filters.collect()))
}

pub(super) fn automod(s: &State, guild: &str, p: &Pal) -> El {
    let path = format!("/guilds/{guild}/auto-moderation/rules");
    let out = sheet().child(title(tr("AutoMod"), p)).child(para(tr("Give your mods a break while keeping your server safe! Set up filters to moderate content and automate a custom response when they're found, and AutoMod will make it happen."), p));
    if let Some(note) = waiting(s, &path, p) {
        return out.child(note);
    }
    let list: Vec<&Value> = s.admin.lists[&path].as_ref().ok().and_then(Value::as_array).into_iter().flatten().collect();
    let chips = |kinds: Vec<u64>| {
        row().w_full().flex_wrap().gap(sc(6.0)).children(kinds.into_iter().map(|k| {
            let words = match k {
                1 => tr("⊗ block message"),
                2 => tr("# send alert"),
                3 => tr("◷ timeout member"),
                _ => tr("⊗ block interactions"),
            };
            el().px(sc(6.0)).py(sc(2.0)).radius(sc(4.0)).fill(p.panel).child(text(words).font(style(12.0, 500.0)).color(p.muted))
        }))
    };
    // Beside the words, the buttons would leave them no room in a narrow window.
    let under = room(s) < 480.0;
    let line = |key: String, glyph: &str, name: &str, hint: &str, kinds: Vec<u64>, end: Vec<El>| {
        let (below, beside) = if under { (Some(row().gap(sc(8.0)).center_y().children(end)), Vec::new()) } else { (None, end) };
        card(p).key(key).child(
            row()
                .w_full()
                .padding(sc(16.0))
                .gap(sc(16.0))
                .center_y()
                .child(el().size(sc(32.0), sc(32.0)).center().radius(sc(16.0)).fill(p.panel).child(text(glyph.to_owned()).font(style(15.0, 700.0)).color(p.text)))
                .child(
                    col()
                        .w(0.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(sc(6.0))
                        .child(strong(name, p).w_full().wrap())
                        .children((!hint.is_empty()).then(|| para(hint, p)))
                        .child(chips(kinds))
                        .children(below),
                )
                .children(beside),
        )
    };
    let glyph = |kind: u64| match kind {
        5 => "@",
        3 => "☹",
        6 => "☺",
        _ => "≡",
    };
    let rules = list.iter().map(|r| {
        let id = str_of(r, "id").to_owned();
        let kind = number(r, "trigger_type");
        let on = r["enabled"] == true;
        let name = str_of(r, "name").to_owned();
        let (target, reload, g, old) = (format!("{path}/{id}"), path.clone(), guild.to_owned(), (*r).clone());
        let (flip, back) = (target.clone(), reload.clone());
        let what = name.clone();
        let end = vec![
            round(format!("rule-edit-{id}"), tr("Edit"), &icons::EDIT, p.muted, p, move |s, tx| s.edit_rule(&g, Some(&old), tx)),
            round(format!("rule-delete-{id}"), tr("Delete"), &icons::DELETE, p.danger, p, move |s, tx| s.ask_delete(tr("Delete rule"), tf!("Delete {name}?", name = what), Request::delete(target.clone()), &reload, tx)),
            switch(format!("rule-flip-{id}"), &name, on, p, move |s, _| s.change_list(Request::patch(flip.clone(), json!({"enabled": !on})), &back)),
        ];
        let kinds = r["actions"].as_array().into_iter().flatten().filter_map(|a| a["type"].as_u64()).collect();
        let about = KINDS.iter().find(|k| k.0 == kind).map_or("", |k| tr(k.1));
        line(format!("rule-{id}"), glyph(kind), &name, about, kinds, end)
    });
    let offers = [
        (6, tr("Block Words in Member Profile Names"), tr("Prevent members from using inappropriate words in their display names."), vec![4, 2], 1),
        (5, tr("Block Mention Spam"), tr("Block messages that contain an excessive amount of role and user mentions."), vec![1, 2, 3], 1),
        (3, tr("Block Suspected Spam Content"), tr("Monitor messages, Forum posts, and threads for potentially spammy content or activity."), vec![1, 2], 1),
        (4, tr("Block Commonly Flagged Words"), tr("Flag messages that contain profanity and more."), vec![1, 2], 1),
        (1, tr("Block Custom Words"), tr("Create your own filter to block specific language from your server."), vec![1, 2, 3], 6),
    ];
    let offers = offers.into_iter().filter(|o| list.iter().filter(|r| r["trigger_type"] == o.0).count() < o.4).map(|(kind, name, hint, kinds, _)| {
        let g = guild.to_owned();
        let start = json!({"trigger_type": kind, "name": name, "enabled": true, "actions": [{"type": if kind == 6 { 4 } else { 1 }}]});
        let go = primary(format!("rule-new-{kind}"), if kind == 1 { tr("Create") } else { tr("Set Up") }, p, move |s, tx| s.edit_rule(&g, Some(&start), tx));
        line(format!("rule-offer-{kind}"), glyph(kind), name, hint, kinds, vec![go])
    });
    out.child(col().w_full().gap(sc(8.0)).children(rules).children(offers))
}

// Community

pub(super) fn community(s: &State, guild: &str, p: &Pal) -> El {
    let path = format!("/guilds/{guild}");
    if let Some(note) = waiting(s, &path, p) {
        return sheet().child(title(tr("Community"), p)).child(note);
    }
    let g = server(s, guild);
    let text_channel = |ch: &Channel| ch.kind == 0;
    if !has_feature(g, "COMMUNITY") {
        return sheet()
            .child(title(tr("Are you building a Community?"), p))
            .child(para(tr("Convert to a Community Server to access additional administrative tools that can help you moderate, run, and grow your server."), p))
            .child(para(tr("Enabling Community does not make your server publicly visible on Discord."), p))
            .child(row().child(primary("community-on", tr("Get Started"), p, |s, tx| s.ask_community(tx))));
    }
    let channels = |none: &str| channel_choices(s, guild, none, text_channel);
    let pick = |key: &'static str, name: &'static str, hint: &str| part(name, hint, p, choose(s, key, name, channels(tr("None")), p));
    let languages = [("en-US", "English, US"), ("en-GB", "English, UK"), ("es-ES", "Español"), ("fr", "Français"), ("de", "Deutsch"), ("it", "Italiano"), ("pt-BR", "Português do Brasil"), ("nl", "Nederlands"), ("pl", "Polski"), ("ru", "Русский"), ("tr", "Türkçe"), ("ja", "日本語"), ("ko", "한국어"), ("zh-CN", "中文"), ("hi", "हिन्दी")];
    let known = languages.iter().any(|l| *s.admin.draft.value("preferred_locale") == l.0);
    let odd = s.admin.draft.value("preferred_locale").as_str().filter(|_| !known).map(|l| (Value::from(l), l.to_owned()));
    let languages = languages.iter().map(|l| (Value::from(l.0), l.1.to_owned())).chain(odd).collect();
    let web = format!("https://discord.com/channels/{guild}");
    let more = |key: &str, name: &'static str| {
        let url = web.clone();
        solid(key, name, c("#4e5058"), c("#6d6f78"), move |s, tx| s.follow_link(&url, tx))
    };
    sheet()
        .child(title(tr("Community Overview"), p))
        .child(pick("rules_channel_id", tr("Rules or Guidelines Channel"), tr("Channel where Community servers display rules and/or guidelines.")))
        .child(rule(p))
        .child(pick("public_updates_channel_id", tr("Community Updates Channel"), tr("This is the channel where Discord sends announcements relevant for Community server admins and moderators.")))
        .child(rule(p))
        .child(pick("safety_alerts_channel_id", tr("Safety Notifications Channel"), tr("The channel where Discord sends safety updates and alerts for this server.")))
        .child(rule(p))
        .child(part(tr("Server Primary Language"), tr("Servers that are Discoverable will have this language set as their primary language."), p, choose(s, "preferred_locale", tr("Server Primary Language"), languages, p)))
        .child(rule(p))
        .child(part(tr("Server Description"), tr("How you describe your server. This may be displayed in external views of your server."), p, area(s, "description", tr("Server Description"), 300, p)))
        .child(rule(p))
        .child(part(
            tr("More in Discord"),
            tr("These pages open in your browser."),
            p,
            row().gap(sc(8.0)).child(more("community-insights", tr("Server Insights"))).child(more("community-discovery", tr("Discovery"))),
        ))
        .child(rule(p))
        .child(
            row()
                .w_full()
                .gap(sc(16.0))
                .center_y()
                .child(col().grow(1.0).shrink().gap(sc(4.0)).child(strong(tr("Disable Community"), p)).child(para(tr("This will remove specific features for Community servers, like Server Discovery and Server Insights."), p)))
                .child(solid("community-off", tr("Disable Community"), c("#da373c"), c("#a12d2f"), |s, tx| s.ask_community_off(tx))),
        )
}

impl State {
    fn ask_community(&mut self, tx: &mut Tx) {
        let guild = self.admin.guild.clone();
        let choices: Vec<(String, String)> = channel_choices(self, &guild, tr("Create one for me"), |ch| ch.kind == 0)
            .into_iter()
            .map(|(v, l)| (v.as_str().unwrap_or("1").to_owned(), l))
            .collect();
        let fields = vec![
            Field::note(tr("Members will need a verified email to talk, everyone's images will be filtered for sensitive content, and new members will be notified only of mentions.")),
            Field::choice("rules", tr("Rules or Guidelines Channel"), choices.clone(), "1"),
            Field::choice("updates", tr("Community Updates Channel"), choices, "1"),
            Field::toggle("agree", tr("I agree to the Community Guidelines"), false),
        ];
        self.open_dialog(Dialog::new(tr("Set up your Community Server"), tr("Finish Setup"), fields, move |s, v, _| {
            if !v.on("agree") {
                return s.dialog_error(tr("Agree to the guidelines first."));
            }
            let path = format!("/guilds/{guild}");
            let g = server(s, &guild);
            let mut features = g["features"].as_array().cloned().unwrap_or_default();
            features.push("COMMUNITY".into());
            let body = json!({"features": features, "verification_level": number(g, "verification_level").max(1), "explicit_content_filter": 2,
                "default_message_notifications": 1, "rules_channel_id": v.text("rules"), "public_updates_channel_id": v.text("updates")});
            s.submit_to_list(Request::patch(path.clone(), body), &path);
        }), tx);
    }

    fn ask_community_off(&mut self, tx: &mut Tx) {
        let ask = tr("Members lose the features only Community servers have.").to_owned();
        self.open_dialog(Dialog::confirm(tr("Disable Community"), ask, tr("Disable Community"), |s, _, _| {
            let path = format!("/guilds/{}", s.admin.guild);
            let kept: Vec<Value> = server(s, &s.admin.guild)["features"].as_array().into_iter().flatten().filter(|f| *f != "COMMUNITY").cloned().collect();
            s.submit_to_list(Request::patch(path.clone(), json!({"features": kept})), &path);
        }), tx);
    }
}

pub(super) fn welcome(s: &State, guild: &str, p: &Pal) -> El {
    let out = sheet().child(title(tr("Welcome Screen"), p)).child(para(tr("Set up a welcome screen for new members. Tell them what your server is about and which channels to visit first."), p));
    if let Some(note) = waiting(s, &format!("/guilds/{guild}/welcome-screen"), p) {
        return out.child(note);
    }
    let d = &s.admin.draft;
    let on = d.on("enabled");
    let list: Vec<Value> = d.value("welcome_channels").as_array().cloned().unwrap_or_default();
    let rows = list.iter().enumerate().map(|(i, w)| {
        let rest: Vec<Value> = list.iter().enumerate().filter(|(n, _)| *n != i).map(|(_, w)| w.clone()).collect();
        let place = s.channel(str_of(w, "channel_id")).map_or(String::new(), |c| c.title());
        table_row(format!("welcome-{i}"), p)
            .fill(p.side)
            .child(cell(32.0, text(str_of(w, "emoji_name").to_owned()).font(style(20.0, 400.0)).color(p.text)))
            .child(cell(0.0, col().gap(sc(2.0)).child(strong(str_of(w, "description"), p)).child(para(format!("#{place}"), p))))
            .child(round(format!("welcome-remove-{i}"), tr("Remove"), &icons::DELETE, p.danger, p, move |s, _| s.admin.draft.put("welcome_channels", json!(rest))))
    });
    let mut channels = col().w_full().gap(sc(8.0)).children(rows);
    if list.len() < 5 {
        channels = channels.child(row().child(primary("welcome-add", tr("Add a Channel"), p, |s, tx| s.ask_welcome(tx))));
    }
    out.child(switch_row("welcome-on", tr("Enable Welcome Screen"), "", on, p, move |s, _| s.admin.draft.put("enabled", (!on).into())))
        .child(rule(p))
        .child(part(tr("Server Description"), "", p, area(s, "description", tr("Server Description"), 140, p)))
        .child(rule(p))
        .child(part(tr("Recommended Channels"), tr("Up to 5 channels everyone can see."), p, channels))
}

impl State {
    fn ask_welcome(&mut self, tx: &mut Tx) {
        let guild = self.admin.guild.clone();
        let mut choices = channel_choices(self, &guild, "", |ch| matches!(ch.kind, 0 | 5 | 15));
        choices.remove(0);
        let choices = choices.into_iter().map(|(v, l)| (v.as_str().unwrap_or_default().to_owned(), l));
        let fields = vec![
            Field::choice("channel", tr("Channel"), choices, ""),
            Field::text("about", tr("What do people do in this channel?"), ""),
            Field::text("emoji", tr("Emoji"), ""),
        ];
        self.open_dialog(Dialog::new(tr("Add a Channel"), tr("Add"), fields, |s, v, _| {
            let about = v.text("about");
            if about.is_empty() || about.chars().count() > 50 {
                return s.dialog_error(tr("Describe the channel in up to 50 characters."));
            }
            let emoji = Some(v.text("emoji")).filter(|e| !e.is_empty());
            let mut list = s.admin.draft.value("welcome_channels").as_array().cloned().unwrap_or_default();
            list.push(json!({"channel_id": v.text("channel"), "description": about, "emoji_id": null, "emoji_name": emoji}));
            s.admin.draft.put("welcome_channels", list.into());
            s.close_dialog();
        }), tx);
    }
}

// Widget, template and custom link

fn copy_field(key: &str, shown: String, p: &Pal) -> El {
    let value = shown.clone();
    row()
        .w_full()
        .h(sc(44.0))
        .pl(sc(12.0))
        .pr(sc(4.0))
        .center_y()
        .radius(sc(4.0))
        .fill(p.input)
        .child(text(shown).font(style(16.0, 400.0)).color(p.text).w(0.0).grow(1.0).min_w(0.0).max_lines(1))
        .child(primary(key, tr("Copy"), p, move |s, tx| {
            tx.copy(value.clone());
            s.toast(tr("Copied"));
        }))
}

pub(super) fn widget(s: &State, guild: &str, p: &Pal) -> El {
    let path = format!("/guilds/{guild}/widget");
    let out = sheet().child(title(tr("Server Widget"), p)).child(para(tr("Embed the HTML widget on your website to show off your awesome Discord server!"), p));
    if let Some(note) = waiting(s, &path, p) {
        return out.child(note);
    }
    let v = s.admin.lists[&path].as_ref().unwrap_or(&Value::Null);
    let on = v["enabled"] == true;
    let options = channel_choices(s, guild, tr("No Invite"), |ch| ch.kind == 0);
    let shown = options.iter().find(|o| o.0 == v["channel_id"]).map_or(String::new(), |o| o.1.clone());
    let options = options.into_iter().map(|(v, l)| (v.as_str().unwrap_or_default().to_owned(), l)).collect();
    let (a, b) = (path.clone(), path.clone());
    let frame = format!("<iframe src=\"https://discord.com/widget?id={guild}&theme=dark\" width=\"350\" height=\"500\" allowtransparency=\"true\" frameborder=\"0\"></iframe>");
    out.child(switch_row("widget-on", tr("Enable Server Widget"), "", on, p, move |s, _| s.change_list(Request::patch(a.clone(), json!({"enabled": !on})), &a)))
        .child(rule(p))
        .child(part(
            tr("Invite Channel"),
            tr("Your widget will generate an instant invite link if a channel is selected."),
            p,
            select("widget-channel", tr("Invite Channel"), &shown, options, p, move |s, id| {
                let id = Some(id).filter(|i| !i.is_empty());
                s.change_list(Request::patch(b.clone(), json!({"channel_id": id})), &b)
            }),
        ))
        .child(rule(p))
        .child(part(tr("Server ID"), "", p, copy_field("widget-id", guild.to_owned(), p)))
        .child(part("JSON API", "", p, copy_field("widget-json", format!("https://discord.com/api/guilds/{guild}/widget.json"), p)))
        .child(part(tr("Premade Widget"), "", p, copy_field("widget-frame", frame, p)))
}

pub(super) fn template(s: &State, guild: &str, p: &Pal) -> El {
    let path = format!("/guilds/{guild}/templates");
    let beside = room(s) >= 520.0;
    let column = |name: &str, mark: &str, color: Color, list: [&str; 3]| {
        if beside { col().w(0.0).grow(1.0).min_w(0.0) } else { col().w_full() }.gap(sc(12.0)).child(text(name.to_uppercase()).font(style(12.0, 700.0)).color(p.text)).children(list.into_iter().map(|l| {
            row()
                .w_full()
                .gap(sc(12.0))
                .center_y()
                .child(el().size(sc(18.0), sc(18.0)).center().radius(sc(9.0)).fill(color).child(text(mark.to_owned()).font(style(10.0, 800.0)).color(Color::WHITE)))
                .child(text(l.to_owned()).font(style(14.0, 500.0)).color(p.body).w(0.0).grow(1.0).min_w(0.0).wrap())
        }))
    };
    let out = sheet()
        .child(title(tr("Server Template"), p))
        .child(para(tr("A server template is an easy way to share your server setup and help anyone create a server instantly."), p))
        .child(para(tr("When someone uses your server template link, they create a new server pre-filled with the same channels, roles, permissions and settings as yours."), p))
        .child(
            card(p).child(
                if beside { row() } else { col() }
                    .w_full()
                    .padding(sc(16.0))
                    .gap(sc(16.0))
                    .child(column(tr("Templates will copy:"), "✓", c("#23a55a"), [tr("Channels and channel topics"), tr("Roles and permissions"), tr("Default server settings")]))
                    .child(column(tr("Templates will not copy:"), "✕", c("#f23f43"), [tr("Messages or any content"), tr("Members or bots"), tr("Your server icon, Boosts or other perks")])),
            ),
        )
        .child(rule(p));
    if let Some(note) = waiting(s, &path, p) {
        return out.child(note);
    }
    let made = s.admin.lists[&path].as_ref().ok().and_then(|v| v.as_array()?.first());
    let Some(t) = made else {
        return out
            .child(part(tr("Template Title"), "", p, input(s, "name", tr("Template Title"), p)).children(fault(s, "name", p)))
            .child(part(tr("Template Description"), "", p, area(s, "description", tr("Template Description"), 120, p)))
            .child(row().child(primary("template-make", tr("Generate Template"), p, |s, tx| {
                s.make_template();
                s.show_fault(tx);
            })));
    };
    let code = str_of(t, "code").to_owned();
    let dirty = t["is_dirty"] == true;
    let (a, b, reload) = (format!("{path}/{code}"), format!("{path}/{code}"), path.clone());
    let back = path.clone();
    let mut tools = row().w_full().gap(sc(8.0)).center_y();
    if dirty {
        tools = tools.child(primary("template-sync", tr("Sync Template"), p, move |s, _| s.change_list(Request::put(a.clone(), json!({})), &reload)));
    }
    tools = tools.child(el().grow(1.0)).child(link("template-delete", tr("Delete Template"), p.danger, move |s, tx| {
        s.ask_delete(tr("Delete Template"), tr("The template's link stops working.").into(), Request::delete(b.clone()), &back, tx)
    }));
    out.child(part(tr("Template Title"), "", p, strong(str_of(t, "name"), p)))
        .children(t["description"].as_str().map(|d| part(tr("Template Description"), "", p, para(d, p))))
        .child(part(tr("Template Link"), "", p, copy_field("template-copy", format!("https://discord.new/{code}"), p)))
        .children(dirty.then(|| text(tr("You have unsynced changes. Update the channels, roles, and permissions in your template by syncing.")).font(style(14.0, 400.0)).color(c("#f0b232")).w_full().wrap()))
        .child(tools)
}

impl State {
    fn make_template(&mut self) {
        let path = format!("/guilds/{}/templates", self.admin.guild);
        self.admin.draft.error = None;
        let (name, about) = (self.admin.draft.typed("name").trim().to_owned(), self.admin.draft.typed("description").trim().to_owned());
        if !(2..=100).contains(&name.chars().count()) {
            return self.admin.draft.blame("name", tr("A template's title has 2 to 100 characters."));
        }
        if about.chars().count() > 120 {
            return self.admin.draft.blame("description", tf!("Use at most {most} characters.", most = 120));
        }
        let body = json!({"name": name, "description": Some(about).filter(|a| !a.is_empty())});
        self.call(Request::post(path.clone(), body), move |s, result, _| match result {
            Ok(_) => {
                s.admin.draft = Draft::default();
                s.load_list(path);
            }
            Err(e) => s.admin.draft.error = Some(e),
        });
    }
}

pub(super) fn vanity(s: &State, guild: &str, p: &Pal) -> El {
    let out = sheet().child(title(tr("Custom Invite Link"), p)).child(para(tr("Make your server easily accessible with a custom link of your choosing. Keep in mind that this makes your server publicly available to anyone who uses this link."), p));
    if !has_feature(server(s, guild), "VANITY_URL") {
        return out.child(
            card(p)
                .padding(sc(16.0))
                .gap(sc(12.0))
                .child(level_note(3, p))
                .child(para(tf!("Unlocks at Level {level}", level = 3), p))
                .child(row().child(primary("vanity-boost", tr("Open Server Boosts"), p, |s, _| s.open_tab(Tab::BoostStatus)))),
        );
    }
    let path = format!("/guilds/{guild}/vanity-url");
    if let Some(note) = waiting(s, &path, p) {
        return out.child(note);
    }
    let uses = s.admin.draft.value("uses").as_u64().unwrap_or(0);
    if s.hides_personal() {
        return out.child(para(tr("Hidden by streamer mode"), p));
    }
    out.child(part("URL", "", p, row().w_full().gap(sc(8.0)).center_y().child(text("discord.gg/").font(style(16.0, 500.0)).color(p.muted)).child(input(s, "code", tr("Custom Invite Link"), p).w(0.0).grow(1.0).min_w(0.0))).children(fault(s, "code", p)))
        .child(para(tf!("{uses} uses", uses = uses), p))
}
