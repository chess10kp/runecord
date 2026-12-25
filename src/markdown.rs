//! A small Discord-flavoured markdown parser: bold, italic, underline, strikethrough, inline code,
//! code blocks, bare links and mention/emoji tokens. Output is plain text plus styled byte ranges.

use crate::model::Emoji;

/// The shrug emoticon, which Discord shows with its arms rather than reading `\_` as an escape.
pub const SHRUG: &str = r"¯\_(ツ)_/¯";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Flags {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub code: bool,
    pub link: bool,
    pub mention: bool,
    /// A `<t:…>` time.
    pub time: bool,
    /// Inside `||…||`: the spoiler's number in the text, from 1. 0 outside.
    pub spoiler: u16,
}

impl Flags {
    fn any(self) -> bool {
        self.bold || self.italic || self.underline || self.strike || self.code || self.link || self.mention || self.time || self.spoiler != 0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub start: usize,
    pub end: usize,
    pub flags: Flags,
    /// Target of a `[label](url)` link, or `mention:@id`, `mention:&id`, `mention:#id`, or the
    /// Discord link a mention was made from. Bare URLs use their own text.
    pub href: Option<String>,
    /// Discord custom emoji replaced inline by the renderer when its CDN image is cached.
    pub emoji: Option<Emoji>,
}

type Setter = fn(&mut Flags);

/// Resolves \`<@id>\`-style tokens. \`kind\` is '@' (user), '&' (role) or '#' (channel), or 'L'
/// for a link to show as a mention.
pub type Resolve<'a> = &'a dyn Fn(char, &str) -> Option<String>;

/// A message is prose interleaved with blockquotes and fenced code blocks.
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Text(String),
    /// Consecutive `> ` lines, or everything after `>>> `, with the markers removed.
    Quote(String),
    /// `# `, `## ` or `### `.
    Heading(u8, String),
    /// `-# `.
    Subtext(String),
    List(Vec<ListItem>),
    Code { lang: Option<String>, body: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListItem {
    pub depth: usize,
    /// `•`, or a number such as `2.`.
    pub marker: String,
    pub text: String,
}

/// A lexical kind understood by the lightweight fenced-code highlighter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeKind {
    Keyword,
    String,
    Number,
    Comment,
    Function,
    Type,
    Punctuation,
}

/// A UTF-8 byte range in a code block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CodeRun {
    pub start: usize,
    pub end: usize,
    pub kind: CodeKind,
}

const MAX_HIGHLIGHT_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Language {
    Rust,
    Python,
    JavaScript,
    Json,
}

fn language(tag: &str) -> Option<Language> {
    match tag.trim().to_ascii_lowercase().as_str() {
        "rust" | "rs" => Some(Language::Rust),
        "python" | "py" => Some(Language::Python),
        "javascript" | "js" | "typescript" | "ts" | "jsx" | "tsx" => Some(Language::JavaScript),
        "json" | "jsonc" => Some(Language::Json),
        _ => None,
    }
}

fn keyword(lang: Language, word: &str) -> bool {
    let words: &[&str] = match lang {
        Language::Rust => &[
            "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where", "while",
        ],
        Language::Python => &[
            "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else", "except", "False", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "None", "nonlocal", "not", "or", "pass", "raise", "return", "True", "try", "while", "with", "yield",
        ],
        Language::JavaScript => &[
            "as", "async", "await", "break", "case", "catch", "class", "const", "continue", "debugger", "default", "delete", "do", "else", "export", "extends", "false", "finally", "for", "from", "function", "if", "import", "in", "instanceof", "interface", "let", "new", "null", "of", "return", "static", "super", "switch", "this", "throw", "true", "try", "typeof", "undefined", "var", "void", "while", "with", "yield",
        ],
        Language::Json => &["false", "null", "true"],
    };
    words.contains(&word)
}

fn next_non_space(src: &str, mut i: usize) -> Option<char> {
    while i < src.len() {
        let ch = src[i..].chars().next()?;
        if !ch.is_whitespace() {
            return Some(ch);
        }
        i += ch.len_utf8();
    }
    None
}

/// Highlights common lexical forms without parsing code or allocating per character.
/// Unknown languages and blocks above 64 KiB intentionally keep the plain-text fallback.
pub fn highlight_code(lang: Option<&str>, src: &str) -> Vec<CodeRun> {
    let Some(lang) = lang.and_then(language) else { return Vec::new() };
    if src.len() > MAX_HIGHLIGHT_BYTES {
        return Vec::new();
    }
    let mut runs: Vec<CodeRun> = Vec::new();
    let mut i = 0;
    let mut push = |start: usize, end: usize, kind: CodeKind| {
        debug_assert!(src.is_char_boundary(start) && src.is_char_boundary(end));
        if let Some(last) = runs.last_mut()
            && last.end == start
            && last.kind == kind
        {
            last.end = end;
        } else {
            runs.push(CodeRun { start, end, kind });
        }
    };
    while i < src.len() {
        let ch = src[i..].chars().next().expect("valid UTF-8 cursor");
        let ch_len = ch.len_utf8();
        if ch.is_whitespace() {
            i += ch_len;
            continue;
        }

        let line_comment = lang == Language::Python && src[i..].starts_with('#')
            || matches!(lang, Language::Rust | Language::JavaScript) && src[i..].starts_with("//");
        if line_comment {
            let start = i;
            i += if ch == '#' { 1 } else { 2 };
            while i < src.len() && !src[i..].starts_with('\n') {
                i += src[i..].chars().next().expect("valid UTF-8 cursor").len_utf8();
            }
            push(start, i, CodeKind::Comment);
            continue;
        }
        if matches!(lang, Language::Rust | Language::JavaScript) && src[i..].starts_with("/*") {
            let start = i;
            i += 2;
            if let Some(end) = src[i..].find("*/") {
                i += end + 2;
            } else {
                i = src.len();
            }
            push(start, i, CodeKind::Comment);
            continue;
        }

        let quote = matches!(ch, '\'' | '"' | '`')
            && (lang != Language::Rust || ch != '\'' || {
                // Rust's `'name` lifetimes are not strings. Accept a compact char literal only.
                let tail = &src[i + 1..];
                let end = tail.find('\'');
                end.is_some_and(|end| !tail[..end].chars().any(char::is_whitespace) && end <= 16)
            });
        if quote {
            let start = i;
            let triple = lang == Language::Python && ch != '`' && src[i..].starts_with(&ch.to_string().repeat(3));
            i += if triple { 3 } else { ch_len };
            let mut escaped = false;
            while i < src.len() {
                if !escaped && triple && src[i..].starts_with(&ch.to_string().repeat(3)) {
                    i += 3;
                    break;
                }
                let current = src[i..].chars().next().expect("valid UTF-8 cursor");
                if !escaped && !triple && current == ch {
                    i += current.len_utf8();
                    break;
                }
                if !triple && current == '\n' && ch != '`' {
                    break;
                }
                escaped = !escaped && current == '\\';
                if current != '\\' {
                    escaped = false;
                }
                i += current.len_utf8();
            }
            push(start, i, CodeKind::String);
            continue;
        }

        if ch.is_ascii_digit() {
            let start = i;
            if src[i..].starts_with("0x") || src[i..].starts_with("0X") {
                i += 2;
                while i < src.len() && (src.as_bytes()[i].is_ascii_hexdigit() || src.as_bytes()[i] == b'_') { i += 1; }
            } else {
                while i < src.len() && (src.as_bytes()[i].is_ascii_digit() || src.as_bytes()[i] == b'_') { i += 1; }
                if i + 1 < src.len() && src.as_bytes()[i] == b'.' && src.as_bytes()[i + 1] != b'.' && src.as_bytes()[i + 1].is_ascii_digit() {
                    i += 1;
                    while i < src.len() && (src.as_bytes()[i].is_ascii_digit() || src.as_bytes()[i] == b'_') { i += 1; }
                }
                if i < src.len() && matches!(src.as_bytes()[i], b'e' | b'E') {
                    let exponent = i;
                    i += 1;
                    if i < src.len() && matches!(src.as_bytes()[i], b'+' | b'-') { i += 1; }
                    let digits = i;
                    while i < src.len() && (src.as_bytes()[i].is_ascii_digit() || src.as_bytes()[i] == b'_') { i += 1; }
                    if digits == i { i = exponent; }
                }
            }
            while i < src.len() && (src.as_bytes()[i].is_ascii_alphabetic() || src.as_bytes()[i] == b'_') { i += 1; }
            push(start, i, CodeKind::Number);
            continue;
        }

        if ch.is_ascii_alphabetic() || ch == '_' || (lang == Language::JavaScript && ch == '$') {
            let start = i;
            i += ch_len;
            while i < src.len() {
                let next = src[i..].chars().next().expect("valid UTF-8 cursor");
                if !(next.is_ascii_alphanumeric() || next == '_' || (lang == Language::JavaScript && next == '$')) { break; }
                i += next.len_utf8();
            }
            let word = &src[start..i];
            let kind = if keyword(lang, word) {
                Some(CodeKind::Keyword)
            } else if lang != Language::Json && next_non_space(src, i) == Some('(') {
                Some(CodeKind::Function)
            } else if lang != Language::Python && word.chars().next().is_some_and(char::is_uppercase) {
                Some(CodeKind::Type)
            } else {
                None
            };
            if let Some(kind) = kind { push(start, i, kind); }
            continue;
        }

        if matches!(ch, '{' | '}' | '[' | ']' | '(' | ')' | '.' | ',' | ':' | ';' | '=' | '+' | '-' | '*' | '/' | '!' | '<' | '>' | '&' | '|' | '?') {
            push(i, i + ch_len, CodeKind::Punctuation);
        }
        i += ch_len;
    }
    runs
}

/// The body of a quoted line: `>` followed by a space, or alone on its line.
fn quoted(line: &str) -> Option<&str> {
    if line == ">" {
        Some("")
    } else {
        line.strip_prefix("> ")
    }
}

/// What one line of prose is.
enum Line<'a> {
    Text(&'a str),
    Quote(&'a str),
    Heading(u8, &'a str),
    Subtext(&'a str),
    Item(ListItem),
}

/// The text after a marker and at least one space, unless blank.
fn after_marker<'a>(line: &'a str, marker: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(marker)?.strip_prefix(' ')?.trim();
    (!rest.is_empty()).then_some(rest)
}

fn list_item(line: &str) -> Option<ListItem> {
    let body = line.trim_start_matches(' ');
    let depth = ((line.len() - body.len()) / 2).min(10);
    let digits = body.bytes().take_while(u8::is_ascii_digit).count();
    let (marker, rest) = if (1..=9).contains(&digits) {
        let rest = after_marker(&body[digits..], ".")?;
        (body[..=digits].to_owned(), rest)
    } else {
        let rest = after_marker(body, "-").or_else(|| after_marker(body, "*"))?;
        ("•".to_owned(), rest)
    };
    let text = rest.to_owned();
    Some(ListItem { depth, marker, text })
}

fn classify(line: &str) -> Line<'_> {
    if let Some(body) = quoted(line) {
        return Line::Quote(body);
    }
    if let Some(rest) = after_marker(line, "-#") {
        return Line::Subtext(rest);
    }
    for (n, marker) in [(1, "#"), (2, "##"), (3, "###")] {
        if let Some(rest) = after_marker(line, marker) {
            return Line::Heading(n, rest);
        }
    }
    match list_item(line) {
        Some(item) => Line::Item(item),
        None => Line::Text(line),
    }
}

/// Splits prose into blocks, grouping adjacent lines of text, quotes and list items.
/// `line_start` is false when the prose continues the line of a closing code fence, so its first
/// line is text.
fn push_prose(out: &mut Vec<Block>, src: &str, line_start: bool) {
    if src.is_empty() {
        return;
    }
    // Only blocks made here grow: prose after a fence never joins what's before it.
    let first = out.len();
    let join = |text: &mut String, line: &str| {
        text.push('\n');
        text.push_str(line);
    };
    for (n, line) in src.split('\n').enumerate() {
        let kind = if n > 0 || line_start { classify(line) } else { Line::Text(line) };
        let last = out[first..].last_mut();
        match (kind, last) {
            (Line::Text(line), Some(Block::Text(text))) => join(text, line),
            (Line::Quote(line), Some(Block::Quote(text))) => join(text, line),
            (Line::Item(item), Some(Block::List(items))) => items.push(item),
            // An indented line continues the item above it.
            (Line::Text(line), Some(Block::List(items)))
                if line.starts_with("  ") && !line.trim().is_empty() =>
            {
                if let Some(item) = items.last_mut() {
                    join(&mut item.text, line.trim());
                }
            }
            (Line::Text(line), _) => out.push(Block::Text(line.to_owned())),
            (Line::Quote(line), _) => out.push(Block::Quote(line.to_owned())),
            (Line::Heading(level, line), _) => out.push(Block::Heading(level, line.to_owned())),
            (Line::Subtext(line), _) => out.push(Block::Subtext(line.to_owned())),
            (Line::Item(item), _) => out.push(Block::List(vec![item])),
        }
    }
}

/// Where a line starting with `>>> ` begins outside code fences.
fn long_quote(src: &str) -> Option<usize> {
    if !src.contains(">>> ") {
        return None;
    }
    let (mut at, mut fenced) = (0, false);
    for line in src.split_inclusive('\n') {
        if !fenced && line.starts_with(">>> ") {
            return Some(at);
        }
        // An unclosed fence is text, so it hides nothing.
        fenced ^= line.matches("```").count() % 2 == 1 && (fenced || src[at..].matches("```").count() > 1);
        at += line.len();
    }
    None
}

/// Splits out fenced code blocks (an unclosed fence stays text) and blockquotes.
pub fn blocks(src: &str) -> Vec<Block> {
    if let Some(at) = long_quote(src) {
        let before = src[..at].trim_end_matches('\n');
        let mut out = if before.is_empty() { Vec::new() } else { blocks(before) };
        out.push(Block::Quote(src[at + 4..].trim_end_matches('\n').to_owned()));
        return out;
    }
    let mut out = Vec::new();
    let mut rest = src;
    let mut from = 0;
    while let Some(found) = rest[from..].find("```") {
        let open = from + found;
        let line_start = rest.len() == src.len() || rest.starts_with('\n');
        // A fence on a quoted line stays in the quote, where the inline parser styles it as code.
        let line = rest[..open].rfind('\n').map_or(0, |n| n + 1);
        if (line > 0 || line_start) && rest[line..].split('\n').next().and_then(quoted).is_some() {
            from = open + 3;
            continue;
        }
        let after = &rest[open + 3..];
        let Some(end) = after.find("```") else { break };
        let mut inner = &after[..end];
        let mut lang = None;
        if let Some((first, body)) = inner.split_once('\n')
            && !first.is_empty()
            && first
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '#' | '_'))
        {
            lang = Some(first.to_owned());
            inner = body;
        }
        push_prose(&mut out, rest[..open].trim_matches('\n'), line_start);
        out.push(Block::Code {
            lang,
            body: inner.trim_matches('\n').to_owned(),
        });
        rest = &after[end + 3..];
        from = 0;
    }
    let tail = rest.trim_matches('\n');
    push_prose(
        &mut out,
        tail,
        rest.len() == src.len() || rest.starts_with('\n'),
    );
    if out.is_empty() {
        out.push(Block::Text(String::new()));
    }
    out
}

/// Calls `f` with every piece of prose that [`parse`] styles, quotes included.
pub fn each_text(src: &str, f: &mut impl FnMut(&str)) {
    for block in blocks(src) {
        match block {
            Block::Text(t) | Block::Heading(_, t) | Block::Subtext(t) => f(&t),
            Block::List(items) => items.iter().for_each(|i| f(&i.text)),
            Block::Quote(q) => {
                // `>>> ` can hold another quote, but never one that starts the same way.
                each_text(&q, f)
            }
            Block::Code { .. } => {}
        }
    }
}

pub fn parse(src: &str, resolve: Resolve) -> (String, Vec<Run>) {
    let mut out = String::new();
    let mut runs = Vec::new();
    go(src, Flags::default(), resolve, &mut out, &mut runs);
    (out, runs)
}

fn emit(text: &str, flags: Flags, out: &mut String, runs: &mut Vec<Run>, emoji: Option<Emoji>) {
    if text.is_empty() {
        return;
    }
    let start = out.len();
    out.push_str(text);
    if flags.any() || emoji.is_some() {
        match runs.last_mut() {
            Some(l) if emoji.is_none() && l.emoji.is_none() && !flags.mention && l.end == start && l.flags == flags && l.href.is_none() => l.end = out.len(),
            _ => runs.push(Run { start, end: out.len(), flags, href: None, emoji }),
        }
    }
}

/// Byte offset of the first \`delim\` in \`s\` that closes a non-empty span.
fn close(s: &str, delim: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = s[from..].find(delim) {
        let at = from + i;
        if at > 0 {
            // For single-char delimiters, skip doubled ones (they belong to bold/underline).
            let single = delim.len() == 1;
            let doubled = single && (s[at + 1..].starts_with(delim) || s[..at].ends_with(delim));
            if !doubled {
                // In a run like `***`, the closer is the last two characters.
                let mut at = at;
                let c = &delim[..1];
                while delim.len() == 2 && s[at + 2..].starts_with(c) {
                    at += 1;
                }
                return Some(at);
            }
        }
        from = at + delim.len();
    }
    None
}

fn go(src: &str, flags: Flags, resolve: Resolve, out: &mut String, runs: &mut Vec<Run>) {
    let mut i = 0;
    let mut plain = String::new();
    macro_rules! flush {
        () => {
            if !plain.is_empty() {
                emit(&std::mem::take(&mut plain), flags, out, runs, None);
            }
        };
    }
    while i < src.len() {
        let rest = &src[i..];
        let prev = src[..i].chars().next_back();
        let ch = rest.chars().next().unwrap();
        if rest.starts_with(SHRUG) {
            plain.push_str(SHRUG);
            i += SHRUG.len();
            continue;
        }
        // Backslash escapes.
        if ch == '\\'
            && let Some(n) = rest[1..].chars().next().filter(char::is_ascii_punctuation)
        {
            plain.push(n);
            i += 1 + n.len_utf8();
            continue;
        }
        if rest.starts_with("```")
            && let Some(end) = rest[3..].find("```")
        {
            let mut inner = &rest[3..3 + end];
            // A language tag on the first line is not shown.
            if let Some((first, body)) = inner.split_once('\n')
                && !first.is_empty()
                && first.chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-')
            {
                inner = body;
            }
            flush!();
            emit(inner.trim_matches('\n'), Flags { code: true, ..flags }, out, runs, None);
            i += 6 + end;
            continue;
        }
        if ch == '`'
            && let Some(end) = close(&rest[1..], "`")
        {
            flush!();
            emit(&rest[1..1 + end], Flags { code: true, ..flags }, out, runs, None);
            i += 2 + end;
            continue;
        }
        if flags.code {
            plain.push(ch);
            i += ch.len_utf8();
            continue;
        }
        let pairs: [(&str, Setter); 3] = [
            ("**", |f| f.bold = true),
            ("__", |f| f.underline = true),
            ("~~", |f| f.strike = true),
        ];
        if rest.starts_with("||||") {
            plain.push_str("||||");
            i += 4;
            continue;
        }
        if flags.spoiler == 0
            && rest.starts_with("||")
            && let Some(end) = rest[2..].find("||").filter(|&e| e > 0)
        {
            flush!();
            let spoiler = runs.iter().map(|r| r.flags.spoiler).max().unwrap_or(0).saturating_add(1);
            go(&rest[2..2 + end], Flags { spoiler, ..flags }, resolve, out, runs);
            i += 4 + end;
            continue;
        }
        let mut hit = false;
        for (delim, set) in pairs {
            if rest.starts_with(delim)
                && let Some(end) = close(&rest[2..], delim).filter(|&e| e > 0)
            {
                flush!();
                let mut f = flags;
                set(&mut f);
                go(&rest[2..2 + end], f, resolve, out, runs);
                i += 4 + end;
                hit = true;
                break;
            }
        }
        if hit {
            continue;
        }
        let word_edge = prev.is_none_or(|c| !c.is_alphanumeric());
        if (ch == '*' || (ch == '_' && word_edge))
            && !rest[1..].starts_with(ch)
            && let Some(end) = close(&rest[1..], &ch.to_string()).filter(|&e| e > 0)
            && !rest[1..1 + end].starts_with(char::is_whitespace)
        {
            flush!();
            go(&rest[1..1 + end], Flags { italic: true, ..flags }, resolve, out, runs);
            i += 2 + end;
            continue;
        }
        if ch == '['
            && !flags.link
            && let Some(mid) = rest.find("](").filter(|&e| e > 1 && !rest[1..e].contains('['))
            && let Some(end) = rest[mid + 2..].find(')')
        {
            let url = rest[mid + 2..mid + 2 + end].trim();
            if url.starts_with("https://") || url.starts_with("http://") {
                flush!();
                let start = out.len();
                go(&rest[1..mid], Flags { link: true, ..flags }, resolve, out, runs);
                for r in runs.iter_mut().filter(|r| r.start >= start && r.flags.link) {
                    r.href = Some(url.to_owned());
                }
                i += mid + 3 + end;
                continue;
            }
        }
        if (rest.starts_with("https://") || rest.starts_with("http://")) && word_edge {
            let end = rest.find(|c: char| c.is_whitespace() || c == '<' || c == '>').unwrap_or(rest.len());
            let url = rest[..end].trim_end_matches(['.', ',', ')', '!', '?', ';', ':']);
            flush!();
            match resolve('L', url) {
                Some(name) => {
                    emit(&name, Flags { mention: true, ..flags }, out, runs, None);
                    if let Some(run) = runs.last_mut() {
                        run.href = Some(url.to_owned());
                    }
                }
                None => emit(url, Flags { link: true, ..flags }, out, runs, None),
            }
            i += url.len();
            continue;
        }
        if ch == '<'
            && let Some(end) = rest.find('>').filter(|&e| e < 64)
        {
            let tok = &rest[1..end];
            if let Some(emoji) = custom_emoji(tok) {
                flush!();
                let shown = emoji.label();
                emit(&shown, flags, out, runs, Some(emoji));
                i += end + 1;
                continue;
            }
            if let Some(shown) = timestamp(tok) {
                flush!();
                emit(&shown, Flags { time: true, ..flags }, out, runs, None);
                i += end + 1;
                continue;
            }
            let digits = |id: &&str| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
            let mention = if let Some(id) = tok.strip_prefix("@&").filter(digits) {
                Some(('&', id, "unknown-role"))
            } else if let Some(id) = tok.strip_prefix("@!").or_else(|| tok.strip_prefix('@')).filter(digits) {
                Some(('@', id, "unknown-user"))
            } else {
                tok.strip_prefix('#').filter(digits).map(|id| ('#', id, "unknown"))
            };
            if let Some((kind, id, unknown)) = mention {
                flush!();
                let name = resolve(kind, id).unwrap_or_else(|| unknown.to_owned());
                let sign = if kind == '#' { '#' } else { '@' };
                emit(&format!("{sign}{name}"), Flags { mention: true, ..flags }, out, runs, None);
                if let Some(run) = runs.last_mut() {
                    run.href = Some(format!("mention:{kind}{id}"));
                }
                i += end + 1;
                continue;
            }
        }
        plain.push(ch);
        i += ch.len_utf8();
    }
    flush!();
}

/// The text of a `t:unix[:style]` token in local time.
fn timestamp(tok: &str) -> Option<String> {
    let mut parts = tok.strip_prefix("t:")?.split(':');
    let at: i64 = parts.next()?.parse().ok()?;
    let style = match parts.next() {
        None => "f",
        Some(s) => s,
    };
    if parts.next().is_some() {
        return None;
    }
    let time = chrono::DateTime::from_timestamp(at, 0)?.with_timezone(&chrono::Local);
    let format = match style {
        "t" => "%H:%M",
        "T" => "%H:%M:%S",
        "d" => "%d/%m/%Y",
        "D" => "%-d %B %Y",
        "f" => "%-d %B %Y %H:%M",
        "F" => "%A, %-d %B %Y %H:%M",
        "R" => {
            let now = chrono::Utc::now().timestamp();
            return Some(relative(at - now));
        }
        _ => return None,
    };
    Some(crate::i18n::date(&time, format))
}

/// "in 3 hours", "2 days ago".
pub fn relative(seconds: i64) -> String {
    // One and many, ago and ahead.
    const SECONDS: [&str; 4] = ["{n} second ago", "{n} seconds ago", "in {n} second", "in {n} seconds"];
    const MINUTES: [&str; 4] = ["{n} minute ago", "{n} minutes ago", "in {n} minute", "in {n} minutes"];
    const HOURS: [&str; 4] = ["{n} hour ago", "{n} hours ago", "in {n} hour", "in {n} hours"];
    const DAYS: [&str; 4] = ["{n} day ago", "{n} days ago", "in {n} day", "in {n} days"];
    const MONTHS: [&str; 4] = ["{n} month ago", "{n} months ago", "in {n} month", "in {n} months"];
    const YEARS: [&str; 4] = ["{n} year ago", "{n} years ago", "in {n} year", "in {n} years"];
    let n = seconds.unsigned_abs();
    let (count, unit) = match n {
        0 => return crate::i18n::tr("now").into(),
        1..45 => (n, SECONDS),
        45..2_700 => (n.div_ceil(60).max(1), MINUTES),
        2_700..79_200 => ((n + 1_800) / 3_600, HOURS),
        79_200..2_246_400 => ((n + 43_200) / 86_400, DAYS),
        2_246_400..27_648_000 => ((n + 1_296_000) / 2_592_000, MONTHS),
        _ => ((n + 15_768_000) / 31_536_000, YEARS),
    };
    let form = unit[usize::from(count != 1) + if seconds > 0 { 2 } else { 0 }];
    crate::i18n::fill(form, &[("n", &count)])
}

fn custom_emoji(tok: &str) -> Option<Emoji> {
    let (animated, rest) = if let Some(rest) = tok.strip_prefix("a:") {
        (true, rest)
    } else {
        (false, tok.strip_prefix(':')?)
    };
    let (name, id) = rest.split_once(':')?;
    if name.is_empty()
        || name.len() > 32
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || id.is_empty()
        || !id.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some(Emoji { id: Some(id.to_owned()), name: Some(name.to_owned()), animated })
}

/// Custom emoji tokens in prose, excluding tokens inside markdown code spans.
pub fn inline_emojis(src: &str) -> Vec<Emoji> {
    let (_, runs) = parse(src, &|_, _| None);
    runs.into_iter().filter_map(|r| r.emoji).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: char, _: &str) -> Option<String> {
        None
    }

    fn p(s: &str) -> (String, Vec<(String, Flags)>) {
        let (t, runs) = parse(s, &none);
        let runs = runs.into_iter().filter(|r| r.emoji.is_none()).map(|r| (t[r.start..r.end].to_owned(), r.flags)).collect();
        (t, runs)
    }

    #[test]
    fn headings_subtext_and_lists_need_a_space_and_text() {
        let item = |depth, marker: &str, text: &str| ListItem { depth, marker: marker.into(), text: text.into() };
        assert_eq!(
            blocks("# Big\n### Small\n-# note\n- one\n  more\n  - two\n3. three\nend"),
            vec![
                Block::Heading(1, "Big".into()),
                Block::Heading(3, "Small".into()),
                Block::Subtext("note".into()),
                Block::List(vec![item(0, "•", "one\nmore"), item(1, "•", "two"), item(0, "3.", "three")]),
                Block::Text("end".into()),
            ]
        );
        for src in ["#nospace", "#### four", "# ", "-dash", "-5 degrees", "1.5 litres", "*bold*", "a - b"] {
            assert_eq!(blocks(src), vec![Block::Text(src.into())], "{src}");
        }
    }

    #[test]
    fn long_quotes_take_the_rest_but_not_from_inside_code() {
        assert_eq!(
            blocks("hi\n>>> a\nb\n```\nc\n```"),
            vec![Block::Text("hi".into()), Block::Quote("a\nb\n```\nc\n```".into())]
        );
        assert!(matches!(blocks("```\n>>> x\n```")[..], [Block::Code { .. }]));
        assert!(matches!(blocks("``` open\n>>> x")[..], [Block::Text(_), Block::Quote(_)]));
    }

    #[test]
    fn spoilers_are_numbered_and_keep_inner_styles() {
        let (t, r) = p("a ||b **c**|| ||https://x.io|| |||| `||no||`");
        assert_eq!(t, "a b c https://x.io |||| ||no||");
        let spoilers: Vec<(&str, u16)> = r.iter().map(|r| (r.0.as_str(), r.1.spoiler)).collect();
        assert_eq!(spoilers, [("b ", 1), ("c", 1), ("https://x.io", 2), ("||no||", 0)]);
        assert!(r[1].1.bold && r[2].1.link);
    }

    #[test]
    fn mentions_carry_their_target_and_stay_separate() {
        let named = |kind: char, id: &str| (kind == 'L' && id.ends_with("/1/2")).then(|| "#general".to_owned());
        let (t, runs) = parse("<@1><@!2> <#3> <@&4> https://discord.com/channels/1/2 <@x>", &named);
        assert_eq!(t, "@unknown-user@unknown-user #unknown @unknown-role #general <@x>");
        let targets: Vec<_> = runs.iter().filter_map(|r| r.href.as_deref()).collect();
        assert_eq!(targets, ["mention:@1", "mention:@2", "mention:#3", "mention:&4", "https://discord.com/channels/1/2"]);
    }

    #[test]
    fn times_take_every_style() {
        let at = chrono::Local::now().timestamp();
        for style in ["t", "T", "d", "D", "f", "F"] {
            let (t, r) = p(&format!("<t:0:{style}>"));
            assert!(r[0].1.time && t.contains(|c: char| c.is_ascii_digit()), "{style}: {t}");
        }
        assert_eq!(p("<t:0>").0, p("<t:0:f>").0);
        assert_eq!(p(&format!("<t:{}:R>", at + 7_300)).0, "in 2 hours");
        assert_eq!(p("<t:abc:R> <t:1:X>").0, "<t:abc:R> <t:1:X>");
        let said: Vec<String> = [0, 30, 60, -60, -3_600, 86_400, -40 * 86_400, 800 * 86_400].map(relative).into();
        assert_eq!(
            said,
            ["now", "in 30 seconds", "in 1 minute", "1 minute ago", "1 hour ago", "in 1 day", "1 month ago", "in 2 years"]
        );
    }

    #[test]
    fn plain_text_is_untouched() {
        assert_eq!(p("hello, world"), ("hello, world".into(), vec![]));
        assert_eq!(p("snake_case_name 2*3").0, "snake_case_name 2*3");
    }

    #[test]
    fn inline_styles_and_nesting() {
        let (t, r) = p("a **b *c*** d ~~e~~ __f__");
        assert_eq!(t, "a b c d e f");
        assert_eq!(r[0], ("b ".into(), Flags { bold: true, ..Default::default() }));
        assert_eq!(r[1], ("c".into(), Flags { bold: true, italic: true, ..Default::default() }));
        assert!(r[2].1.strike && r[2].0 == "e");
        assert!(r[3].1.underline && r[3].0 == "f");
    }

    #[test]
    fn code_is_literal() {
        let (t, r) = p("run `**x**` now");
        assert_eq!(t, "run **x** now");
        assert!(r[0].1.code && !r[0].1.bold);
        let (t, r) = p("```rust\nlet a = *b*;\n```");
        assert_eq!(t, "let a = *b*;");
        assert!(r[0].1.code);
    }

    #[test]
    fn splits_fenced_blocks() {
        let b = blocks("before\n```rust\nfn a() {}\n```\nafter ```x");
        assert_eq!(b, vec![
            Block::Text("before".into()),
            Block::Code { lang: Some("rust".into()), body: "fn a() {}".into() },
            Block::Text("after ```x".into()),
        ]);
        assert_eq!(blocks("```\nplain code\n```"), vec![Block::Code { lang: None, body: "plain code".into() }]);
        assert_eq!(blocks("just text"), vec![Block::Text("just text".into())]);
        assert_eq!(blocks(""), vec![Block::Text(String::new())]);
    }

    #[test]
    fn groups_adjacent_quote_lines_between_prose() {
        assert_eq!(
            blocks("before\n> one **bold**\n> two\n>\n> four\nafter"),
            vec![
                Block::Text("before".into()),
                Block::Quote("one **bold**\ntwo\n\nfour".into()),
                Block::Text("after".into()),
            ]
        );
        assert_eq!(
            blocks("> a\n\n> b"),
            vec![
                Block::Quote("a".into()),
                Block::Text(String::new()),
                Block::Quote("b".into()),
            ]
        );
    }

    #[test]
    fn ordinary_greater_than_is_not_a_quote() {
        for src in [
            "1 > 0",
            "a -> b",
            ">=1",
            ">_<",
            ">no space",
            " > indented",
            "\\> escaped",
        ] {
            assert_eq!(blocks(src), vec![Block::Text(src.into())], "{src}");
        }
    }

    #[test]
    fn quotes_and_code_fences_stay_separate() {
        let code = |body: &str| Block::Code {
            lang: None,
            body: body.into(),
        };
        assert_eq!(
            blocks("> q\n```\n> literal\n```\n> r"),
            vec![
                Block::Quote("q".into()),
                code("> literal"),
                Block::Quote("r".into()),
            ]
        );
        // Text on the closing fence's line does not start a line.
        assert_eq!(
            blocks("```x``` > 0"),
            vec![code("x"), Block::Text(" > 0".into())]
        );
    }

    #[test]
    fn fences_on_quoted_lines_stay_inside_the_quote() {
        let src = "> ```\n> a > 0\n> ```\nafter";
        let quote = "```\na > 0\n```";
        assert_eq!(
            blocks(src),
            vec![Block::Quote(quote.into()), Block::Text("after".into())]
        );
        assert_eq!(
            p(quote),
            (
                "a > 0".into(),
                vec![(
                    "a > 0".into(),
                    Flags {
                        code: true,
                        ..Default::default()
                    }
                )]
            )
        );
        assert_eq!(
            blocks("> see ```x``` here"),
            vec![Block::Quote("see ```x``` here".into())]
        );
        // A later unquoted fence still splits out.
        assert_eq!(
            blocks("> stray ```\n```\ny\n```"),
            vec![
                Block::Quote("stray ```".into()),
                Block::Code {
                    lang: None,
                    body: "y".into()
                },
            ]
        );
    }

    #[test]
    fn highlights_common_languages_and_aliases() {
        let source = "fn main() { let count = 42; }";
        let rust = highlight_code(Some("RS"), source);
        assert!(rust.iter().any(|r| r.kind == CodeKind::Keyword && &source[r.start..r.end] == "fn"));
        assert!(rust.iter().any(|r| r.kind == CodeKind::Function && &source[r.start..r.end] == "main"));
        assert!(rust.iter().any(|r| r.kind == CodeKind::Number));

        let python = highlight_code(Some("python"), "# note\ndef greet(name): return 'hi'");
        assert!(python.iter().any(|r| r.kind == CodeKind::Comment));
        assert!(python.iter().any(|r| r.kind == CodeKind::Keyword));
        assert!(python.iter().any(|r| r.kind == CodeKind::String));

        let js = highlight_code(Some("ts"), "const answer: Number = 7;");
        assert!(js.iter().any(|r| r.kind == CodeKind::Keyword));
        assert!(js.iter().any(|r| r.kind == CodeKind::Type));
        assert!(js.iter().any(|r| r.kind == CodeKind::Punctuation));

        let json = highlight_code(Some("json"), "{\"ok\": true, \"n\": 3}");
        assert!(json.iter().any(|r| r.kind == CodeKind::String));
        assert!(json.iter().any(|r| r.kind == CodeKind::Keyword));
    }

    #[test]
    fn unknown_or_oversized_code_uses_plain_fallback() {
        assert!(highlight_code(Some("brainfuck"), "+[--]").is_empty());
        assert!(highlight_code(None, "fn main() {}").is_empty());
        assert!(highlight_code(Some("rust"), &"x".repeat(MAX_HIGHLIGHT_BYTES + 1)).is_empty());
    }

    #[test]
    fn code_runs_are_valid_utf8_byte_ranges() {
        let source = "// 🦀 note\nfn café() { let n = 1.5; }";
        let runs = highlight_code(Some("rust"), source);
        assert!(!runs.is_empty());
        assert!(runs.iter().all(|r| r.start < r.end && r.end <= source.len()
            && source.is_char_boundary(r.start) && source.is_char_boundary(r.end)));
        assert!(runs.windows(2).all(|pair| pair[0].end <= pair[1].start));
    }

    #[test]
    fn labelled_links_keep_their_target() {
        let (t, r) = parse("see [the docs](https://example.com/d) now [x](javascript:alert(1))", &none);
        assert_eq!(t, "see the docs now [x](javascript:alert(1))");
        assert_eq!(r.len(), 1);
        assert_eq!(&t[r[0].start..r[0].end], "the docs");
        assert_eq!(r[0].href.as_deref(), Some("https://example.com/d"));
    }

    #[test]
    fn links_escapes_and_unclosed_markers() {
        let (t, r) = p("see https://example.com/a_b, ok \\*no\\* **open");
        assert_eq!(t, "see https://example.com/a_b, ok *no* **open");
        assert!(r[0].1.link && r[0].0 == "https://example.com/a_b");
    }

    #[test]
    fn mentions_and_emoji() {
        let named = |k: char, id: &str| (k == '@' && id == "9").then(|| "Bob".to_owned());
        let (t, r) = parse("hi <@9> <@!8> <#5> <:wave:123> <a:party:1>", &named);
        assert_eq!(t, "hi @Bob @unknown-user #unknown :wave: :party:");
        assert_eq!(r.iter().filter(|r| r.flags.mention).count(), 3);
        assert_eq!(r.iter().filter(|r| r.emoji.is_some()).count(), 2);
    }

    #[test]
    fn custom_emoji_tokens_preserve_metadata_and_markdown_ranges() {
        let (shown, runs) = parse("**<:wave:123>** and <a:party:456>", &none);
        assert_eq!(shown, ":wave: and :party:");
        let emojis: Vec<_> = runs.iter().filter_map(|r| r.emoji.as_ref()).collect();
        assert_eq!(emojis.len(), 2);
        assert_eq!(emojis[0], &Emoji { id: Some("123".into()), name: Some("wave".into()), animated: false });
        assert!(runs[0].flags.bold);
        assert_eq!(emojis[1], &Emoji { id: Some("456".into()), name: Some("party".into()), animated: true });
        assert_eq!(inline_emojis("`<:code:1>` <:ok:2>"), vec![Emoji { id: Some("2".into()), name: Some("ok".into()), animated: false }]);
    }

    #[test]
    fn malformed_custom_emoji_and_ordinary_colons_stay_plain() {
        let src = ":wave: <:bad:name:1> <:bad-name:2> <a:party:> <::3>";
        let (shown, runs) = parse(src, &none);
        assert_eq!(shown, src);
        assert!(runs.iter().all(|r| r.emoji.is_none()));
        assert!(inline_emojis(src).is_empty());
    }
}
