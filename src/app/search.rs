//! Message search: Discord's filters, sorting, paging and the filter suggestions.

pub(super) mod card;
pub(super) mod panel;

use super::*;
use crate::model::percent_encode;
use chrono::{Datelike, Days, Local, Months, NaiveDate, TimeZone};
use serde_json::{Value, json};

const PAGE: u32 = 25;
/// The largest offset Discord accepts; later pages continue from the last message instead.
const MAX_OFFSET: u32 = 9975;
const DISCORD_EPOCH_MS: i64 = 1_420_070_400_000;
const HAS: [&str; 8] = ["link", "embed", "file", "image", "video", "sound", "sticker", "poll"];

/// A filter as the menu offers it.
struct Filter {
    /// What it starts with in the search box.
    prefix: &'static str,
    title: &'static str,
    example: &'static str,
    icon: &'static rune::Icon,
}

static FILTERS: [Filter; 9] = [
    Filter { prefix: "from:", title: "From a specific user", example: "from: user", icon: &icons::PERSON },
    Filter { prefix: "in:", title: "Sent in a specific channel", example: "in: channel", icon: &icons::HASH },
    Filter { prefix: "mentions:", title: "Mentions a specific user", example: "mentions: user", icon: &icons::AT },
    Filter { prefix: "has:", title: "Includes a specific type of data", example: "has: link, embed or file", icon: &icons::FILE },
    Filter { prefix: "before:", title: "Sent before a date", example: "before: 2026-12-25", icon: &icons::CALENDAR },
    Filter { prefix: "after:", title: "Sent after a date", example: "after: yesterday", icon: &icons::CALENDAR },
    Filter { prefix: "during:", title: "Sent on a day, month or year", example: "during: 2026-12", icon: &icons::CALENDAR },
    Filter { prefix: "pinned:true", title: "Pinned messages", example: "pinned: true", icon: &icons::PIN },
    Filter { prefix: "pinned:false", title: "Messages that aren't pinned", example: "pinned: false", icon: &icons::UNPIN },
];

/// One way to finish what is being typed.
struct Suggestion<'a> {
    /// Takes the place of the last token.
    replacement: String,
    title: String,
    hint: &'a str,
    lead: Lead<'a>,
}

enum Lead<'a> {
    Icon(&'static rune::Icon),
    Person(&'a User),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Newest,
    Oldest,
    Relevant,
}

/// Where a page starts: an offset, after skipping to a message once offsets run out.
#[derive(Clone, Debug, Default, PartialEq)]
struct Cursor {
    past: Option<String>,
    offset: u32,
}

#[derive(Default)]
pub struct Search {
    sort: Sort,
    total: u32,
    /// The filters and text of the shown results, encoded, without paging.
    params: Vec<(&'static str, String)>,
    /// The words of the shown results to mark.
    terms: Vec<String>,
    /// The pages up to the shown one.
    pages: Vec<Cursor>,
    /// Members looked up for a name being typed, by server and user id.
    pub(super) members: HashMap<String, HashMap<String, User>>,
    looked_up: HashSet<(String, String)>,
    query: TextEdit,
    results: Option<Vec<Message>>,
    loading: bool,
    error: Option<String>,
    /// Only the answer to this request is shown; any other is stale.
    request: u64,
    /// The panel is limited to the open channel (Ctrl+F).
    in_channel: bool,
    /// The filter menu is open over results.
    filters_open: bool,
}

impl Search {
    pub fn query(&self) -> &TextEdit {
        &self.query
    }

    /// The search box's text, bound to its input.
    pub fn query_mut(&mut self) -> &mut TextEdit {
        &mut self.query
    }

    pub fn set_query(&mut self, text: impl Into<String>) {
        self.query = TextEdit::new(text.into());
    }

    pub fn results(&self) -> Option<&[Message]> {
        self.results.as_deref()
    }

    pub fn loading(&self) -> bool {
        self.loading
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn in_channel(&self) -> bool {
        self.in_channel
    }

    /// The words results are marked with.
    pub(super) fn terms(&self) -> &[String] {
        &self.terms
    }

    /// The last query failed on its way, not for what it says.
    pub(super) fn can_retry(&self) -> bool {
        self.error.is_some() && !self.pages.is_empty()
    }

    /// A fresh panel over the whole server or conversation; any pending answer goes stale.
    pub fn open(&mut self) {
        self.cancel();
        self.in_channel = false;
        self.filters_open = false;
        self.pages.clear();
        self.results = None;
        self.error = None;
        self.loading = false;
    }

    /// Limits the open panel to the open channel.
    pub fn limit_to_channel(&mut self) {
        self.in_channel = true;
    }

    /// Makes any pending answer stale.
    pub fn cancel(&mut self) {
        self.request = self.request.wrapping_add(1);
    }

    /// Starts a request; returns its id.
    fn start(&mut self) -> u64 {
        self.cancel();
        self.loading = true;
        self.results = None;
        self.error = None;
        self.request
    }

    /// Shows an error found before asking; an answer still on its way is for the previous query.
    fn reject(&mut self, error: String) {
        self.cancel();
        self.loading = false;
        self.pages.clear();
        self.results = None;
        self.error = Some(error);
    }

    /// Takes an answer if it is for the current request.
    pub fn accept(&mut self, request: u64, messages: Vec<Message>, total: u32) {
        if request == self.request {
            self.loading = false;
            self.error = None;
            self.results = Some(messages);
            self.total = total;
        }
    }

    /// Takes a failure if it is for the current request.
    pub fn fail(&mut self, request: u64, error: String) {
        if request == self.request {
            self.loading = false;
            self.results = None;
            self.error = Some(error);
        }
    }

    /// Shows results as if answered (scenes).
    pub(super) fn show_results(&mut self, messages: Vec<Message>) {
        let words: Vec<String> = tokens(&self.query.text).into_iter().map(|t| t.0).filter(|t| !t.contains(':')).collect();
        self.terms = card::terms(&words.join(" "));
        self.loading = false;
        self.error = None;
        self.pages = vec![Cursor::default()];
        self.total = messages.len() as u32;
        self.results = Some(messages);
    }

    /// Shows a failure as if answered (scenes).
    pub(super) fn show_error(&mut self, error: String) {
        self.loading = false;
        self.pages = vec![Cursor::default()];
        self.results = None;
        self.error = Some(error);
    }
}

/// Splits a query at spaces outside double quotes; quotes are dropped.
fn tokens(query: &str) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = Vec::new();
    let (mut word, mut quoted, mut plain) = (String::new(), false, true);
    for ch in query.chars() {
        match ch {
            '"' => {
                // `"from:x"` is text, `from:"x y"` a filter.
                if word.is_empty() && !quoted {
                    plain = false;
                }
                quoted = !quoted;
            }
            c if c.is_whitespace() && !quoted => {
                if !word.is_empty() {
                    out.push((std::mem::take(&mut word), plain));
                }
                plain = true;
            }
            c => word.push(c),
        }
    }
    if !word.is_empty() {
        out.push((word, plain));
    }
    out
}

/// Where the last token of `query` starts, outside quotes.
fn last_token(query: &str) -> usize {
    let (mut start, mut quoted) = (0, false);
    for (i, ch) in query.char_indices() {
        if ch == '"' {
            quoted = !quoted;
        } else if ch.is_whitespace() && !quoted {
            start = i + ch.len_utf8();
        }
    }
    start
}

fn quote(value: &str) -> String {
    if value.contains(char::is_whitespace) {
        format!("\"{value}\"")
    } else {
        value.to_owned()
    }
}

/// The days from the first to just past the last of `2026`, `2026-12`, `2026-12-25`, `today`
/// or `yesterday`.
fn date_span(value: &str, today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let day = |d: NaiveDate| Some((d, d.checked_add_days(Days::new(1))?));
    match value.to_lowercase().as_str() {
        "today" => return day(today),
        "yesterday" => return day(today.checked_sub_days(Days::new(1))?),
        _ => {}
    }
    let parts: Vec<u32> = value
        .split('-')
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    match parts[..] {
        [y] if (2015..=9999).contains(&y) => {
            let from = NaiveDate::from_ymd_opt(y as i32, 1, 1)?;
            Some((from, from.with_year(y as i32 + 1)?))
        }
        [y, m] => {
            let from = NaiveDate::from_ymd_opt(y as i32, m, 1)?;
            Some((from, from.checked_add_months(Months::new(1))?))
        }
        [y, m, d] => day(NaiveDate::from_ymd_opt(y as i32, m, d)?),
        _ => None,
    }
}

/// The smallest message id from a local day's start.
fn day_snowflake(day: NaiveDate) -> u64 {
    let midnight = day.and_hms_opt(0, 0, 0).unwrap_or_default();
    // Where clocks skip midnight, the day starts at 01:00.
    let start = Local
        .from_local_datetime(&midnight)
        .earliest()
        .or_else(|| Local.from_local_datetime(&(midnight + chrono::Duration::hours(1))).earliest());
    let ms = start.map_or(0, |t| t.timestamp_millis());
    ((ms - DISCORD_EPOCH_MS).max(0) as u64) << 22
}

impl State {
    fn search_guild(&self) -> Option<&str> {
        self.location.guild.as_deref().filter(|g| *g != DMS && *g != FRIENDS)
    }

    /// People a filter can name: us, DM recipients or loaded members and authors.
    fn search_people(&self) -> Vec<&User> {
        let mut seen = HashSet::new();
        let guild = self.search_guild();
        let members = guild.into_iter().flat_map(|g| {
            let listed = self.guilds.members(g).into_iter().flatten().filter_map(|m| match m {
                MemberItem::Member { user, .. } => Some(user),
                MemberItem::Group { .. } => None,
            });
            listed.chain(self.search.members.get(g).into_iter().flat_map(HashMap::values))
        });
        let recipients = self
            .current_channel()
            .into_iter()
            .flat_map(|c| c.recipients.iter());
        let authors = self
            .timeline.messages
            .iter()
            .filter(|(c, _)| match guild {
                Some(g) => self.channel_guild(c) == Some(g),
                None => self.location.channel.as_deref() == Some(*c),
            })
            .flat_map(|(_, l)| l.iter().map(|m| &m.author));
        self.session.me
            .iter()
            .chain(members)
            .chain(recipients)
            .chain(authors)
            .filter(|u| !u.id.is_empty() && seen.insert(u.id.as_str()))
            .collect()
    }

    fn search_user(&self, value: &str) -> Result<String, String> {
        let value = value.trim_start_matches('@');
        if value.eq_ignore_ascii_case("me")
            && let Some(me) = &self.session.me
        {
            return Ok(me.id.clone());
        }
        let id = value.trim_matches(|c| "<@!>".contains(c));
        if id.len() >= 15 && id.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(id.to_owned());
        }
        let people = self.search_people();
        let lower = value.to_lowercase();
        people
            .iter()
            .find(|u| u.username.to_lowercase() == lower)
            .or_else(|| people.iter().find(|u| u.display().to_lowercase() == lower))
            .map(|u| u.id.clone())
            .ok_or_else(|| tf!("No one called “{value}” found. Pick a name from the list.", value = value))
    }

    fn search_channels(&self) -> impl Iterator<Item = &Channel> {
        self.search_guild()
            .and_then(|g| self.channels.get(g))
            .into_iter()
            .flatten()
            .flat_map(|c| std::iter::once(c).chain(self.thread_tools.active(&c.id).iter()))
            .filter(|c| !c.is_category())
    }

    /// The request parameters of a query, or what's wrong with it.
    fn search_params(&self, query: &str, today: NaiveDate) -> Result<Vec<(&'static str, String)>, String> {
        let mut params = Vec::new();
        let mut words = Vec::new();
        let (mut min, mut max) = (None::<u64>, None::<u64>);
        for (token, plain) in tokens(query) {
            let filter = token.split_once(':').filter(|_| plain);
            let Some((name, value)) = filter else {
                words.push(token);
                continue;
            };
            let span = || {
                date_span(value, today)
                    .ok_or_else(|| tf!("“{value}” isn't a date. Write it like 2026-12-25.", value = value))
            };
            match name.to_lowercase().as_str() {
                "from" => params.push(("author_id", self.search_user(value)?)),
                "mentions" => params.push(("mentions", self.search_user(value)?)),
                "in" => {
                    if self.search_guild().is_none() {
                        return Err(tr("in: works in servers only.").into());
                    }
                    let wanted = value.trim_start_matches('#').to_lowercase();
                    let channel = self
                        .search_channels()
                        .find(|c| c.id == wanted || c.title().to_lowercase() == wanted)
                        .ok_or_else(|| tf!("No channel called “{value}”.", value = value))?;
                    params.push(("channel_id", channel.id.clone()));
                }
                "has" => {
                    let value = value.to_lowercase();
                    if !HAS.contains(&value.as_str()) {
                        return Err(tf!("has: takes one of {join}.", join = HAS.join(", ")));
                    }
                    params.push(("has", value));
                }
                "pinned" => match value.to_lowercase().as_str() {
                    v @ ("true" | "false") => params.push(("pinned", v.to_owned())),
                    _ => return Err(tr("pinned: takes true or false.").into()),
                },
                "before" => {
                    let id = day_snowflake(span()?.0);
                    max = Some(max.map_or(id, |m| m.min(id)));
                }
                "after" => {
                    let id = day_snowflake(span()?.1).saturating_sub(1);
                    min = Some(min.map_or(id, |m| m.max(id)));
                }
                "during" => {
                    let (from, to) = span()?;
                    let (from, to) = (day_snowflake(from).saturating_sub(1), day_snowflake(to));
                    min = Some(min.map_or(from, |m| m.max(from)));
                    max = Some(max.map_or(to, |m| m.min(to)));
                }
                // A link, a time, an emoji: ordinary text.
                _ => words.push(token),
            }
        }
        if !words.is_empty() {
            params.insert(0, ("content", words.join(" ")));
        }
        params.extend(min.map(|id| ("min_id", id.to_string())));
        params.extend(max.map(|id| ("max_id", id.to_string())));
        Ok(params)
    }

    /// Runs the typed query from its first page.
    pub fn search(&mut self) {
        if self.current_search_target().is_none() {
            return;
        }
        let query = self.search.query.text.trim().to_owned();
        let params = if query.is_empty() {
            Err(tr("Enter a search term.").to_owned())
        } else {
            self.search_params(&query, Local::now().date_naive())
        };
        match params {
            Ok(params) => {
                let content = params.iter().find(|p| p.0 == "content");
                self.search.terms = content.map(|p| card::terms(&p.1)).unwrap_or_default();
                self.search.filters_open = false;
                self.search.params = params;
                self.search.pages = vec![Cursor::default()];
                self.search.total = 0;
                self.fetch_search_page();
            }
            Err(e) => {
                // An answer still on its way belongs to the previous query.
                self.search.reject(e);
            }
        }
    }

    fn fetch_search_page(&mut self) {
        let Some(target) = self.current_search_target() else {
            return;
        };
        let cursor = self.search.pages.last().cloned().unwrap_or_default();
        let mut params = self.search.params.clone();
        match self.search.sort {
            Sort::Newest => {}
            Sort::Oldest => params.push(("sort_order", "asc".into())),
            Sort::Relevant => params.push(("sort_by", "relevance".into())),
        }
        if let Some(id) = cursor.past {
            let bound = if self.search.sort == Sort::Oldest { "min_id" } else { "max_id" };
            params.retain(|p| p.0 != bound);
            params.push((bound, id));
        }
        if cursor.offset > 0 {
            params.push(("offset", cursor.offset.to_string()));
        }
        let params = params
            .iter()
            .map(|(k, v)| format!("{k}={}", percent_encode(v)))
            .collect::<Vec<_>>()
            .join("&");
        let request = self.search.start();
        self.cmd(Cmd::Search {
            target,
            params,
            request,
        });
    }

    /// Whether results follow the shown page.
    fn next_search_page(&self) -> Option<Cursor> {
        let results = self.search.results.as_ref()?;
        let shown = self.search.pages.len() as u32 * PAGE;
        if results.is_empty() || shown >= self.search.total {
            return None;
        }
        let at = self.search.pages.last()?;
        if at.offset + PAGE <= MAX_OFFSET {
            return Some(Cursor {
                past: at.past.clone(),
                offset: at.offset + PAGE,
            });
        }
        // By relevance there is no message to continue from.
        (self.search.sort != Sort::Relevant).then(|| Cursor {
            past: results.last().map(|m| m.id.clone()),
            offset: 0,
        })
    }

    fn turn_search_page(&mut self, forward: bool, tx: &mut Tx) {
        if self.search.loading {
            return;
        }
        if forward {
            let Some(next) = self.next_search_page() else {
                return;
            };
            self.search.pages.push(next);
        } else if self.search.pages.len() > 1 {
            self.search.pages.pop();
        } else {
            return;
        }
        self.fetch_search_page();
        tx.scroll_to_y("search-results", 0.0);
    }

    fn sort_search(&mut self, sort: Sort) {
        if self.search.sort == sort {
            return;
        }
        self.search.sort = sort;
        if !self.search.pages.is_empty() && self.search.error.is_none() {
            self.search.pages = vec![Cursor::default()];
            self.fetch_search_page();
        }
    }

    /// Ways to finish what's being typed.
    fn search_suggestions(&self) -> Vec<Suggestion<'_>> {
        let query = &self.search.query.text;
        let token = &query[last_token(query)..];
        let Some((name, value)) = token.split_once(':') else {
            let lower = token.to_lowercase();
            // The opened menu lists every filter, to go after the words already typed.
            let all = self.search.filters_open;
            return FILTERS
                .iter()
                .filter(|f| (all || f.prefix.starts_with(&lower)) && (f.prefix != "in:" || self.search_guild().is_some()))
                .map(|f| Suggestion {
                    replacement: if f.prefix.starts_with(&lower) { f.prefix.to_owned() } else { format!("{token} {}", f.prefix) },
                    title: tr(f.title).to_owned(),
                    hint: tr(f.example),
                    lead: Lead::Icon(f.icon),
                })
                .collect();
        };
        let typed = value.trim_matches(|c| "\"@#".contains(c)).to_lowercase();
        let name = name.to_lowercase();
        let fixed = |values: &[&str], icon: &'static rune::Icon| {
            values
                .iter()
                .filter(|v| v.starts_with(&typed) && **v != typed)
                .map(|v| Suggestion { replacement: format!("{name}:{v} "), title: v.to_string(), hint: "", lead: Lead::Icon(icon) })
                .collect()
        };
        match name.as_str() {
            "from" | "mentions" => {
                let mut people: Vec<&User> = self
                    .search_people()
                    .into_iter()
                    .filter(|u| {
                        u.username.to_lowercase().contains(&typed)
                            || u.display().to_lowercase().contains(&typed)
                    })
                    .collect();
                people.sort_by_cached_key(|u| {
                    let display = u.display().to_lowercase();
                    (!display.starts_with(&typed), display)
                });
                people
                    .into_iter()
                    .filter(|u| u.username.to_lowercase() != typed)
                    .take(8)
                    .map(|u| Suggestion {
                        replacement: format!("{name}:{} ", quote(&u.username)),
                        title: u.display().to_owned(),
                        hint: &u.username,
                        lead: Lead::Person(u),
                    })
                    .collect()
            }
            "in" => self
                .search_channels()
                .filter(|c| {
                    let title = c.title().to_lowercase();
                    title.contains(&typed) && title != typed
                })
                .take(8)
                .map(|c| {
                    let title = c.title();
                    Suggestion { replacement: format!("in:{} ", quote(&title)), title, hint: "", lead: Lead::Icon(&icons::HASH) }
                })
                .collect(),
            "has" => fixed(&HAS, &icons::FILE),
            "pinned" => fixed(&["true", "false"], &icons::PIN),
            "before" | "after" | "during" => fixed(&["today", "yesterday"], &icons::CALENDAR),
            _ => Vec::new(),
        }
    }

    fn take_search_suggestion(&mut self, replacement: &str, tx: &mut Tx) {
        let query = &self.search.query.text;
        let mut text = query[..last_token(query)].to_owned();
        text.push_str(replacement);
        let end = text.len();
        self.search.query = TextEdit::new(text);
        self.search.query.set_selection(end, end);
        self.search.filters_open = false;
        tx.focus("search-input", false);
        self.look_up_search_member();
    }

    /// Tab in the search box takes the first suggestion.
    pub(super) fn search_tab(&mut self, tx: &mut Tx) -> bool {
        if self.location.panel != Some(ChannelPanel::Search)
            || self.search.query.text.is_empty()
            || !tx.focused().is_some_and(|k| k.ends_with("search-input"))
        {
            return false;
        }
        let first = self.search_suggestions().into_iter().next().map(|first| first.replacement);
        match first {
            Some(replacement) => {
                self.take_search_suggestion(&replacement, tx);
                true
            }
            None => false,
        }
    }

    /// The orders to choose from, the one in use checked.
    fn search_sorts(&self) -> Vec<menu::MenuItem> {
        [Sort::Newest, Sort::Oldest, Sort::Relevant]
            .into_iter()
            .map(|sort| {
                let label = if sort == self.search.sort { format!("✓ {}", sort.label()) } else { sort.label().to_owned() };
                menu::MenuItem::new(label, move |s, _| s.sort_search(sort))
            })
            .collect()
    }

    /// Asks the gateway for members matching a typed name; each prefix is asked once.
    fn look_up_search_member(&mut self) {
        let query = &self.search.query.text;
        let Some((name, value)) = query[last_token(query)..].split_once(':') else {
            return;
        };
        let typed = value.trim_matches(|c| "\"@".contains(c)).to_lowercase();
        if !matches!(name.to_lowercase().as_str(), "from" | "mentions") || typed.len() < 2 {
            return;
        }
        self.look_up_members(&typed);
    }

    /// Asks the gateway for members of the open server whose name starts with `typed`.
    pub(super) fn look_up_members(&mut self, typed: &str) {
        let Some(guild) = self.search_guild().map(str::to_owned) else {
            return;
        };
        if typed.len() >= 2 && self.search.looked_up.insert((guild.clone(), typed.to_owned())) {
            self.gateway_send(json!({
                "op": 8,
                "d": {"guild_id": [guild], "query": typed, "limit": 10, "presences": false}
            }));
        }
    }

    pub(super) fn search_dispatch(&mut self, kind: &str, data: &Value) -> bool {
        if kind != "GUILD_MEMBERS_CHUNK" {
            return false;
        }
        let Some(guild) = data["guild_id"].as_str() else {
            return false;
        };
        let known = self.search.members.entry(guild.to_owned()).or_default();
        let before = known.len();
        for member in data["members"].as_array().into_iter().flatten() {
            if let Ok(user) = serde_json::from_value::<User>(member["user"].clone()) {
                known.insert(user.id.clone(), user);
            }
        }
        known.len() != before
    }
}

impl Sort {
    fn label(self) -> &'static str {
        match self {
            Sort::Newest => tr("Newest"),
            Sort::Oldest => tr("Oldest"),
            Sort::Relevant => tr("Most relevant"),
        }
    }
}

/// The filters, or what completes the one being typed.
fn menu_view(s: &State, p: &Pal) -> Option<El> {
    // Results stay in view: with a finished query, only a filter being typed suggests.
    let query = &s.search.query.text;
    let typing_filter = query[last_token(query)..].contains(':');
    if (s.search.results.is_some() || s.search.loading) && !typing_filter && !s.search.filters_open {
        return None;
    }
    let choices = s.search_suggestions();
    if choices.is_empty() {
        return None;
    }
    let heading = (!typing_filter).then(|| text(tr("Filters")).font(style(12.0, 700.0)).color(p.muted).px(sc(8.0)).pb(sc(4.0)));
    let rows = choices.into_iter().enumerate().map(|(i, choice)| {
        let Suggestion { replacement, title, hint, lead } = choice;
        let lead = match lead {
            Lead::Icon(glyph) => el().w(sc(24.0)).center().child(rune::icon(glyph, sc(18.0)).color(p.muted)),
            Lead::Person(u) => avatar(s, u.display(), &u.id, 24.0, s.avatar_url_here(u), p),
        };
        row()
            .key(format!("search-suggestion-{i}"))
            .role("button")
            .label(if hint.is_empty() { title.clone() } else { format!("{title}, {hint}") })
            .focusable(true)
            .w_full()
            .h(sc(if hint.is_empty() { 36.0 } else { 44.0 }))
            .px(sc(8.0))
            .gap(sc(10.0))
            .center_y()
            .radius(control_radius())
            .reacts(p.hover)
            .child(lead)
            .child(
                col()
                    .w(0.0)
                    .grow(1.0)
                    .min_w(0.0)
                    .child(text(title).font(style(14.0, 600.0)).color(p.text).w_full().max_lines(1))
                    .children((!hint.is_empty()).then(|| text(hint.to_owned()).font(style(12.0, 400.0)).color(p.muted).w_full().max_lines(1))),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| s.take_search_suggestion(&replacement, tx))
    });
    Some(col().key("search-menu").w_full().children(heading).children(rows))
}

/// How many results there are, the filters and the order.
fn bar_view(s: &State, p: &Pal) -> El {
    let search = &s.search;
    let total = search.results.as_ref().map(|list| search.total.max(list.len() as u32));
    let count = match total {
        None => String::new(),
        Some(0) => tr("No results").to_owned(),
        Some(1) => tr("1 result").to_owned(),
        Some(total) => tf!("{total} results", total = total),
    };
    row()
        .w_full()
        .px(sc(16.0))
        .pb(sc(8.0))
        .gap(sc(8.0))
        .center_y()
        .child(text(count).key("search-count").font(style(14.0, 600.0)).color(p.text).w(0.0).grow(1.0).min_w(0.0).max_lines(1))
        .child(icons::tool_button("search-filters", tr("Filters"), &icons::FILTER, search.filters_open, p, |s, tx| {
            s.search.filters_open = !s.search.filters_open;
            tx.scroll_to_y("search-results", 0.0);
        }))
        .child(icons::icon_button("search-sort", &tf!("Sort: {order}", order = search.sort.label()), &icons::SORT, false, p, |s, tx| {
            let at = tx.press_point().map_or(rune::PointerPress { x: 700.0, y: 120.0 }, |p| p.window());
            s.open_menu(at, s.search_sorts())
        }))
}

/// The pages before and after the shown one.
fn pages_view(s: &State, p: &Pal) -> Option<El> {
    s.search.results.as_ref()?;
    let page = s.search.pages.len();
    let next = s.next_search_page().is_some();
    (page > 1 || next).then(|| {
        let turn = |key: &str, label: &str, forward: bool| {
            dialog::button(key, label, dialog::Tone::Plain, p, move |s, tx| s.turn_search_page(forward, tx))
        };
        row()
            .w_full()
            .flex_wrap()
            .justify_center()
            .center_y()
            .gap(sc(8.0))
            .pt(sc(8.0))
            .children((page > 1).then(|| turn("search-previous", tr("Previous"), false)))
            .child(
                text(tf!("Page {page} of {pages}", page = page, pages = s.search.total.div_ceil(PAGE)))
                    .font(style(12.0, 500.0))
                    .color(p.muted),
            )
            .children(next.then(|| turn("search-next", tr("Next"), true)))
    })
}

/// Follows typing: looks up members for a half-typed name.
fn input_changed(s: &mut State) {
    s.look_up_search_member();
}

/// Every filter, before anything is typed.
pub(super) fn scene_search_menu(s: &mut State) {
    scene_main(s);
    s.show_panel(ChannelPanel::Search);
}

/// The values of a filter being typed.
pub(super) fn scene_search_filters(s: &mut State) {
    scene_search_menu(s);
    s.search.set_query("renderer has:");
}

pub(super) fn scene_search_people(s: &mut State) {
    scene_search_menu(s);
    s.search.set_query("renderer from:");
}

pub(super) fn scene_search_loading(s: &mut State) {
    scene_search_menu(s);
    s.search.set_query("renderer");
    s.search.start();
}

/// Results of several channels: long names, markdown, a spoiler, a picture, and pages to turn.
pub(super) fn scene_search_long(s: &mut State) {
    scene_search_menu(s);
    s.search.set_query("renderer");
    let shot = s.timeline.messages["20"][4].clone();
    let long = demo_user("30", "Maximiliana Featherstonehaugh-Cholmondeley of the Northern Reaches");
    let say = |id: &str, channel: &str, author: &User, content: &str| Message {
        id: id.into(),
        channel_id: channel.into(),
        author: author.clone(),
        content: content.into(),
        timestamp: "2026-12-20T05:57:03.000000+00:00".into(),
        ..Default::default()
    };
    let bob = demo_user("9", "Bob");
    let wordy = "The renderer draws every frame in one pass, and **the renderer** never waits for the disk. ".repeat(6);
    s.search.show_results(vec![
        say("901", "20", &long, "Is the Renderer meant to keep `assets/` open?"),
        say("902", "20", &bob, &wordy),
        Message { attachments: shot.attachments[..1].to_vec(), ..say("903", "22", &bob, "renderer, before and after") },
        say("904", "22", &long, "The renderer does ||something surprising|| at the end."),
        say("905", "23", &bob, "https://example.com/a/very/long/address/without/any/spaces/that/has/to/break/somewhere/renderer"),
    ]);
    s.search.total = 136;
}

/// A narrow window after opening a result: the chat, with the way back to the results.
pub(super) fn scene_search_jumped(s: &mut State) {
    scene_search_long(s);
    s.composing.take_reply();
    s.jump_from_panel("20", "13", &mut Tx::default());
}

#[cfg(test)]
mod tests {
    use super::super::rest::testing;
    use super::*;
    use tokio::sync::mpsc::UnboundedReceiver;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn sent(rx: &mut UnboundedReceiver<Cmd>) -> Option<(String, u64)> {
        let mut last = None;
        while let Ok(cmd) = rx.try_recv() {
            if let Cmd::Search { params, request, .. } = cmd {
                last = Some((params, request));
            }
        }
        last
    }

    #[test]
    fn filters_mix_with_text_and_quoted_names() {
        let (mut s, _rx) = testing::state();
        s.search.members.insert(
            "100".into(),
            [("77".to_owned(), demo_user("77", "Mary Jane"))].into(),
        );
        let params = |q: &str| s.search_params(q, day(2026, 12, 25));
        assert_eq!(
            params(r#"hello from:"mary jane" has:Image "in:not a filter" pinned:true https://x.io in:#random"#).unwrap(),
            [
                ("content", "hello in:not a filter https://x.io".to_owned()),
                ("author_id", "77".to_owned()),
                ("has", "image".to_owned()),
                ("pinned", "true".to_owned()),
                ("channel_id", s.search_channels().find(|c| c.title() == "random").unwrap().id.clone()),
            ]
        );
        assert!(params("from:nobody").unwrap_err().contains("nobody"));
        assert!(params("has:cheese").unwrap_err().contains("sticker"));
        assert!(params("before:soon").unwrap_err().contains("2026-12-25"));
    }

    #[test]
    fn date_filters_cover_whole_local_days() {
        let (s, _rx) = testing::state();
        let bound = |q: &str, key: &str| {
            let params = s.search_params(q, day(2026, 12, 25)).unwrap();
            params.iter().find(|p| p.0 == key).map(|p| p.1.parse::<u64>().unwrap())
        };
        let start = day_snowflake(day(2026, 12, 24));
        let end = day_snowflake(day(2026, 12, 25));
        assert_eq!(end - start, 86_400_000 << 22);
        assert_eq!(bound("before:2026-12-24", "max_id"), Some(start));
        assert_eq!(bound("after:2026-12-24", "min_id"), Some(end - 1));
        assert_eq!(bound("during:yesterday", "min_id"), Some(start - 1));
        assert_eq!(bound("during:yesterday", "max_id"), Some(end));
        assert_eq!(bound("during:2026", "max_id"), Some(day_snowflake(day(2027, 1, 1))));
        assert_eq!(date_span("2024-02", day(2026, 1, 1)), Some((day(2024, 2, 1), day(2024, 3, 1))));
        assert_eq!(date_span("2024-13-01", day(2026, 1, 1)), None);
    }

    #[test]
    fn pages_go_past_the_offset_limit_and_back() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.open_search(&mut tx);
        s.search.set_query("hi");
        s.search();
        let answer = |s: &mut State, request, last: &str| {
            let message = Message { id: last.into(), ..Default::default() };
            let target = s.current_search_target().unwrap();
            s.apply(
                Event::SearchResults { target, request, messages: vec![message], total: 20_000 },
                &mut Tx::default(),
            );
        };
        let (params, request) = sent(&mut rx).unwrap();
        assert_eq!(params, "content=hi");
        answer(&mut s, request, "900");
        s.turn_search_page(true, &mut tx);
        s.turn_search_page(true, &mut tx);
        let (params, request) = sent(&mut rx).unwrap();
        assert_eq!(params, "content=hi&offset=25", "a loading page can't be skipped");

        answer(&mut s, request, "800");
        s.search.pages.last_mut().unwrap().offset = MAX_OFFSET;
        s.turn_search_page(true, &mut tx);
        let (params, request) = sent(&mut rx).unwrap();
        assert_eq!(params, "content=hi&max_id=800");
        answer(&mut s, request, "700");
        s.turn_search_page(false, &mut tx);
        assert_eq!(sent(&mut rx).unwrap().0, "content=hi&offset=9975");

        s.sort_search(Sort::Oldest);
        assert_eq!(sent(&mut rx).unwrap().0, "content=hi&sort_order=asc");
    }

    #[test]
    fn suggestions_complete_filters_names_and_channels() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        s.location.panel = Some(ChannelPanel::Search);
        let first = |s: &State| s.search_suggestions().first().map(|c| c.replacement.clone());
        s.search.set_query("hello fr");
        assert_eq!(first(&s).as_deref(), Some("from:"));
        s.take_search_suggestion("from:", &mut tx);
        assert_eq!(s.search.query.text, "hello from:");
        assert!(first(&s).unwrap().starts_with("from:"));
        s.search.set_query("x in:#rand");
        assert_eq!(first(&s).as_deref(), Some("in:random "));
        s.search.set_query("from:zed");
        assert!(first(&s).is_none());
        let chunk = json!({"guild_id": s.location.guild, "members": [{"user": {"id": "55", "username": "zeddy"}}]});
        assert!(s.search_dispatch("GUILD_MEMBERS_CHUNK", &chunk));
        assert_eq!(first(&s).as_deref(), Some("from:zeddy "));
    }

    #[test]
    fn the_filter_menu_adds_to_what_is_typed_and_closes() {
        let (mut s, _rx) = testing::state();
        let mut tx = Tx::default();
        s.show_panel(ChannelPanel::Search);
        s.search.set_query("renderer");
        assert!(s.search_suggestions().is_empty(), "a plain word is no filter");
        s.search.filters_open = true;
        assert_eq!(s.search_suggestions().len(), FILTERS.len());
        let replacement = s.search_suggestions()[0].replacement.clone();
        s.take_search_suggestion(&replacement, &mut tx);
        assert_eq!(s.search.query.text, "renderer from:");
        assert!(!s.search.filters_open);
        s.location.guild = Some(DMS.into());
        s.search.set_query("");
        assert!(s.search_suggestions().iter().all(|f| f.replacement != "in:"), "a conversation has one channel");
    }

    #[test]
    fn only_the_current_request_is_answered() {
        let mut search = Search::default();
        let old = search.start();
        let current = search.start();
        search.accept(old, vec![Message::default()], 1);
        search.fail(old, "old".into());
        assert!(search.loading() && search.results().is_none() && search.error().is_none());
        search.accept(current, Vec::new(), 0);
        assert!(!search.loading() && search.results().is_some());
        search.cancel();
        search.fail(current, "late".into());
        assert!(search.error().is_none() && search.results().is_some());
    }

    #[test]
    fn failure_clears_loading_and_results() {
        let mut search = Search::default();
        let request = search.start();
        search.fail(request, "denied".into());
        assert!(!search.loading() && search.results().is_none());
        assert_eq!(search.error(), Some("denied"));
        search.start();
        assert!(search.loading() && search.error().is_none());
    }
}
