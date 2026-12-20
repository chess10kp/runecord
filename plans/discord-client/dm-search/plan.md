# DM message search implementation plan

## Brief

1. **What:** Extend message search to the currently selected one-to-one or group DM, while keeping existing guild-wide search.
2. **Why:** Users can find older messages in the conversation they are reading without opening unrelated private conversations.
3. **Before / after:** Search is only available in guild channels and calls `/guilds/{guild_id}/messages/search`. Afterward, the same search panel appears in an open DM and calls `/channels/{channel_id}/messages/search`; result selection opens the matching DM message.
4. **Decisions:** DM search is scoped to the currently selected DM/group-DM, not all private conversations. Reuse the existing search response envelope, panel, stale-request guard, and result-jump behavior.
5. **Observable acceptance:** The DM search control is available only with an open DM; a query calls the channel search endpoint with encoded text; mock results render and jump to the DM message; errors and stale responses do not overwrite current state.

## Current state and evidence

- Checkout: `master` at `9fc6a1d`, clean before this plan.
- `Api::search_messages` in `src/api.rs` calls only the guild endpoint.
- `Cmd::Search` and `Event::SearchResults/SearchFailed` in `src/worker.rs` identify a guild.
- `State::open_search/search` and the `search-open` header control in `src/app.rs` reject or hide search in DMs.
- Search result events already carry request IDs and are ignored after panel/context changes.
- `SearchResponse` already flattens Discord's channel-grouped response; local REST/gateway mocks in `src/tests.rs` cover guild search.
- Existing verification constraints: mocks only; no real Discord token or contact; do not start or kill `./target/debug/runecord`.

## Acceptance criteria

1. **Targeting:** Existing guild search still calls the guild endpoint. An open DM or group DM can search its own channel through the channel endpoint; no unrelated DM channels are searched.
2. **Request/result flow:** Search target identity is preserved through worker events, including failures. Results are accepted only for the active panel, request, and matching guild/DM context.
3. **UI/navigation:** The header offers search in guild channels and open DMs. The panel placeholder identifies the active scope, and result selection navigates to the result in the correct guild or DM context.
4. **Offline verification:** Local HTTP mocks assert encoded guild and DM endpoint paths, decoded results, and an HTTP failure. Reducer tests cover successful DM results, errors, and stale/wrong-channel events; headless search scenes remain usable.
5. **Quality:** `cargo test`, `cargo clippy --all-targets`, and `git diff --check` pass with the specified target directory settings.

## Scope and non-goals

**In scope:** Read-only message search in the selected DM/group-DM; reuse current result cards and message-jump flow; update feature/scope documentation and resume packet.

**Out of scope:** Searching across every DM, user/author/date filters, changing guild search semantics, search polling, live search debounce, new result pagination, and live Discord verification.

## Decisions and open decisions

- Search the currently selected private channel only. Its ID is the endpoint target and request context.
- Use a typed target (`Guild(id)` or `Channel(id)`) rather than inferring scope from the current screen after the request returns.
- Preserve existing explicit-submit behavior. No open product decisions remain.

## Ordered implementation steps

1. **Add typed search targeting and API dispatch** (AC 1–2): model guild-vs-channel scope in worker commands/events; expose the DM channel endpoint and preserve shared response decoding.
2. **Wire state and UI context** (AC 2–3): permit search in open DMs, add the DM header affordance, select the correct scope on submit, and jump results back into DMs.
3. **Add offline coverage** (AC 1–4): extend HTTP mocks and worker integration checks; add reducer checks for DM success/failure and stale or wrong-channel events; add or adapt a DM search headless scene.
4. **Update docs and verify** (AC 4–5): update the feature row and scope; run format, full tests, clippy, and diff checks; record the commit and evidence in `.pi/handoff.md`.

## Verification matrix

| Criterion | Verification |
|---|---|
| AC 1 | Mock requests assert guild and DM channel endpoint paths and percent-encoded query; DM request target is the selected channel. |
| AC 2 | Worker success/error event assertions plus reducer tests for matching, stale, and wrong-context requests. |
| AC 3 | App state tests verify DM search entry, active target, and result navigation; headless scene renders DM results. |
| AC 4 | Full offline `cargo test` suite and relevant mock tests. |
| AC 5 | `cargo fmt --check`, `cargo test`, `cargo clippy --all-targets`, and `git diff --check` using `CARGO_TARGET_DIR=/home/jac/repos/runecord/target CARGO_INCREMENTAL=0`. |

## Material risks

- Discord's private DM search endpoint is undocumented and may differ from the guild response or become unavailable. Keep response decoding shared, test the assumed path locally, and show the returned error without retry loops.
- A DM result must not be treated as a guild result. Typed request context and reducer guards prevent cross-context stale results from replacing the panel.

## Rollback

Revert the DM-search feature commit. The prior guild-only search remains the known working behavior; no persisted data or remote state is changed.

