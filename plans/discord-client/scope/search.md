# Scope: Message search (#3) and pinned messages (#4)

## Goal
Provide message search (#3) across the selected guild and within the currently open DM/group-DM, plus a pinned-messages view (#4) for the open channel. DM search is limited to one conversation; it does not sweep all private conversations.

The DM-search implementation plan is in [`dm-search/plan.md`](../dm-search/plan.md) (with a standalone HTML version beside it).

## Discord API/gateway endpoints and events involved
- **Guild search:** REST `GET /guilds/{guild_id}/messages/search?content=...` searches the selected guild.
- **DM search:** REST `GET /channels/{channel_id}/messages/search?content=...` searches only the open DM/group-DM channel. This private endpoint is undocumented and its availability is uncertain; errors are shown without retry loops.
- No gateway event is needed; refresh results on explicit submit.
- **Pins:** REST `GET /channels/{channel_id}/pins`. Pin/unpin actions, if included, use `PUT`/`DELETE /channels/{channel_id}/pins/{message_id}`. Live updates can use `CHANNEL_PINS_UPDATE`; handle `last_pin_timestamp` if useful.
- Search availability, endpoint behavior, and access for user-token clients must be treated as uncertain and mock-verified; the current client uses API v9.

## Model/state/worker changes by file
- `src/model.rs`: represent search response/result metadata (Discord returns a search envelope, not just `Vec<Message>`); deserialize pin-update timestamp as needed. Existing `Message` can hold message contents.
- `src/api.rs`: add encoded search query and pin-list methods; optionally pin/unpin methods. Preserve existing error and retry handling.
- `src/worker.rs`: typed guild/channel search targets flow through search commands and result/error events; pins commands and result events are also present. Add pin/unpin commands/events only if mutations enter scope.
- `src/gateway.rs`: parse and forward `CHANNEL_PINS_UPDATE` if keeping pins live; no search-specific gateway work.
- `src/app.rs`: own search query/results/loading/error and pin-list/loading state; apply events, clear or preserve results intentionally on channel changes, and issue worker commands.

## UI changes
- Add a search entry point in guild channels and open DMs, with scope-specific prompt text and loading, empty, and error states. Selecting a result navigates to its channel and message; nearby history is fetched around the target.
- Add a pins affordance in the channel header and a pinned-message panel/list. Selecting a pin should navigate to the message; show empty/loading/error states. Pin/unpin controls are optional scope.

## Test plan
- **Mock tests:** assert guild and DM search URL/query encoding and response parsing; pin-list URL and response parsing; worker command-to-event behavior; app selection/navigation and stale/wrong-target handling; pin update event decoding/state updates. Exercise HTTP errors and rate limits.
- **Headless scenes:** search populated/empty/error and DM search, plus pins populated/empty; verify snapshots at narrow and normal window sizes. Existing scene harness in `src/app.rs` supports headless snapshots without real-account login.

## Risks
- **Account safety/ToS:** this is a user-token client using unofficial Discord endpoints. Automating a user account outside supported clients may violate Discord terms and can trigger rate limits, restrictions, or account action. Search endpoints in particular may be undocumented/unstable. Avoid aggressive polling; make search explicit, debounce only if safe, and surface failures without retry loops.
- Search may return partial/inaccessible results; the private DM search endpoint may be unsupported or change. Result navigation to unloaded/old messages depends on nearby-history loading.
- Pins can change while the panel is open; without gateway updates the view can be stale. Respect permission failures and avoid implying that all users can pin/unpin.

## Effort and ordered steps
**M (search) + S (pins list); M overall** if both are read-only views. Add pin/unpin mutation and robust jump-to-old-message behavior, and effort moves toward **L**.

1. Confirm scope: guild-wide search, search only in the selected DM, read-only pins, and result-jump behavior.
2. Add response models and REST methods with mock tests.
3. Wire worker commands/events and tests.
4. Add app state/reduction and interaction tests.
5. Build search and pins UI; handle loading, empty, error, and stale state.
6. Add headless scenes and verify snapshots.
