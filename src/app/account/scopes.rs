//! What the permissions an app asks for mean, in plain words.

use super::*;

/// By the name Discord gives each.
static SCOPES: &[(&str, &str)] = &[
    ("account.global_name.update", "Change your display name"),
    ("activities.invites.write", "Send invites to what you're playing"),
    ("activities.read", "See what you and your friends are playing"),
    ("activities.write", "Change what you're shown as playing"),
    ("applications.builds.read", "Read the builds of apps you develop"),
    ("applications.builds.upload", "Upload builds to apps you develop"),
    ("applications.commands", "Add its commands, and message you directly"),
    ("applications.commands.permissions.update", "Change who may use its commands in servers you manage"),
    ("applications.commands.update", "Change its own commands"),
    ("applications.entitlements", "Manage purchases in apps you develop"),
    ("applications.store.update", "Change the store pages of apps you develop"),
    ("application_identities.write", "Manage who you are in its games"),
    ("bot", "Add its bot to a server"),
    ("connections", "See the services linked to your account, hidden ones too"),
    ("dm_channels.read", "See who you have direct messages and groups with"),
    ("dm_channels.messages.read", "Read your direct and group messages"),
    ("dm_channels.messages.write", "Send direct messages as you"),
    ("email", "See your email address"),
    ("gateway.connect", "Stay connected to Discord as you"),
    ("gdm.join", "Add you to group messages"),
    ("guilds", "See which servers you're in"),
    ("guilds.channels.read", "See the channels of your servers"),
    ("guilds.join", "Join servers for you"),
    ("guilds.members.read", "See your nickname and roles in your servers"),
    ("identify", "See your username, avatar and banner"),
    ("lobbies.write", "Manage game lobbies for you"),
    ("messages.read", "Read messages in every channel Discord's own app shows you"),
    ("openid", "Confirm who you are when you log in there"),
    ("payment_sources.country_code", "See the country of your payment method"),
    ("presences.read", "See whether you and your friends are online"),
    ("presences.write", "Change whether you're shown as online"),
    ("relationships.read", "See your friends, requests and blocked people"),
    ("relationships.write", "Add, remove and block people for you"),
    ("role_connections.write", "Update what servers check before giving you a role"),
    ("rpc", "Control Discord's own app on your computer"),
    ("rpc.activities.write", "Change what you're playing through Discord's own app"),
    ("rpc.api", "Use Discord as you"),
    ("rpc.notifications.read", "Read the notifications Discord's own app shows you"),
    ("rpc.screenshare.read", "See whether you're sharing your screen"),
    ("rpc.screenshare.write", "Start and stop sharing your screen"),
    ("rpc.video.read", "See whether your camera is on"),
    ("rpc.video.write", "Turn your camera on and off"),
    ("rpc.voice.read", "See your voice settings and who is talking"),
    ("rpc.voice.write", "Change your voice settings"),
    ("sdk.social_layer_presence", "See your friends, add and remove them, and change what you're playing, from its games"),
    ("sdk.social_layer", "Use your friends, servers and direct messages in its games, sending messages as you too"),
    ("voice", "Join voice channels as you and see who is in them"),
    ("webhook.incoming", "Post messages in a channel you picked"),
];

/// What a permission allows. One we don't know is shown by Discord's name for it.
pub(super) fn words(scope: &str) -> String {
    match SCOPES.iter().find(|s| s.0 == scope) {
        Some((_, words)) => tr(words).to_owned(),
        None => tf!("Another permission: {scope}", scope = scope),
    }
}
