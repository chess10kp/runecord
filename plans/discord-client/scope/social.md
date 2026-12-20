# Scope: Friends list and DM creation (#5) and user profiles (#6)

## Goal
Implement **#5 Friends list and DM creation** and **#6 user profiles**. Current state has existing DM channels and recipient `User` data, but no friend/relationship state, DM creation, or profile view.

## Discord API/gateway endpoints and events involved
- REST: `GET /users/@me/relationships` for friends; `GET /users/{user_id}/profile` for profile details; `POST /users/@me/channels` with `recipient_id` to create/open a 1:1 DM.
- Gateway: handle `RELATIONSHIP_ADD`, `RELATIONSHIP_UPDATE`, and `RELATIONSHIP_REMOVE` to keep the friends list current. Relationship payloads contain relationship type and user data.
- No gateway event is needed for DM creation; REST returns the DM channel. Verify supported endpoints/response shapes against current Discord behavior, as these are undocumented/private API surfaces.

## Model/state/worker changes by file
- `src/model.rs`: extend `User` with optional profile fields (e.g. discriminator, banner, bio, accent color); add a relationship/friend model and parse defaults safely.
- `src/api.rs`: add methods for relationships, profile lookup, and DM creation, with URL-safe IDs and mockable responses.
- `src/gateway.rs`: add relationship gateway events and parse the three dispatch types; preserve existing connection/session behavior.
- `src/worker.rs`: add commands/events for loading friends, requesting profiles, and creating DMs; forward relationship events; report failures and return created channels.
- `src/app.rs`: store friends/profile/loading state; reduce worker events; add actions to load friends, view profiles, and start DMs. Reuse existing `dms`, `open_channel`, avatar fetch/cache, and `DMS` navigation where possible.

## UI changes
- Add a Friends view/list with loading, empty, and error states; allow selecting a friend to open/create a DM.
- Add a profile panel or modal reachable from friend, member, and message-author UI, showing available avatar, name, bio, and banner/accent details with graceful fallbacks.
- Integrate entry points without disrupting existing DM sidebar and channel layout.

## Test plan
- **Mock API tests:** relationship/profile decoding and optional fields; DM creation request body and returned channel; errors/unauthorized responses.
- **Gateway tests:** parse relationship add/update/remove payloads and ensure malformed payloads are ignored safely.
- **State tests:** relationship event updates, profile result/error handling, and created-DM insertion/selection.
- **Headless scenes:** friends populated/empty/loading and profile populated/minimal states; validate snapshots and interactions without logging into a real account.

## Risks
- This is a **user-token client**. Automating undocumented Discord endpoints or gateway behavior may violate Discord Terms, trigger anti-abuse systems, or put accounts at risk. Do not imply official support; avoid password/token collection beyond existing mechanisms, keep tokens secret, and make requests user-initiated and rate-limit-aware.
- Relationship/profile endpoints and payloads may change or be unavailable; fields can be private/partial. DM creation can fail due to privacy settings or blocked users. Handle 403/404 and absent fields without breaking existing chat.
- Keep relationship updates idempotent and avoid duplicate DMs/races with an already-open channel.

## Effort
**L** — several REST/gateway paths, state/event plumbing, and UI flows.

## Ordered steps
1. Confirm endpoint payloads and permitted behavior; define model types and fallback handling.
2. Implement and mock-test API methods.
3. Add gateway relationship dispatch parsing and tests.
4. Add worker commands/events and state reduction.
5. Build Friends and profile UI with headless scenes.
6. Test DM creation, relationship updates, errors, and existing DM navigation for regressions.
