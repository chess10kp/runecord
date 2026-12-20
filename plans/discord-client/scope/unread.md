# Scope: Real unread state from READY with ack (#8)

## Goal
Initialize unread state from Discord `READY`, then keep it accurate as messages arrive and channels are acknowledged. Preserve existing live-message unread behavior.

## Discord API/gateway endpoints and events involved
- Gateway `READY`: parse `private_channels` and guild/channel read-state data, especially per-channel `last_message_id` and `last_read_id`/mention counts if present. Current code ignores the READY payload.
- Gateway `MESSAGE_CREATE`: already decoded and forwarded; use it to advance unread state for channels other than the open channel and ignore own messages.
- REST `GET /users/@me/channels`: currently populates DMs, but does not provide authoritative read state.
- REST `POST /channels/{channel_id}/messages/{message_id}/ack`: acknowledge the latest visible message when opening/reading a channel. Verify the expected request body/response against Discord’s current API behavior; avoid acking just on channel selection if history has not loaded.

## Model/state/worker changes by file
- `src/model.rs`: add minimal READY/read-state models (channel ID, last-message/read IDs, optional mention count) with tolerant serde defaults.
- `src/gateway.rs`: emit a typed READY/read-state event and parse relevant READY fields; add a gateway test fixture. Continue forwarding MESSAGE_CREATE as today.
- `src/worker.rs`: add an acknowledgement command and API call; forward READY state to the app. Trigger ack only after channel history is available, using the newest visible message ID.
- `src/api.rs`: implement the ack request and mock-server coverage. Keep endpoint details isolated here.
- `src/app.rs`: store per-channel read markers/unread state; seed from READY, reconcile against channel/message IDs, update on incoming messages, and clear/ack after successfully opening/loading the channel. Preserve own-message/open-channel exclusions and existing sidebar aggregation.

## UI changes
Existing channel bolding/dot and guild/DM unread aggregation can remain. Ensure initial READY-derived unread state is reflected immediately, including DMs; retain the dot until acknowledged, and avoid showing unread for the currently open channel.

## Test plan (mock tests + headless scenes)
- Gateway mock: READY with read-state and private-channel data produces expected typed event; missing/partial fields do not fail parsing.
- API mock: ack sends the expected channel/message request and handles success, rate limit, and failure.
- App tests: READY seeds unread correctly; messages newer than read marker mark unread; own/open-channel messages do not; opening a channel clears only that channel and requests ack after history arrives.
- Headless scene: show distinct read/unread channels and guild/DM rollups; add a case showing READY-seeded unread, not just the scene’s manually inserted unread flag.

## Risks
- Discord’s READY/read-state payload shape and `ack` endpoint semantics may be undocumented or change; validate with fixtures and conservative fallbacks.
- REST and gateway state can race or arrive out of order; compare snowflake IDs and avoid clearing unread before successful history/ack.
- User-token clients are not an officially supported bot API use and may violate Discord’s Terms or trigger account restrictions. Token handling and automated acknowledgements increase account-safety exposure; document this clearly, avoid aggressive requests, and do not bypass rate limits.

## Effort
**M**

## Ordered steps
1. Confirm READY fields and ack endpoint behavior; record fixtures for current expected payloads.
2. Add model types and gateway READY parsing/tests.
3. Add REST ack method, worker command, and mock tests.
4. Integrate READY seeding, live-message updates, and post-history acknowledgement in app state.
5. Extend app tests and headless scenes; verify sidebar rendering and failure/race behavior.
