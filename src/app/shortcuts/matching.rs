/// Case-insensitive prefix test without allocating; `needle` must already be lowercase.
pub(in crate::app) fn starts_with_lower(text: &str, needle: &str) -> bool {
    let mut chars = text.chars().flat_map(char::to_lowercase);
    needle.chars().all(|n| chars.next() == Some(n))
}

pub(in crate::app) fn contains_lower(text: &str, needle: &str) -> bool {
    needle.is_empty() || text.char_indices().any(|(i, _)| starts_with_lower(&text[i..], needle))
}

/// Switcher rank, lowest first: 0 the label starts with `query`, 1 it contains it, 2 every word
/// appears with at least one in the label, 3 every word is in the hint (such as the server name).
pub(in crate::app) fn match_rank(query: &str, label: &str, hint: &str) -> Option<u8> {
    if starts_with_lower(label, query) {
        return Some(0);
    }
    if contains_lower(label, query) {
        return Some(1);
    }
    let mut in_label = false;
    for word in query.split_whitespace() {
        if contains_lower(label, word) {
            in_label = true;
        } else if !contains_lower(hint, word) {
            return None;
        }
    }
    Some(if in_label { 2 } else { 3 })
}
