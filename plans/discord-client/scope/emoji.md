# Scope: Inline custom emoji in text (#9), unicode emoji reaction verification and emoji picker (#10)

## Goal
- Render inline Discord custom emoji (`<:name:id>`, `<a:name:id>`) as CDN images instead of `:name:` text.
- Verify unicode reaction add/remove works end-to-end; add an emoji picker for composing reactions, supporting unicode and available custom emoji.

## Discord API/gateway endpoints and events
- Existing reaction REST: `PUT`/`DELETE /channels/{channel}/messages/{message}/reactions/{emoji}/@me`; unicode keys are percent-encoded, custom keys are `name:id`.
- Existing gateway: `MESSAGE_REACTION_ADD` and `MESSAGE_REACTION_REMOVE`; current handling already parses emoji and updates reaction counts/“mine”.
- Custom picker inventory: likely `GET /guilds/{guild_id}/emojis` for guild custom emoji; DM context needs a defined fallback (e.g. recent/message-visible emoji only). No gateway additions required.
- Custom emoji image CDN: `https://cdn.discordapp.com/emojis/{id}.{png|gif}?size=...`; animated emoji should use GIF where supported.

## Model/state/worker changes by file
- `model.rs`: retain inline custom-emoji tokens and expose ID/name/animated metadata to rendering; confirm `Emoji::api_key()` handles unicode and custom names/IDs.
- `markdown.rs`: parser must emit custom-emoji runs/tokens with metadata rather than flattening to `:name:`; preserve markdown styling and malformed-token fallback.
- `app.rs`: add picker visibility/query/selection state; extract inline emoji image URLs from messages and route them through the existing image fetch/cache path; render image runs and picker choices.
- `api.rs`: add guild emoji fetch; verify reaction endpoint path encoding with mock responses, especially unicode and custom emoji.
- `worker.rs`: add fetch-emoji command/event and propagate result/errors; reuse existing image fetching where suitable.
- `gateway.rs`: likely no behavior change; tests should verify reaction dispatch for unicode emoji, including `MESSAGE_REACTION_ADD/REMOVE`.

## UI changes
- Replace inline custom emoji text with appropriately sized cached images, with readable text fallback on fetch failure.
- Add an accessible emoji-picker button beside the composer; show unicode choices and custom emoji for the current guild, allow selection to add a reaction to the intended message. Clarify target-message interaction in UI (picker should be opened from a message/reaction action, not silently attach to the composer).
- Provide loading/empty/error states and avoid disruptive picker focus behavior.

## Test plan (mock tests + headless scenes)
- Parser tests: static/animated custom token extraction; malformed tokens, markdown boundaries, and ordinary colon text remain safe.
- API mock tests: exact percent-encoded unicode and `name:id` reaction paths; guild emoji response parsing and errors.
- Gateway fixture tests: unicode add/remove dispatch; app reducer updates counts and `me` correctly, including repeated/unknown removals.
- Headless scenes: inline emoji loading/cached/failure fallback; picker open, selection, empty/custom/unicode states, keyboard/focus, and reaction target behavior.

## Risks
- User-token clients are not an officially supported Discord API use and may violate Discord ToS; account restriction/termination is possible. Avoid framing or shipping this as supported automation; explicitly disclose risk and do not add scraping/workarounds.
- Custom emoji availability depends on guild access and permissions; stale/unavailable emoji can fail to render or react.
- Emoji asset formats, animation, and Unicode variation/ZWJ sequences need careful handling; avoid malformed URLs or incorrect encoding.
- Picker may require additional guild state/fetching and can increase requests; cache and scope requests conservatively.

## Effort
**M** — parser/render integration plus picker and coverage; gateway reaction flow is already present.

## Ordered steps
1. Add a typed inline custom-emoji token representation and parser tests.
2. Add inline image URL resolution and render/cache/fallback behavior.
3. Add guild emoji API/model and worker events, with mock tests.
4. Add picker state and UI; define message-target interaction and empty/error behavior.
5. Verify unicode reaction REST/gateway round trips and run headless scenes.
