//! Slash commands: the application commands Discord's command index lists, the built-in text
//! commands, and reading an invocation out of the message box.

use crate::i18n::{tf, tr};
use crate::markdown::SHRUG;
use serde::Deserialize;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

pub const SUB_COMMAND: u8 = 1;
pub const SUB_COMMAND_GROUP: u8 = 2;
pub const STRING: u8 = 3;
pub const INTEGER: u8 = 4;
pub const BOOLEAN: u8 = 5;
pub const USER: u8 = 6;
pub const CHANNEL: u8 = 7;
pub const ROLE: u8 = 8;
pub const MENTIONABLE: u8 = 9;
pub const NUMBER: u8 = 10;
pub const ATTACHMENT: u8 = 11;

/// Interaction types we send.
pub const RUN: u8 = 2;
pub const AUTOCOMPLETE: u8 = 4;

/// Command types: typed after "/", or run on a person or a message.
pub const TYPED: u8 = 1;
pub const ON_USER: u8 = 2;
pub const ON_MESSAGE: u8 = 3;

/// Discord accepts integers within ±2^53.
const MAX_INTEGER: u64 = 1 << 53;

/// Where a command index comes from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum IndexSource {
    /// Apps installed to this account rather than to a server.
    User,
    Guild(String),
    /// A DM or group DM.
    Channel(String),
}

impl IndexSource {
    pub fn path(&self) -> String {
        match self {
            Self::User => "/users/@me/application-command-index".into(),
            Self::Guild(id) => format!("/guilds/{id}/application-command-index"),
            Self::Channel(id) => format!("/channels/{id}/application-command-index"),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Choice {
    pub name: String,
    #[serde(default)]
    pub value: Value,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct CommandOption {
    #[serde(rename = "type")]
    pub kind: u8,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub choices: Vec<Choice>,
    /// Only on subcommands and subcommand groups.
    #[serde(default)]
    pub options: Vec<CommandOption>,
    #[serde(default)]
    pub channel_types: Vec<u8>,
    #[serde(default)]
    pub min_value: Option<f64>,
    #[serde(default)]
    pub max_value: Option<f64>,
    #[serde(default)]
    pub min_length: Option<usize>,
    #[serde(default)]
    pub max_length: Option<usize>,
    #[serde(default)]
    pub autocomplete: bool,
}

/// Where the message box is, which decides the commands an app allows there.
#[derive(Clone, Copy, Debug)]
pub enum Place<'a> {
    Server,
    /// A DM or group DM; `recipient` is the other side of a one-to-one DM.
    Direct { recipient: Option<&'a str> },
}

/// One invocable application command: a command, or one of its subcommands.
#[derive(Debug, PartialEq)]
pub struct SlashCommand {
    pub kind: u8,
    pub id: String,
    pub application_id: String,
    pub app_name: String,
    /// The words typed after "/": "name", "name sub" or "name group sub".
    pub path: String,
    pub description: String,
    /// Parameters, required ones first.
    pub options: Vec<CommandOption>,
    /// The subcommand group and subcommand wrapping the parameters, as (option type, name).
    nesting: Vec<(u8, String)>,
    /// The command as the index sent it: an invocation sends it back.
    raw: Arc<Value>,
    bot_id: Option<String>,
    contexts: Option<Vec<u8>>,
    dm_permission: Option<bool>,
    /// The app's own permission settings; the command's are in `raw`.
    app_permissions: Value,
}

/// Who is asking to run a command in a server.
pub struct Caller<'a> {
    pub guild: &'a str,
    pub channel: &'a str,
    pub roles: &'a [String],
    pub permissions: u64,
    pub adult_channel: bool,
}

impl SlashCommand {
    /// Whether a server's settings let us run this command; Discord hides the others.
    pub fn allowed(&self, by: &Caller) -> bool {
        if self.raw["nsfw"] == true && !by.adult_channel {
            return false;
        }
        if by.permissions == u64::MAX {
            return true;
        }
        let everywhere = by.guild.parse::<u64>().map(|g| (g - 1).to_string()).unwrap_or_default();
        let own = &self.raw["permissions"];
        let settings = [own, &self.app_permissions];
        // The command's own settings win over the app's.
        let channel = settings.iter().find_map(|p| {
            p["channels"][by.channel].as_bool().or_else(|| p["channels"][&everywhere].as_bool())
        });
        if channel == Some(false) {
            return false;
        }
        let member = settings.iter().find_map(|p| {
            let of = |id: &str| p["roles"][id].as_bool();
            let mine: Vec<bool> = by.roles.iter().filter_map(|r| of(r)).collect();
            p["user"]
                .as_bool()
                .or_else(|| (!mine.is_empty()).then(|| mine.contains(&true)))
                .or_else(|| of(by.guild))
        });
        member.unwrap_or_else(|| {
            let needed = self.raw["default_member_permissions"].as_str().and_then(|p| p.parse::<u64>().ok());
            // Zero reserves the command for administrators.
            needed.is_none_or(|n| n != 0 && by.permissions & n == n)
        })
    }

    /// Whether the app allows this command where the message box is.
    pub fn usable_in(&self, place: Place) -> bool {
        // Interaction contexts: server, the app's own DM, any other private channel.
        let context = match place {
            Place::Server => 0,
            // A bot user usually shares its application's id.
            Place::Direct { recipient: Some(user) }
                if self.bot_id.as_deref() == Some(user) || self.application_id == user =>
            {
                1
            }
            Place::Direct { .. } => 2,
        };
        match &self.contexts {
            Some(allowed) => allowed.contains(&context),
            None => context != 1 || self.dm_permission != Some(false),
        }
    }

    /// The `data` of an interaction running this command with `options`, uploading `files`.
    pub fn data(&self, mut options: Vec<Value>, files: &[String]) -> Value {
        for (kind, name) in self.nesting.iter().rev() {
            options = vec![json!({ "type": kind, "name": name, "options": options })];
        }
        let raw = &*self.raw;
        let attachments: Vec<Value> = files
            .iter()
            .enumerate()
            .map(|(id, name)| json!({ "id": id.to_string(), "filename": name }))
            .collect();
        let mut data = json!({
            "version": raw["version"],
            "id": self.id,
            // A localized index renames the command; the app expects its original name.
            "name": raw["name_default"].as_str().or(raw["name"].as_str()),
            "type": self.kind,
            "options": options,
            "application_command": raw,
            "attachments": attachments,
        });
        if let Some(guild) = raw["guild_id"].as_str() {
            data["guild_id"] = guild.into();
        }
        data
    }
}

#[derive(Deserialize)]
struct Listed {
    id: String,
    application_id: String,
    #[serde(rename = "type", default = "chat_input")]
    kind: u8,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    options: Vec<CommandOption>,
    #[serde(default)]
    contexts: Option<Vec<u8>>,
    #[serde(default)]
    dm_permission: Option<bool>,
}

fn chat_input() -> u8 {
    TYPED
}

/// The slash commands of an application command index, subcommands listed separately.
pub fn parse_index(mut index: Value) -> Vec<Arc<SlashCommand>> {
    let apps: HashMap<String, (String, Option<String>, Value)> = index["applications"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|app| {
            let id = app["id"].as_str()?.to_owned();
            let name = app["name"].as_str().unwrap_or_default().to_owned();
            let bot = app["bot_id"]
                .as_str()
                .or_else(|| app["bot"]["id"].as_str())
                .map(str::to_owned);
            Some((id, (name, bot, app["permissions"].clone())))
        })
        .collect();
    let Value::Array(listed) = index["application_commands"].take() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for raw in listed {
        let Ok(command) = Listed::deserialize(&raw) else {
            continue;
        };
        if !matches!(command.kind, TYPED | ON_USER | ON_MESSAGE) {
            continue;
        }
        let Listed {
            id,
            kind,
            application_id,
            name,
            description,
            options,
            contexts,
            dm_permission,
        } = command;
        let (app_name, bot_id, app_permissions) = apps.get(&application_id).cloned().unwrap_or_default();
        let raw = Arc::new(raw);
        let mut add = |path: String,
                       description: String,
                       nesting: Vec<(u8, String)>,
                       mut options: Vec<CommandOption>| {
            options.sort_by_key(|o| !o.required);
            out.push(Arc::new(SlashCommand {
                kind,
                id: id.clone(),
                application_id: application_id.clone(),
                app_name: app_name.clone(),
                path,
                description,
                options,
                nesting,
                raw: raw.clone(),
                bot_id: bot_id.clone(),
                contexts: contexts.clone(),
                dm_permission,
                app_permissions: app_permissions.clone(),
            }));
        };
        let grouped = options
            .iter()
            .any(|o| matches!(o.kind, SUB_COMMAND | SUB_COMMAND_GROUP));
        if !grouped {
            add(name, description, Vec::new(), options);
            continue;
        }
        for option in options {
            match option.kind {
                SUB_COMMAND => add(
                    format!("{name} {}", option.name),
                    option.description,
                    vec![(SUB_COMMAND, option.name)],
                    option.options,
                ),
                SUB_COMMAND_GROUP => {
                    for sub in option.options {
                        add(
                            format!("{name} {} {}", option.name, sub.name),
                            sub.description,
                            vec![
                                (SUB_COMMAND_GROUP, option.name.clone()),
                                (SUB_COMMAND, sub.name),
                            ],
                            sub.options,
                        );
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// Discord's built-in commands: they rewrite the message before it is sent, and `/gif` picks
/// one from a search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
    Gif,
    Me,
    Shrug,
    Spoiler,
    Tableflip,
    Unflip,
}

impl Builtin {
    pub const ALL: [Self; 6] = [
        Self::Gif,
        Self::Me,
        Self::Shrug,
        Self::Spoiler,
        Self::Tableflip,
        Self::Unflip,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Gif => "gif",
            Self::Me => "me",
            Self::Shrug => "shrug",
            Self::Spoiler => "spoiler",
            Self::Tableflip => "tableflip",
            Self::Unflip => "unflip",
        }
    }

    pub fn description(self) -> String {
        let appends = |what: &str| tf!("Appends {what} to your message", what = what);
        match self {
            Self::Gif => tr("Search for a GIF and send it").into(),
            Self::Me => tr("Displays text with emphasis").into(),
            Self::Shrug => appends("¯\\_(ツ)_/¯"),
            Self::Spoiler => tr("Marks your message as a spoiler").into(),
            Self::Tableflip => appends("(╯°□°)╯︵ ┻━┻"),
            Self::Unflip => appends("┬─┬ノ( º _ ºノ)"),
        }
    }

    /// The message to send, or None when the command needs text. `/gif` sends the result
    /// picked from its grid instead, so it never writes one here.
    pub fn apply(self, text: &str) -> Option<String> {
        let text = text.trim();
        let after = |face: &str| format!("{text} {face}").trim_start().to_owned();
        match self {
            Self::Gif => None,
            Self::Me => (!text.is_empty()).then(|| format!("_{text}_")),
            Self::Shrug => Some(after(SHRUG)),
            Self::Spoiler => (!text.is_empty()).then(|| format!("||{text}||")),
            Self::Tableflip => Some(after("(╯°□°)╯︵ ┻━┻")),
            Self::Unflip => Some(after("┬─┬ノ( º _ ºノ)")),
        }
    }
}

/// The command a draft names.
#[derive(Clone, Debug)]
pub enum Command {
    Builtin(Builtin),
    App(Arc<SlashCommand>),
}

impl Command {
    pub fn path(&self) -> &str {
        match self {
            Self::Builtin(b) => b.name(),
            Self::App(c) => &c.path,
        }
    }
}

/// Where the arguments start if `draft` invokes `path`: "/path", then whitespace or nothing.
pub fn arguments_start(draft: &str, path: &str) -> Option<usize> {
    let rest = draft.strip_prefix('/')?.strip_prefix(path)?;
    match rest.chars().next() {
        None => Some(draft.len()),
        Some(c) if c.is_whitespace() => Some(draft.len() - rest.len() + c.len_utf8()),
        Some(_) => None,
    }
}

/// A `name:value` argument in the message box.
#[derive(Clone, Debug, PartialEq)]
pub struct Argument {
    /// Index into the command's options.
    pub option: usize,
    /// Where the argument starts: its name, or the text itself when unnamed.
    pub at: usize,
    /// The value, from after the colon to the next argument.
    pub value: Range<usize>,
}

/// Splits the arguments from byte `start`. A value runs to the next option name, so it may hold
/// spaces and colons; text before the first name belongs to the first option.
pub fn arguments(draft: &str, start: usize, options: &[CommandOption]) -> Vec<Argument> {
    let mut found: Vec<Argument> = Vec::new();
    let mut boundary = true;
    for (i, c) in draft[start..].char_indices() {
        let at = start + i;
        if boundary {
            let named = options.iter().enumerate().find(|(n, o)| {
                draft[at..]
                    .strip_prefix(o.name.as_str())
                    .is_some_and(|rest| rest.starts_with(':'))
                    && !found.iter().any(|a| a.option == *n)
            });
            if let Some((option, spec)) = named {
                if let Some(previous) = found.last_mut() {
                    previous.value.end = at;
                }
                found.push(Argument {
                    option,
                    at,
                    value: at + spec.name.len() + 1..draft.len(),
                });
            }
        }
        boundary = c.is_whitespace();
    }
    let lead = start..found.first().map_or(draft.len(), |a| a.at);
    if !options.is_empty()
        && !draft[lead.clone()].trim().is_empty()
        && !found.iter().any(|a| a.option == 0)
    {
        found.insert(
            0,
            Argument {
                option: 0,
                at: start,
                value: lead,
            },
        );
    }
    found
}

/// A suggestion picked for an option, standing for a value that differs from its text.
#[derive(Clone, Debug, PartialEq)]
pub struct Picked {
    pub option: String,
    pub shown: String,
    pub value: Value,
}

/// Something a user, channel, role or mentionable option can name.
#[derive(Clone, Debug, PartialEq)]
pub struct Entity {
    pub id: String,
    /// What picking it writes: "@bob", "#general".
    pub shown: String,
    /// Another name it answers to, such as a display name.
    pub alias: Option<String>,
}

impl Entity {
    /// The names it can be typed as, without the "@" or "#".
    pub fn names(&self) -> impl Iterator<Item = &str> {
        [self.shown.get(1..), self.alias.as_deref()]
            .into_iter()
            .flatten()
    }
}

fn is_snowflake(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// The id `text` names for `option`: mention markup, a bare id, or a known name.
fn entity_id(option: &CommandOption, text: &str, entities: &[Entity]) -> Result<String, String> {
    let mention = |prefix: &str| {
        text.strip_prefix(prefix)?
            .strip_suffix('>')
            .filter(|id| is_snowflake(id))
    };
    let marked = match option.kind {
        USER => mention("<@!").or_else(|| mention("<@")),
        CHANNEL => mention("<#"),
        ROLE => mention("<@&"),
        _ => mention("<@&")
            .or_else(|| mention("<@!"))
            .or_else(|| mention("<@")),
    };
    let bare = || (text.len() >= 15 && is_snowflake(text)).then_some(text);
    if let Some(id) = marked.or_else(bare) {
        return Ok(id.to_owned());
    }
    let wanted = text.strip_prefix(['@', '#']).unwrap_or(text).to_lowercase();
    let matching = |name: fn(&Entity) -> Option<&str>| {
        let mut ids: Vec<&str> = entities
            .iter()
            .filter(|e| name(e).is_some_and(|n| n.to_lowercase() == wanted))
            .map(|e| e.id.as_str())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    };
    // A username or channel name wins over someone else's display name.
    let mut ids = matching(|e| e.shown.get(1..));
    if ids.is_empty() {
        ids = matching(|e| e.alias.as_deref());
    }
    let name = &option.name;
    match ids[..] {
        [id] => Ok(id.to_owned()),
        [] => Err(tf!("{name}: nothing here is called \"{text}\"", name = name, text = text)),
        _ => Err(tf!("{name}: several match \"{text}\", pick one from the list", name = name, text = text)),
    }
}

/// A choice value as it can be typed.
fn scalar(value: &Value) -> Cow<'_, str> {
    match value {
        Value::String(s) => Cow::Borrowed(s),
        other => Cow::Owned(other.to_string()),
    }
}

fn in_range(option: &CommandOption, n: f64) -> Result<(), String> {
    let name = &option.name;
    if let Some(min) = option.min_value.filter(|&min| n < min) {
        return Err(tf!("{name} must be at least {min}", name = name, min = min));
    }
    if let Some(max) = option.max_value.filter(|&max| n > max) {
        return Err(tf!("{name} must be at most {max}", name = name, max = max));
    }
    Ok(())
}

/// The value to send for `text`, typed into an option other than an attachment.
pub fn option_value(
    option: &CommandOption,
    text: &str,
    picked: &[Picked],
    entities: impl FnOnce() -> Vec<Entity>,
) -> Result<Value, String> {
    let name = &option.name;
    if !option.choices.is_empty() {
        let wanted = text.to_lowercase();
        return option
            .choices
            .iter()
            .find(|c| c.name.to_lowercase() == wanted)
            .or_else(|| option.choices.iter().find(|c| scalar(&c.value) == text))
            .map(|c| c.value.clone())
            .ok_or_else(|| tf!("{name} must be one of the listed choices", name = name));
    }
    if let Some(p) = picked
        .iter()
        .rev()
        .find(|p| p.option == option.name && p.shown == text)
    {
        return Ok(p.value.clone());
    }
    match option.kind {
        STRING => {
            let length = text.chars().count();
            if let Some(min) = option.min_length.filter(|&min| length < min) {
                return Err(tf!("{name} needs at least {min} characters", name = name, min = min));
            }
            if let Some(max) = option.max_length.filter(|&max| length > max) {
                return Err(tf!("{name} allows at most {max} characters", name = name, max = max));
            }
            Ok(text.into())
        }
        INTEGER => {
            let n = text
                .parse::<i64>()
                .ok()
                .filter(|n| n.unsigned_abs() <= MAX_INTEGER)
                .ok_or_else(|| tf!("{name} must be a whole number", name = name))?;
            in_range(option, n as f64)?;
            Ok(n.into())
        }
        NUMBER => {
            let n = text
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .ok_or_else(|| tf!("{name} must be a number", name = name))?;
            in_range(option, n)?;
            Ok(json!(n))
        }
        BOOLEAN => {
            // The list offers them translated.
            let (yes, no) = (tr("True"), tr("False"));
            let said = text.to_lowercase();
            if said == "true" || said == yes.to_lowercase() {
                Ok(true.into())
            } else if said == "false" || said == no.to_lowercase() {
                Ok(false.into())
            } else {
                Err(tf!("{name} must be {yes} or {no}", name = name, yes = yes, no = no))
            }
        }
        USER | CHANNEL | ROLE | MENTIONABLE => {
            entity_id(option, text, &entities()).map(Value::String)
        }
        _ => Err(tf!("{name} has a type runecord doesn't know", name = name)),
    }
}

/// A filled-in command: option values in declaration order, and the pending attachments to
/// upload (as indexes, in upload order).
#[derive(Debug, PartialEq)]
pub struct Filled {
    pub options: Vec<Value>,
    pub files: Vec<usize>,
}

/// Reads and checks every argument of `command` from the draft.
pub fn read_options(
    command: &SlashCommand,
    draft: &str,
    start: usize,
    picked: &[Picked],
    entities: impl Fn(&CommandOption) -> Vec<Entity>,
    attachments: &[&str],
) -> Result<Filled, String> {
    let args = arguments(draft, start, &command.options);
    let lead = draft[start..args.first().map_or(draft.len(), |a| a.at)].trim();
    if !lead.is_empty() {
        return Err(tf!("don't know where \"{lead}\" goes", lead = lead));
    }
    let mut filled = Filled {
        options: Vec::new(),
        files: Vec::new(),
    };
    for (i, option) in command.options.iter().enumerate() {
        let text = args
            .iter()
            .find(|a| a.option == i)
            .map_or("", |a| draft[a.value.clone()].trim());
        if text.is_empty() {
            if option.required {
                return Err(tf!("{name} is required", name = option.name));
            }
            continue;
        }
        let value = if option.kind == ATTACHMENT {
            let at = (0..attachments.len())
                .find(|n| attachments[*n] == text && !filled.files.contains(n))
                .ok_or_else(|| tf!("{name}: attach a file called \"{text}\"", name = option.name, text = text))?;
            filled.files.push(at);
            (filled.files.len() - 1).into()
        } else {
            option_value(option, text, picked, || entities(option))?
        };
        filled
            .options
            .push(json!({ "type": option.kind, "name": option.name, "value": value }));
    }
    Ok(filled)
}

/// Options for an autocomplete request: the valid ones filled in so far, and the focused one
/// with its partial text.
pub fn autocomplete_options(
    command: &SlashCommand,
    draft: &str,
    start: usize,
    picked: &[Picked],
    entities: impl Fn(&CommandOption) -> Vec<Entity>,
    focused: usize,
    typed: &str,
) -> Vec<Value> {
    let args = arguments(draft, start, &command.options);
    command
        .options
        .iter()
        .enumerate()
        .filter_map(|(i, option)| {
            if i == focused {
                return Some(json!({ "type": option.kind, "name": option.name, "value": typed, "focused": true }));
            }
            let text = draft[args.iter().find(|a| a.option == i)?.value.clone()].trim();
            if text.is_empty() || option.kind == ATTACHMENT {
                return None;
            }
            let value = option_value(option, text, picked, || entities(option)).ok()?;
            Some(json!({ "type": option.kind, "name": option.name, "value": value }))
        })
        .collect()
}

/// What Discord reports about an interaction we created, over the gateway or as a REST error.
#[derive(Clone, Debug, PartialEq)]
pub enum InteractionUpdate {
    Created {
        id: String,
        nonce: String,
    },
    Succeeded {
        id: Option<String>,
        nonce: Option<String>,
    },
    Failed {
        id: Option<String>,
        nonce: Option<String>,
        reason: String,
    },
    /// The app answered with a form.
    Form {
        id: Option<String>,
        nonce: Option<String>,
    },
    Choices {
        nonce: String,
        choices: Vec<Choice>,
    },
}

/// A snowflake-shaped nonce, unique per `sequence` within a millisecond.
pub fn nonce(unix_millis: i64, sequence: u64) -> String {
    let since = (unix_millis - 1_420_070_400_000).max(0) as u64;
    ((since << 22) | (sequence & 0x3f_ffff)).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index() -> Value {
        json!({
            "applications": [{"id": "500", "name": "ModBot", "bot_id": "501"}],
            "application_commands": [
                {"id": "600", "application_id": "500", "version": "601", "name": "ban", "description": "Ban a member",
                 "options": [
                    {"type": 3, "name": "reason", "description": "Why"},
                    {"type": 6, "name": "user", "description": "Who", "required": true},
                    {"type": 4, "name": "days", "description": "Messages to delete", "min_value": 0, "max_value": 7},
                    {"type": 3, "name": "mode", "description": "How", "choices": [{"name": "Soft ban", "value": "soft"}]}
                 ]},
                {"id": "610", "application_id": "500", "version": "611", "name": "perm", "name_default": "permissions",
                 "description": "Permissions", "guild_id": "100", "contexts": [0],
                 "options": [{"type": 2, "name": "user", "description": "Users", "options": [
                    {"type": 1, "name": "get", "description": "Read", "options": [
                        {"type": 5, "name": "verbose", "description": "More"}]}]}]},
                {"id": "620", "application_id": "500", "version": "621", "name": "Report", "type": 3}
            ]
        })
    }

    #[test]
    fn index_lists_subcommands_apart_from_context_menu_commands() {
        let mut commands = parse_index(index());
        commands.retain(|c| c.kind == TYPED);
        let paths: Vec<&str> = commands.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, ["ban", "perm user get"]);
        assert_eq!(commands[0].app_name, "ModBot");
        // Required options move to the front.
        assert_eq!(commands[0].options[0].name, "user");

        let data = commands[1].data(vec![json!({"type": 5, "name": "verbose", "value": true})], &[]);
        assert_eq!(data["name"], "permissions", "the original name, not the localized one");
        assert_eq!(data["guild_id"], "100");
        assert_eq!(data["version"], "611");
        assert_eq!(data["application_command"]["id"], "610");
        assert_eq!(
            data["options"],
            json!([{"type": 2, "name": "user", "options": [{"type": 1, "name": "get", "options": [
                {"type": 5, "name": "verbose", "value": true}]}]}])
        );

        assert!(commands[1].usable_in(Place::Server));
        assert!(!commands[1].usable_in(Place::Direct { recipient: Some("501") }));
        assert!(commands[0].usable_in(Place::Direct { recipient: Some("501") }));
    }

    #[test]
    fn values_may_hold_spaces_and_colons_and_are_checked() {
        let ban = parse_index(index())[0].clone();
        let users = |_: &CommandOption| {
            vec![
                Entity { id: "9".into(), shown: "@bob".into(), alias: Some("Robert".into()) },
                Entity { id: "8".into(), shown: "@robert".into(), alias: None },
            ]
        };
        let fill = |draft: &str| {
            let start = arguments_start(draft, "ban").unwrap();
            read_options(&ban, draft, start, &[], users, &[])
        };
        let filled = fill("/ban user:@bob reason:spam at 5:30, again mode:soft ban days:7").unwrap();
        assert_eq!(
            filled.options,
            [
                json!({"type": 6, "name": "user", "value": "9"}),
                json!({"type": 3, "name": "reason", "value": "spam at 5:30, again"}),
                json!({"type": 4, "name": "days", "value": 7}),
                json!({"type": 3, "name": "mode", "value": "soft"}),
            ]
        );
        // Text without a name fills the first option; a username beats a display name.
        assert_eq!(fill("/ban @robert").unwrap().options[0]["value"], "8");
        assert_eq!(fill("/ban <@123>").unwrap().options[0]["value"], "123");
        assert_eq!(fill("/ban reason:x").unwrap_err(), "user is required");
        assert_eq!(fill("/ban user:@bob days:8").unwrap_err(), "days must be at most 7");
        assert_eq!(fill("/ban user:@bob days:2.5").unwrap_err(), "days must be a whole number");
        assert!(fill("/ban user:@nobody").unwrap_err().contains("nothing here is called"));
        assert!(fill("/ban user:@bob mode:hard").unwrap_err().contains("choices"));
        assert!(arguments_start("/banana", "ban").is_none());
    }

    #[test]
    fn true_and_false_are_read_in_english_and_as_the_list_shows_them() {
        let option = CommandOption { kind: BOOLEAN, name: "verbose".into(), ..Default::default() };
        let read = |text: &str| option_value(&option, text, &[], Vec::new);
        assert_eq!(read("maybe").unwrap_err(), "verbose must be True or False");
        for l in &crate::i18n::LANGUAGES {
            crate::i18n::in_language(l.code, || {
                for (words, value) in [(["true", tr("True")], true), (["False", tr("False")], false)] {
                    for word in words {
                        assert_eq!(read(word), Ok(value.into()), "{}: {word}", l.code);
                        assert_eq!(read(&word.to_uppercase()), Ok(value.into()), "{}: {word}", l.code);
                    }
                }
                let refused = read("maybe").unwrap_err();
                assert!(refused.contains(tr("True")) && refused.contains(tr("False")), "{refused}");
            });
        }
    }

    #[test]
    fn attachment_options_take_pending_files_by_name() {
        let index = json!({"application_commands": [{"id": "1", "application_id": "2", "version": "3", "name": "up",
            "options": [{"type": 11, "name": "a", "required": true}, {"type": 11, "name": "b"}]}]});
        let up = parse_index(index)[0].clone();
        let draft = "/up b:image.png a:image.png";
        let start = arguments_start(draft, "up").unwrap();
        let filled = read_options(&up, draft, start, &[], |_| vec![], &["image.png", "image.png"]).unwrap();
        assert_eq!(filled.files, [0, 1], "two files with one name go to two options");
        assert_eq!(filled.options[1], json!({"type": 11, "name": "b", "value": 1}));
        let err = read_options(&up, draft, start, &[], |_| vec![], &["image.png"]).unwrap_err();
        assert!(err.starts_with("b: attach"), "{err}");
    }

    #[test]
    fn built_ins_rewrite_text() {
        assert_eq!(Builtin::Shrug.apply("oh ").unwrap(), "oh ¯\\_(ツ)_/¯");
        assert_eq!(Builtin::Shrug.apply("").unwrap(), "¯\\_(ツ)_/¯");
        assert_eq!(Builtin::Spoiler.apply("he dies").unwrap(), "||he dies||");
        assert_eq!(Builtin::Me.apply("  "), None);
    }
}
