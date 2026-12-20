# Scope: Message search (#3) and pinned messages (#4)

## Goal
Add message search (#3) across accessible channels and a pinned-messages view (#4) for the open channel. Both are currently listed as out of scope in `plans/discord-client/features.md`.

## Discord API/gateway endpoints and events involved
- **Search:** REST `GET /guilds/{guild_id}/messages/search?content=...` (guild search; Discord search is not a universal DM search). Support filters such as author/channel only if deliberately scoped. No gateway event is needed; refresh results on demand.
- **Pins:** REST `GET /channels/{channel_id}/pins`. Pin/unpin actions, if included, use `PUT`/`DELETE /channels/{channel_id}/pins/{message_id}`. Live updates can use `CHANNEL_PINS_UPDATE`; handle `last_pin_timestamp` if useful.
- Search availability, endpoint behavior, and access for user-token clients must be treated as uncertain and mock-verified; the current client uses API v9.

## Model/state/worker changes by file
- `src/model.rs`: represent search response/result metadata (Discord returns a search envelope, not just `Vec<Message>`); deserialize pin-update timestamp as needed. Existing `Message` can hold message contents.
- `src/api.rs`: add encoded search query and pin-list methods; optionally pin/unpin methods. Preserve existing error and retry handling.
- `src/worker.rs`: add search/pins commands and result events; route requests and errors. Add pin/unpin commands/events only if mutations are in scope.
- `src/gateway.rs`: parse and forward `CHANNEL_PINS_UPDATE` if keeping pins live; no search-specific gateway work.
- `src/app.rs`: own search query/results/loading/error and pin-list/loading state; apply events, clear or preserve results intentionally on channel changes, and issue worker commands.

## UI changes
- Add a search entry point and query/results panel, with loading, empty, and error states. Selecting a result should navigate to its channel and message; jumping to older messages may require fetching history around the result rather than current “load older” pagination.
- Add a pins affordance in the channel header and a pinned-message panel/list. Selecting a pin should navigate to the message; show empty/loading/error states. Pin/unpin controls are optional scope.

## Test plan
- **Mock tests:** assert search URL/query encoding and response parsing; pin-list URL and response parsing; worker command-to-event behavior; app selection/navigation and stale-result handling; pin update event decoding/state updates. Exercise HTTP errors and rate limits.
- **Headless scenes:** add scenes for search populated/empty/error and pins populated/empty; verify snapshots at narrow and normal window sizes. Existing scene harness in `src/app.rs` supports headless snapshots without real-account login.

## Risks
- **Account safety/ToS:** this is a user-token client using unofficial Discord endpoints. Automating a user account outside supported clients may violate Discord terms and can trigger rate limits, restrictions, or account action. Search endpoints in particular may be undocumented/unstable. Avoid aggressive polling; make search explicit, debounce only if safe, and surface failures without retry loops.
- Search may require guild context or return partial/inaccessible results; DM search may not be supported. Result navigation to unloaded/old messages needs extra history-loading logic.
- Pins can change while the panel is open; without gateway updates the view can be stale. Respect permission failures and avoid implying that all users can pin/unpin.

## Effort and ordered steps
**M (search) + S (pins list); M overall** if both are read-only views. Add pin/unpin mutation and robust jump-to-old-message behavior, and effort moves toward **L**.

1. Confirm supported scope: guild-only search, read-only pins, and result-jump behavior.
2. Add response models and REST methods with mock tests.
3. Wire worker commands/events and tests.
4. Add app state/reduction and interaction tests.
5. Build search and pins UI; handle loading, empty, error, and stale state.
6. Add headless scenes and verify snapshots.
