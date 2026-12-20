# Scope: Threads and forum channels (#2)

## Goal
Show forum channels in the server sidebar, browse active and public archived threads from forum/text channels, and open a post as a thread conversation. Allow replies in unlocked, unarchived threads and creation of text-only forum posts. Resolve the starter author from the starter message before falling back to the owner ID. Moderation remains out of scope.

## Discord API/gateway endpoints and events
- REST: `GET /guilds/{guild_id}/channels` currently filters out forum type `15`; retain it and model its metadata.
- REST: `GET /channels/{channel_id}/threads/active` for active threads. Consider `GET /channels/{channel_id}/threads/search?archived=false` only if active threads are insufficient.
- REST: `GET /channels/{channel_id}/threads/archived/public?limit=100` for public archived threads; private archived-thread membership is not included.
- REST: `POST /channels/{forum_id}/threads` with `name` and starter `message.content` to create a forum post. Do not retry this non-idempotent request after a rate limit.
- REST: `GET /channels/{thread_id}/messages?limit=...` is already the history mechanism; thread IDs behave as channel IDs.
- REST: `POST /channels/{thread_id}/messages` reuses the existing message send path for replies.
- Gateway: thread/channel lifecycle dispatches `THREAD_CREATE`, `THREAD_UPDATE`, `THREAD_DELETE`; `THREAD_LIST_SYNC` for thread list refresh. Add dispatch parsing and state events. Existing message events already carry channel IDs and can apply to threads.
- Thread members are optional for read-only scope; add `THREAD_MEMBER_UPDATE` only if membership/participant display is required.

## Model/state/worker changes by file
- `src/model.rs`: represent channel type `15` (forum) and thread types `10`/`11` (public/private). Add parent/thread metadata (`thread_metadata`, `message_count`, `member_count`, `owner_id`, etc. as needed) and forum post starter metadata/tags.
- `src/api.rs`: preserve forum channels in `guild_channels`; add active and public-archived thread fetches, forum post creation, and typed deserialization.
- `src/worker.rs`: add commands/events for active/archived thread listing, forum post creation, and gateway thread lifecycle updates.
- `src/gateway.rs`: parse thread dispatches and emit typed events. Subscription payload already requests `"threads": true`; verify behavior and refresh/reconnect handling.
- `src/app.rs`: track active and archived threads by parent, reduce lifecycle events, select/open a thread by its ID, and keep unread/history state keyed by thread ID. Preserve starter authors across list refreshes and resolve them from loaded starter messages.

## UI changes
- `src/app.rs`: render forum channels distinctly; show a post/thread list under the selected forum with title, starter author, activity/count, and archived/locked indicators. Add an archived-thread panel for forum/text parents, a text-only “New post” form, and a composer for unlocked/unarchived thread replies. Selecting a post opens its message history with a forum/thread breadcrumb and parent navigation.
- Handle empty/loading/error states, unread indicators, and read-only messaging for archived/locked threads.
- Add offline scenes covering active and archived lists, post creation, and selected-thread reply UI.

## Test plan
- Mock API tests: guild channel filtering includes type 15; active/archived endpoint URL and response decoding; forum post request/response; message history and reply send for thread IDs; malformed/empty thread metadata.
- Gateway tests: parse each supported thread event and verify channel/parent IDs and optional fields.
- App reducer tests: active/archive create/update/delete and list sync; archived navigation; starter-author precedence; forum post creation success/failure; replies allowed only in active unlocked threads; unread handling.
- Headless scenes: forum sidebar/list, selected thread conversation, and empty/loading state. Keep scenes offline and verify no real login.

## Risks
- User-token client use may violate Discord’s Terms and risk account restrictions. Avoid automating user actions, undocumented endpoints where possible, or aggressive polling; minimize requests and respect rate limits. Clearly disclose account-safety risk.
- Discord thread payloads vary by thread type and may omit optional fields; defensive deserialization is important.
- Archived threads and private-thread visibility need separate scope/permissions handling; active-thread results may not represent all forum posts.

## Effort: M
1. Extend channel/thread state and API decoding for active and archived threads.
2. Add worker paths for archive listing, forum post creation and thread replies.
3. Preserve gateway lifecycle behavior and starter-author resolution across refreshes.
4. Implement state reduction, archived navigation, forum creation, and thread reply UI.
5. Add mock tests and offline headless scenes.
