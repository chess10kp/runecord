# Scope: Live-window testing and real-Discord soak verification plan (#13)

## Goal
Add repeatable live-window tests for the Discord client and a controlled real-Discord soak checklist, validating end-to-end behavior beyond existing mock-verified features. No product feature or new Discord capability is implied.

## Discord API/gateway endpoints and events involved
- REST already used: `GET /users/@me`, `/users/@me/guilds`, `/users/@me/channels`, `/guilds/{id}/channels`, `/channels/{id}/messages`; message POST/PATCH/DELETE; reactions PUT/DELETE; typing POST.
- Gateway already handled: `READY`/connection lifecycle, heartbeats, resume/reconnect, `MESSAGE_CREATE`, `MESSAGE_UPDATE`, `MESSAGE_DELETE`, `MESSAGE_REACTION_ADD/REMOVE`, `TYPING_START`, member events; `INVALID_SESSION`/auth-failure paths.
- Test observations should cover current endpoints/events only; confirm endpoint behavior with mocks and live authorized test-account use.

## Model/state/worker changes by file
- `src/model.rs`: likely none; reuse existing Discord object models. Add model assertions only if live payloads expose gaps.
- `src/worker.rs`: make worker-level flows observable/testable where needed; verify command→REST→event forwarding and gateway forwarding, failures, and online transitions.
- `src/gateway.rs`: exercise handshake, heartbeats, dispatch, resume/re-identify, close/auth failures using a local gateway fixture. Avoid changing protocol behavior without evidence.
- `src/api.rs`: expand mock-server coverage for endpoint paths, payloads, response parsing and rate-limit/error handling.
- `src/app.rs`: add reducer/state integration assertions for incoming events and resulting UI state; existing headless scenes are visual fixtures, not live sessions.

## UI changes
No user-facing feature expected. Use or extend headless scenes/snapshots for representative live states (connected, reconnecting/offline, incoming/edit/delete/reaction/typing, unread, errors). Keep scene mode isolated from stored credentials and real network access.

## Test plan
- **Mocks:** local HTTP tests for REST requests/responses and failures; local WebSocket tests for gateway identify, heartbeat/ACK, dispatch, disconnect/resume and auth failure; worker event routing and app reducer tests.
- **Headless scenes:** render/snapshot stable states using `--scene`/`--snap`; verify scene mode never logs in or contacts Discord.
- **Real-Discord soak:** opt-in, manual run against a dedicated consenting test account/server and low-risk channel; verify login, history, send/edit/delete/reaction, typing, inbound events, reconnect/recovery and sustained UI responsiveness. Record duration, disconnects/errors, rate limits, and expected-vs-observed results. Never make soak a CI prerequisite.

## Risks
- User-token automation/client use may violate Discord Terms and can trigger account restrictions. Live testing must be explicitly authorized, minimal, non-automated beyond deliberate manual use, and stoppable; do not use a primary account or share/store tokens in logs/artifacts.
- Gateway/API behavior can change; live results are environment-specific. Rate limits, reconnects and test-side messages can make soak results noisy or destructive.
- Headless tests must remain credential-free and network-isolated.

## Effort and ordered steps
**M** — 1. Inventory existing tests/scenes and identify untested flows. 2. Add local REST and gateway fixtures plus worker/reducer integration assertions. 3. Extend deterministic headless scenes/snapshots and verify isolation. 4. Document/run the separately gated, account-safe real-Discord soak and capture findings.
