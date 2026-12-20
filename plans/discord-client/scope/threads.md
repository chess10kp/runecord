# Scope: Threads and forum channels (#2)

## Goal
Show forum channels in the server sidebar, browse their posts, and open a post as a thread conversation. Support viewing active threads and basic live updates; defer creating posts, replying, and moderation unless explicitly included in the feature scope.

## Discord API/gateway endpoints and events
- REST: `GET /guilds/{guild_id}/channels` currently filters out forum type `15`; retain it and model its metadata.
- REST: `GET /channels/{channel_id}/threads/active` for active threads. Consider `GET /channels/{channel_id}/threads/search?archived=false` only if active threads are insufficient.
- REST: `GET /channels/{thread_id}/messages?limit=...` is already the history mechanism; thread IDs behave as channel IDs.
- Gateway: thread/channel lifecycle dispatches `THREAD_CREATE`, `THREAD_UPDATE`, `THREAD_DELETE`; `THREAD_LIST_SYNC` for thread list refresh. Add dispatch parsing and state events. Existing message events already carry channel IDs and can apply to threads.
- Thread members are optional for read-only scope; add `THREAD_MEMBER_UPDATE` only if membership/participant display is required.

## Model/state/worker changes by file
- `src/model.rs`: represent channel type `15` (forum) and thread types `10`/`11` (public/private). Add parent/thread metadata (`thread_metadata`, `message_count`, `member_count`, `owner_id`, etc. as needed) and forum post starter metadata/tags.
- `src/api.rs`: preserve forum channels in `guild_channels`; add active-thread fetch and typed deserialization.
- `src/worker.rs`: add commands/events for thread listing and gateway thread lifecycle updates; fetch active threads when opening/loading a forum.
- `src/gateway.rs`: parse thread dispatches and emit typed events. Subscription payload already requests `"threads": true`; verify behavior and refresh/reconnect handling.
- `src/app.rs`: track threads by parent forum, reduce lifecycle events, select/open a thread by its ID, and keep unread/history state keyed by thread ID.

## UI changes
- `src/app.rs`: render forum channels distinctly; show a post/thread list under the selected forum with title, starter author, activity/count, and archived/locked indicators. Selecting a post opens its existing message-history view with a forum/thread breadcrumb and parent navigation. Handle empty/loading/error states and unread indicators.
- Add a headless scene covering forum sidebar, populated forum list, selected thread, and empty forum.

## Test plan
- Mock API tests: guild channel filtering includes type 15; active-thread endpoint URL/response decoding; message history for thread IDs; malformed/empty thread metadata.
- Gateway tests: parse each supported thread event and verify channel/parent IDs and optional fields.
- App reducer tests: thread create/update/delete and list sync; opening forum/thread transitions; unread handling.
- Headless scenes: forum sidebar/list, selected thread conversation, and empty/loading state. Keep scenes offline and verify no real login.

## Risks
- User-token client use may violate Discord’s Terms and risk account restrictions. Avoid automating user actions, undocumented endpoints where possible, or aggressive polling; minimize requests and respect rate limits. Clearly disclose account-safety risk.
- Discord thread payloads vary by thread type and may omit optional fields; defensive deserialization is important.
- Archived threads and private-thread visibility need separate scope/permissions handling; active-thread results may not represent all forum posts.

## Effort: M
1. Extend channel/thread models and API decoding/filtering.
2. Add active-thread fetch and worker command/event path.
3. Add gateway thread dispatch parsing and tests.
4. Implement state reduction, forum list navigation, and thread history selection.
5. Add mock tests and offline headless scenes.
