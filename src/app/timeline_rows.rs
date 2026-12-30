//! Logical rows of the open timeline, rebuilt only when something they derive from changes.
//!
//! Rows depend on the channel's messages (by history revision), the unread divider, whether
//! the view is around an older message, who is hidden, and which hidden runs were revealed.
//! Hidden status is checked against the authors the rows saw, so relation changes elsewhere
//! don't rebuild and changes here always do.

use crate::model::Message;
use std::{cell::RefCell, collections::HashMap, rc::Rc};

/// One row of the message list.
pub(super) enum Line {
    Older,
    /// A run of `count` blocked people's messages, starting at message `at`.
    Hidden { at: usize, count: usize },
    /// The day message `at` starts; the label is formatted when shown.
    Date { at: usize },
    Divider,
    /// The space above message `at`, which starts a group.
    Gap { at: usize },
    Message { at: usize, first: bool },
    Newer,
}

struct Built {
    channel: String,
    revision: u64,
    divider: Option<String>,
    around: bool,
    /// Every author the rows saw, and whether they were hidden.
    authors: Vec<(String, bool)>,
    /// The first message of every hidden run, and whether it was shown.
    runs: Vec<(String, bool)>,
    lines: Rc<[Line]>,
}

#[derive(Default)]
pub(super) struct Rows {
    built: RefCell<Option<Built>>,
}

/// What the rows of one channel derive from.
pub(super) struct Inputs<'a, H, S> {
    pub channel: &'a str,
    pub revision: u64,
    pub messages: &'a [Message],
    pub divider: Option<&'a str>,
    pub around: bool,
    pub hidden: H,
    pub shown: S,
}

impl Rows {
    pub(super) fn get<H, S>(&self, i: Inputs<'_, H, S>) -> Rc<[Line]>
    where
        H: Fn(&str) -> bool,
        S: Fn(&str) -> bool,
    {
        let mut built = self.built.borrow_mut();
        if let Some(b) = built.as_ref().filter(|b| {
            b.revision == i.revision
                && b.around == i.around
                && b.channel == i.channel
                && b.divider.as_deref() == i.divider
                && b.authors.iter().all(|(a, h)| (i.hidden)(a) == *h)
                && b.runs.iter().all(|(f, s)| (i.shown)(f) == *s)
        }) {
            return b.lines.clone();
        }
        let b = build(i);
        let lines = b.lines.clone();
        *built = Some(b);
        lines
    }
}

fn build<H, S>(i: Inputs<'_, H, S>) -> Built
where
    H: Fn(&str) -> bool,
    S: Fn(&str) -> bool,
{
    let all = i.messages;
    let mut known: HashMap<&str, bool> = HashMap::new();
    let flags: Vec<bool> = all
        .iter()
        .map(|m| *known.entry(m.author.id.as_str()).or_insert_with(|| (i.hidden)(&m.author.id)))
        .collect();
    let mut runs = Vec::new();
    let mut lines = Vec::with_capacity(all.len() * 2 + 2);
    lines.push(Line::Older);
    let mut prev: Option<&Message> = None;
    // The first message of the run of hidden messages being passed over, and whether it's shown.
    let mut run: Option<bool> = None;
    for (at, m) in all.iter().enumerate() {
        if flags[at] {
            let shown = match run {
                Some(shown) => shown,
                None => {
                    let shown = (i.shown)(&m.id);
                    runs.push((m.id.clone(), shown));
                    if !shown {
                        let count = flags[at..].iter().take_while(|h| **h).count();
                        lines.push(Line::Hidden { at, count });
                    }
                    *run.insert(shown)
                }
            };
            if !shown {
                continue;
            }
        } else {
            run = None;
        }
        let unread = i.divider == Some(m.id.as_str());
        let new_day = prev.is_none_or(|pm| pm.local_day() != m.local_day());
        // Without a local day there is no label to show.
        if new_day && m.local_day().is_some() {
            lines.push(Line::Date { at });
        }
        if unread {
            lines.push(Line::Divider);
        }
        let first = new_day || unread || m.starts_group_after(prev, super::GROUP_MINUTES);
        prev = Some(m);
        if first {
            lines.push(Line::Gap { at });
        }
        lines.push(Line::Message { at, first });
    }
    if i.around {
        lines.push(Line::Newer);
    }
    Built {
        channel: i.channel.to_owned(),
        revision: i.revision,
        divider: i.divider.map(str::to_owned),
        around: i.around,
        authors: known.into_iter().map(|(a, h)| (a.to_owned(), h)).collect(),
        runs,
        lines: lines.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn m(id: &str, author: &str, minute: u32) -> Message {
        let mut m = Message { id: id.into(), timestamp: format!("2026-12-20T12:{minute:02}:00+00:00"), ..Default::default() };
        m.author.id = author.into();
        m
    }

    fn inputs<'a>(
        all: &'a [Message],
        revision: u64,
        hidden: &'a [&str],
        shown: &'a [&str],
        divider: Option<&'a str>,
    ) -> Inputs<'a, impl Fn(&str) -> bool + 'a, impl Fn(&str) -> bool + 'a> {
        Inputs {
            channel: "c",
            revision,
            messages: all,
            divider,
            around: false,
            hidden: move |a: &str| hidden.contains(&a),
            shown: move |f: &str| shown.contains(&f),
        }
    }

    fn shape(lines: &[Line]) -> String {
        lines
            .iter()
            .map(|l| match l {
                Line::Older => "O".into(),
                Line::Hidden { at, count } => format!("H{at}x{count}"),
                Line::Date { at } => format!("D{at}"),
                Line::Divider => "|".into(),
                Line::Gap { at } => format!("G{at}"),
                Line::Message { at, first } => format!("M{at}{}", if *first { "!" } else { "" }),
                Line::Newer => "N".into(),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn scrolling_reuses_rows_and_inputs_rebuild_them() {
        let all = [m("1", "a", 0), m("2", "a", 1), m("3", "b", 2)];
        let rows = Rows::default();
        let first = rows.get(inputs(&all, 1, &[], &[], None));
        assert_eq!(shape(&first), "O D0 G0 M0! M1 G2 M2!");
        assert!(Rc::ptr_eq(&first, &rows.get(inputs(&all, 1, &[], &[], None))));
        // A new revision, a divider, or another channel each rebuild.
        assert!(!Rc::ptr_eq(&first, &rows.get(inputs(&all, 2, &[], &[], None))));
        let divided = rows.get(inputs(&all, 2, &[], &[], Some("2")));
        assert_eq!(shape(&divided), "O D0 G0 M0! | G1 M1! G2 M2!");
        let mut other = inputs(&all, 2, &[], &[], Some("2"));
        other.channel = "d";
        assert!(!Rc::ptr_eq(&divided, &rows.get(other)));
    }

    #[test]
    fn hiding_and_revealing_a_run_rebuild_but_unrelated_people_do_not() {
        let all = [m("1", "a", 0), m("2", "x", 1), m("3", "x", 2), m("4", "a", 3)];
        let rows = Rows::default();
        let plain = rows.get(inputs(&all, 1, &[], &[], None));
        // Someone not in this channel being hidden reuses the rows.
        assert!(Rc::ptr_eq(&plain, &rows.get(inputs(&all, 1, &["z"], &[], None))));
        let hidden = rows.get(inputs(&all, 1, &["x"], &[], None));
        assert_eq!(shape(&hidden), "O D0 G0 M0! H1x2 M3");
        let shown = rows.get(inputs(&all, 1, &["x"], &["2"], None));
        assert_eq!(shape(&shown), "O D0 G0 M0! G1 M1! M2 G3 M3!");
        // Revealing a run elsewhere doesn't matter.
        assert!(Rc::ptr_eq(&shown, &rows.get(inputs(&all, 1, &["x"], &["2", "9"], None))));
    }

    #[test]
    fn around_adds_newer_and_counts_from_cache_are_queried_once_per_author() {
        let all = [m("1", "a", 0), m("2", "a", 1), m("3", "a", 2)];
        let calls = Cell::new(0);
        let rows = Rows::default();
        let lines = rows.get(Inputs {
            channel: "c",
            revision: 1,
            messages: &all,
            divider: None,
            around: true,
            hidden: |_: &str| {
                calls.set(calls.get() + 1);
                false
            },
            shown: |_: &str| false,
        });
        assert_eq!(shape(&lines), "O D0 G0 M0! M1 M2 N");
        assert_eq!(calls.get(), 1);
    }
}
