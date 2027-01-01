//! Archived threads: public ones, and the private ones we may see.

use super::*;
use crate::guild::perm;

const PAGE: usize = 50;

/// One of Discord's lists of archived threads, read page by page.
#[derive(Clone, Debug, PartialEq)]
struct Source {
    /// After `/channels/{id}/`.
    path: &'static str,
    /// Pages end at a thread id rather than at a time.
    by_id: bool,
    before: Option<String>,
    done: bool,
}

#[derive(Default)]
pub struct Archive {
    sources: Vec<Source>,
    /// Pages on their way.
    pub(in crate::app) waiting: usize,
    pub(in crate::app) error: Option<String>,
}

impl Archive {
    pub(in crate::app) fn more(&self) -> bool {
        self.sources.iter().any(|s| !s.done)
    }
}

fn archived_at(thread: &Channel) -> &str {
    thread.thread_metadata.as_ref().and_then(|m| m.archive_timestamp.as_deref()).unwrap_or_default()
}

impl State {
    /// Loads the first archived threads of a channel, unless they are known.
    pub(in crate::app) fn load_archive(&mut self, channel: &str) {
        if self.thread_tools.archives.contains_key(channel) {
            return;
        }
        let source = |path, by_id| Source { path, by_id, before: None, done: false };
        let mut sources = vec![source("threads/archived/public", false)];
        // Only text channels have private threads. Moderators may read those they aren't in.
        if self.channel(channel).is_some_and(|c| c.kind == 0) {
            sources.push(if self.can(channel, perm::MANAGE_THREADS) {
                source("threads/archived/private", false)
            } else {
                source("users/@me/threads/archived/private", true)
            });
        }
        self.thread_tools.archives.insert(channel.to_owned(), Archive { sources, ..Default::default() });
        self.load_more_archive(channel);
    }

    /// The next page of every list that has one.
    pub(in crate::app) fn load_more_archive(&mut self, channel: &str) {
        let Some(archive) = self.thread_tools.archives.get_mut(channel).filter(|a| a.waiting == 0) else { return };
        archive.error = None;
        let wanted: Vec<(usize, Source)> = archive.sources.iter().cloned().enumerate().filter(|(_, s)| !s.done).collect();
        archive.waiting = wanted.len();
        for (i, source) in wanted {
            let mut path = format!("/channels/{channel}/{}?limit={PAGE}", source.path);
            if let Some(before) = &source.before {
                path.push_str(&format!("&before={}", before.replace(':', "%3A").replace('+', "%2B")));
            }
            let id = channel.to_owned();
            self.call(Request::get(path), move |s, result, _| s.take_archive(&id, i, result));
        }
    }

    fn take_archive(&mut self, channel: &str, source: usize, result: Result<Value, String>) {
        let Some(archive) = self.thread_tools.archives.get_mut(channel) else { return };
        archive.waiting = archive.waiting.saturating_sub(1);
        let answer = match result {
            Ok(answer) => answer,
            Err(e) => return archive.error = Some(e),
        };
        let threads: Vec<Channel> = answer["threads"].as_array().into_iter().flatten()
            .filter_map(|t| serde_json::from_value(t.clone()).ok()).filter(Channel::is_thread).collect();
        let last = threads.last().map(|t| if archive.sources[source].by_id { t.id.clone() } else { archived_at(t).to_owned() });
        let source = &mut archive.sources[source];
        // Without a new place to go on from, the same page would come again.
        source.done = answer["has_more"] != true || last.as_ref().is_none_or(|l| l.is_empty() || source.before.as_ref() == Some(l));
        source.before = last;
        self.thread_tools.take_archived(channel, threads);
    }
}

impl Threads {
    /// A page of a channel's archived threads, which leave its active ones; latest archived first.
    fn take_archived(&mut self, parent: &str, mut threads: Vec<Channel>) {
        for thread in &mut threads {
            thread.thread_metadata.get_or_insert_with(Default::default).archived = true;
            if thread.starter_author.is_none() {
                let known = self.active(parent).iter().chain(self.archived(parent));
                thread.starter_author = known.into_iter().find(|old| old.id == thread.id).and_then(|old| old.starter_author.clone());
            }
        }
        if let Some(active) = self.active.get_mut(parent) {
            active.retain(|old| threads.iter().all(|t| t.id != old.id));
        }
        let list = self.archived.entry(parent.to_owned()).or_default();
        list.retain(|old| threads.iter().all(|t| t.id != old.id));
        list.extend(threads);
        list.sort_by(|a, b| archived_at(b).cmp(archived_at(a)));
    }
}

pub(in crate::app) fn scene_archived_threads(s: &mut State) {
    forum::scene_forum(s);
    let thread = Channel {
        id: "33".into(),
        kind: 11,
        name: Some("How should I cache textures?".into()),
        parent_id: Some("30".into()),
        owner_id: Some("8".into()),
        last_message_id: Some("9012".into()),
        message_count: Some(12),
        member_count: Some(5),
        thread_metadata: Some(ThreadMetadata {
            archived: true,
            ..Default::default()
        }),
        starter_author: Some(demo_user("8", "Cleo")),
        ..Default::default()
    };
    s.thread_tools.archived.insert("30".into(), vec![thread]);
    s.thread_tools.archives.insert("30".into(), Default::default());
    s.location.panel = Some(ChannelPanel::ArchivedThreads);
}

#[cfg(test)]
mod tests {
    use super::super::super::admin::testing::with_role;
    use super::super::super::rest::testing;
    use super::*;

    fn asked(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>) -> Vec<(u64, String)> {
        std::iter::from_fn(|| testing::next_call(rx)).map(|(id, r)| (id, r.path)).collect()
    }

    fn page(ids: &[(&str, &str)], more: bool) -> Result<Value, String> {
        let threads: Vec<Value> = ids.iter().map(|(id, at)| json!({"id": id, "type": 11, "name": id, "parent_id": "20", "thread_metadata": {"archive_timestamp": at}})).collect();
        Ok(json!({"threads": threads, "has_more": more}))
    }

    #[test]
    fn private_threads_are_listed_as_permitted_and_more_load_on_request() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        with_role(&mut s, perm::VIEW_CHANNEL | perm::MANAGE_THREADS);
        s.load_archive("20");
        let calls = asked(&mut rx);
        assert_eq!(calls[1].1, "/channels/20/threads/archived/private?limit=50");
        s.thread_tools.archives.clear();
        with_role(&mut s, perm::VIEW_CHANNEL);
        s.load_archive("20");
        let calls = asked(&mut rx);
        let paths: Vec<&str> = calls.iter().map(|c| c.1.as_str()).collect();
        assert_eq!(paths, ["/channels/20/threads/archived/public?limit=50", "/channels/20/users/@me/threads/archived/private?limit=50"]);
        s.load_more_archive("20");
        assert!(asked(&mut rx).is_empty(), "the first pages are still on their way");
        s.answer_call(calls[0].0, page(&[("1", "2026-03-01T00:00:00+00:00"), ("2", "2026-01-01T00:00:00+00:00")], true), &mut tx);
        s.answer_call(calls[1].0, page(&[("3", "2026-02-01T00:00:00+00:00")], false), &mut tx);
        let ids = |s: &State| s.thread_tools.archived("20").iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&s), ["1", "3", "2"], "latest first, whichever list they are from");
        assert!(s.thread_tools.archives["20"].more());
        s.load_more_archive("20");
        let calls = asked(&mut rx);
        assert_eq!(calls.iter().map(|c| c.1.as_str()).collect::<Vec<_>>(), ["/channels/20/threads/archived/public?limit=50&before=2026-01-01T00%3A00%3A00%2B00%3A00"]);
        s.answer_call(calls[0].0, Err("offline".into()), &mut tx);
        assert_eq!(s.thread_tools.archives["20"].error.as_deref(), Some("offline"));
        s.load_more_archive("20");
        let calls = asked(&mut rx);
        s.answer_call(calls[0].0, page(&[("4", "2025-01-01T00:00:00+00:00")], false), &mut tx);
        assert_eq!(ids(&s), ["1", "3", "2", "4"]);
        assert!(!s.thread_tools.archives["20"].more() && s.thread_tools.archives["20"].error.is_none());
    }
}
