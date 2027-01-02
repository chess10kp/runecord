//! What the permissions an app asks for mean, in plain words.

use super::*;

/// Permissions that bring others with them. `rpc.api` isn't among them, as Discord withdrew it.
static INCLUDED: &[(&str, &[&str])] = &[
    ("rpc", &[
        "rpc.activities.write",
        "rpc.notifications.read",
        "rpc.screenshare.read",
        "rpc.screenshare.write",
        "rpc.video.read",
        "rpc.video.write",
        "rpc.voice.read",
        "rpc.voice.write",
    ]),
    ("sdk.social_layer", &[
        "sdk.social_layer_presence",
        "dm_channels.read",
        "dm_channels.messages.read",
        "dm_channels.messages.write",
        "guilds",
        "guilds.channels.read",
        "lobbies.write",
    ]),
    ("sdk.social_layer_presence", &[
        "activities.invites.write",
        "activities.read",
        "activities.write",
        "application_identities.write",
        "gateway.connect",
        "identify",
        "relationships.read",
        "relationships.write",
    ]),
    ("voice", &["gateway.connect"]),
];

/// By the name Discord gives each. Those that only stand for others are in [`INCLUDED`] alone.
static SCOPES: &[(&str, &str)] = &[
    ("account.global_name.update", "Change your display name"),
    ("activities.invites.write", "Send people invites to what you're playing, as you"),
    ("activities.read", "See the online status, custom status and activities of you and your friends, and what your friends played recently"),
    ("activities.write", "Change your online status, custom status, what you're shown as playing, and whether you get messages in games"),
    ("applications.builds.read", "Read the builds of apps you develop"),
    ("applications.builds.upload", "Upload builds to apps you develop"),
    ("applications.commands", "Add its commands, and message you directly"),
    ("applications.commands.permissions.update", "Change who may use its commands in servers you manage"),
    ("applications.commands.update", "Change its own commands"),
    ("applications.entitlements", "Manage purchases in apps you develop"),
    ("applications.store.update", "Manage the products, store pages and achievements of apps you develop"),
    ("application_identities.write", "Manage the identities that link your account to apps"),
    ("bot", "Add its bot to a server"),
    ("connections", "See the services linked to your account, hidden ones too"),
    ("dm_channels.read", "See who you have direct messages and groups with"),
    ("dm_channels.messages.read", "Read your direct and group messages"),
    ("dm_channels.messages.write", "Send, edit and delete direct messages as you"),
    ("email", "See your email address and whether it's verified"),
    ("gateway.connect", "Stay connected to Discord as you"),
    ("gdm.join", "Add you to group messages"),
    ("guilds", "See which servers you're in"),
    ("guilds.channels.read", "See the channels of your servers"),
    ("guilds.join", "Join servers for you"),
    ("guilds.members.read", "See your nickname, roles and other details in your servers"),
    ("identify", "See your username, avatar, banner, language, Nitro plan and whether you use two-factor authentication"),
    ("lobbies.write", "Manage game lobbies for you, and read and send messages in them"),
    ("messages.read", "Read messages in group chats it manages and, through Discord's own app on your computer, in every channel you see there"),
    ("openid", "Confirm who you are and see basic details of your account"),
    ("payment_sources.country_code", "See the country of your payment method"),
    ("presences.read", "See the online status, custom status and activities of you and your friends"),
    ("presences.write", "Change your online status, custom status, what you're shown as playing, and whether you get messages in games"),
    ("relationships.read", "See your friends, requests, and blocked and ignored people"),
    ("relationships.write", "Add, remove and block people for you"),
    ("role_connections.write", "Update what servers check before giving you a role"),
    ("rpc", "Control Discord's own app on your computer in every way it allows"),
    ("rpc.activities.write", "Change what you're playing through Discord's own app"),
    ("rpc.api", "Use Discord as you"),
    ("rpc.notifications.read", "Read the notifications Discord's own app shows you"),
    ("rpc.screenshare.read", "See whether you're sharing your screen"),
    ("rpc.screenshare.write", "Start and stop sharing your screen"),
    ("rpc.video.read", "See whether your camera is on"),
    ("rpc.video.write", "Turn your camera on and off"),
    ("rpc.voice.read", "See your voice settings, the voice channel you're in and who is talking"),
    ("rpc.voice.write", "Change your voice settings and how loud others are for you"),
    ("voice", "Join voice channels as you, ring people in calls, and see everyone in your servers' voice channels"),
    ("webhook.incoming", "Post messages in a channel you picked, through a webhook of its own"),
];

fn described(scope: &str) -> Option<&'static str> {
    SCOPES.iter().find(|s| s.0 == scope).map(|s| tr(s.1))
}

fn included(scope: &str) -> &'static [&'static str] {
    INCLUDED.iter().find(|s| s.0 == scope).map_or(&[], |s| s.1)
}

fn add<'a>(scope: &'a str, all: &mut Vec<&'a str>) {
    if !all.contains(&scope) {
        all.push(scope);
        for other in included(scope) {
            add(other, all);
        }
    }
}

/// Everything these permissions allow together, each thing once. One we don't know is shown by
/// Discord's name for it.
pub(super) fn allowed(scopes: &[String]) -> Vec<String> {
    let mut all = Vec::new();
    for scope in scopes {
        add(scope, &mut all);
    }
    let mut out: Vec<String> = Vec::new();
    for scope in all {
        let words = match described(scope) {
            Some(words) => words.to_owned(),
            None if !included(scope).is_empty() => continue,
            None => tf!("Another permission: {scope}", scope = scope),
        };
        if !out.contains(&words) {
            out.push(words);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every permission Discord is documented to have.
    const DOCUMENTED: &str = "account.global_name.update activities.invites.write activities.read activities.write \
        applications.builds.read applications.builds.upload applications.commands applications.commands.permissions.update \
        applications.commands.update applications.entitlements applications.store.update application_identities.write bot \
        connections dm_channels.read dm_channels.messages.read dm_channels.messages.write email gateway.connect gdm.join \
        guilds guilds.channels.read guilds.join guilds.members.read identify lobbies.write messages.read openid \
        payment_sources.country_code presences.read presences.write relationships.read relationships.write \
        role_connections.write rpc rpc.activities.write rpc.api rpc.notifications.read rpc.screenshare.read \
        rpc.screenshare.write rpc.video.read rpc.video.write rpc.voice.read rpc.voice.write voice webhook.incoming \
        sdk.social_layer_presence sdk.social_layer";

    fn of(scope: &str) -> Vec<String> {
        allowed(&[scope.to_owned()])
    }

    #[test]
    fn every_documented_permission_is_in_plain_words() {
        for scope in DOCUMENTED.split_whitespace() {
            let words = of(scope);
            assert!(!words.is_empty() && !words.iter().any(|w| w.starts_with("Another permission")), "{scope}: {words:?}");
        }
    }

    #[test]
    fn a_permission_that_brings_others_lists_them_all() {
        let social = "activities.invites.write activities.read activities.write application_identities.write gateway.connect identify \
            relationships.read relationships.write";
        let more = "dm_channels.read dm_channels.messages.read dm_channels.messages.write guilds guilds.channels.read lobbies.write";
        let rpc = DOCUMENTED.split_whitespace().filter(|s| s.starts_with("rpc.") && *s != "rpc.api").collect::<Vec<_>>().join(" ");
        for (scope, others) in [("sdk.social_layer_presence", social), ("sdk.social_layer", social), ("sdk.social_layer", more), ("voice", "gateway.connect"), ("rpc", rpc.as_str())] {
            let words = of(scope);
            for other in others.split_whitespace() {
                assert!(of(other).iter().all(|w| words.contains(w)), "{scope} leaves out {other}");
            }
        }
        let both = ["identify", "sdk.social_layer"].map(str::to_owned);
        assert_eq!(allowed(&both).len(), of("sdk.social_layer").len(), "nothing is listed twice");
    }
}
