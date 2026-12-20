//! A small Discord-flavoured markdown parser: bold, italic, underline, strikethrough, inline code,
//! code blocks, bare links and mention/emoji tokens. Output is plain text plus styled byte ranges.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Flags {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub code: bool,
    pub link: bool,
    pub mention: bool,
}

impl Flags {
    fn any(self) -> bool {
        self.bold || self.italic || self.underline || self.strike || self.code || self.link || self.mention
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub start: usize,
    pub end: usize,
    pub flags: Flags,
    /// Target of a `[label](url)` link; bare URLs use their own text.
    pub href: Option<String>,
}

type Setter = fn(&mut Flags);

/// Resolves \`<@id>\`-style tokens. \`kind\` is '@' (user), '&' (role) or '#' (channel).
pub type Resolve<'a> = &'a dyn Fn(char, &str) -> Option<String>;

/// A message is prose interleaved with fenced code blocks.
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Text(String),
    Code { lang: Option<String>, body: String },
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

/// Splits out fenced code blocks (an unclosed fence stays text).
pub fn blocks(src: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(open) = rest.find("```") {
        let after = &rest[open + 3..];
        let Some(end) = after.find("```") else { break };
        let mut inner = &after[..end];
        let mut lang = None;
        if let Some((first, body)) = inner.split_once('\n')
            && !first.is_empty()
            && first.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '#' | '_'))
        {
            lang = Some(first.to_owned());
            inner = body;
        }
        let before = rest[..open].trim_matches('\n');
        if !before.is_empty() {
            out.push(Block::Text(before.to_owned()));
        }
        out.push(Block::Code { lang, body: inner.trim_matches('\n').to_owned() });
        rest = &after[end + 3..];
    }
    let tail = rest.trim_matches('\n');
    if !tail.is_empty() || out.is_empty() {
        out.push(Block::Text(tail.to_owned()));
    }
    out
}

pub fn parse(src: &str, resolve: Resolve) -> (String, Vec<Run>) {
    let mut out = String::new();
    let mut runs = Vec::new();
    go(src, Flags::default(), resolve, &mut out, &mut runs);
    (out, runs)
}

fn emit(text: &str, flags: Flags, out: &mut String, runs: &mut Vec<Run>) {
    if text.is_empty() {
        return;
    }
    let start = out.len();
    out.push_str(text);
    if flags.any() {
        match runs.last_mut() {
            Some(l) if l.end == start && l.flags == flags => l.end = out.len(),
            _ => runs.push(Run { start, end: out.len(), flags, href: None }),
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
                emit(&std::mem::take(&mut plain), flags, out, runs);
            }
        };
    }
    while i < src.len() {
        let rest = &src[i..];
        let prev = src[..i].chars().next_back();
        let ch = rest.chars().next().unwrap();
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
            emit(inner.trim_matches('\n'), Flags { code: true, ..flags }, out, runs);
            i += 6 + end;
            continue;
        }
        if ch == '`'
            && let Some(end) = close(&rest[1..], "`")
        {
            flush!();
            emit(&rest[1..1 + end], Flags { code: true, ..flags }, out, runs);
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
            emit(url, Flags { link: true, ..flags }, out, runs);
            i += url.len();
            continue;
        }
        if ch == '<'
            && let Some(end) = rest.find('>').filter(|&e| e < 64)
        {
            let tok = &rest[1..end];
            let shown = if let Some(id) = tok.strip_prefix("@&") {
                Some(resolve('&', id).unwrap_or_else(|| "@role".into())).map(|n| format!("@{n}"))
            } else if let Some(id) = tok.strip_prefix("@!").or_else(|| tok.strip_prefix('@')).filter(|x| x.bytes().all(|b| b.is_ascii_digit())) {
                Some(format!("@{}", resolve('@', id).unwrap_or_else(|| "user".into())))
            } else if let Some(id) = tok.strip_prefix('#').filter(|x| x.bytes().all(|b| b.is_ascii_digit())) {
                Some(format!("#{}", resolve('#', id).unwrap_or_else(|| "channel".into())))
            } else {
                // <:name:id> and <a:name:id> custom emoji.
                let t = tok.strip_prefix("a:").or_else(|| tok.strip_prefix(':'));
                t.and_then(|t| t.split_once(':')).filter(|(n, id)| !n.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).map(|(n, _)| format!(":{n}:"))
            };
            if let Some(shown) = shown {
                flush!();
                let is_emoji = shown.starts_with(':');
                emit(&shown, Flags { mention: !is_emoji, ..flags }, out, runs);
                i += end + 1;
                continue;
            }
        }
        plain.push(ch);
        i += ch.len_utf8();
    }
    flush!();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: char, _: &str) -> Option<String> {
        None
    }

    fn p(s: &str) -> (String, Vec<(String, Flags)>) {
        let (t, runs) = parse(s, &none);
        let runs = runs.into_iter().map(|r| (t[r.start..r.end].to_owned(), r.flags)).collect();
        (t, runs)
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
        assert_eq!(t, "hi @Bob @user #channel :wave: :party:");
        assert!(r.iter().all(|r| r.flags.mention));
        assert_eq!(r.len(), 3);
    }
}
