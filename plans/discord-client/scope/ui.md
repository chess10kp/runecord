# Scope: Hover-only action buttons (#11), narrow message column / Rune layout hangs (#12), syntax highlighting (#14)

## Goal
- **#11 Hover-only actions:** show reply/edit/delete controls only while the message row is hovered; retain keyboard/accessibility labels and delete confirmation.
- **#12 Narrow message column / Rune layout hangs:** constrain message content width and eliminate or work around the Rune layout behavior that hangs at narrow window sizes.
- **#14 Syntax highlighting:** highlight fenced code by language while preserving plain-text fallback and safe rendering.

## Discord API/gateway endpoints and events involved
- No new Discord endpoints or gateway events appear necessary. Existing message history/send/edit/delete and `MESSAGE_CREATE`/`MESSAGE_UPDATE` handling already deliver content and code fences.
- These are local presentation/layout changes; do not add network behavior.

## Model/state/worker changes by file
- **`src/model.rs`:** likely none. Message content already carries fenced code.
- **`src/worker.rs`, `src/gateway.rs`, `src/api.rs`:** none expected; no new commands, events, or requests.
- **`src/app.rs`:** track hover target only if Rune’s hover API cannot conditionally render actions directly. Avoid adding durable per-message state if row-hover state suffices.
- **`src/markdown.rs`:** consider a code-block highlighting/tokenization helper, keeping language parsing and plain fallback isolated. No current highlighter dependency is present; adding one is a scope decision.

## UI changes
- **Hover actions:** `actions` currently renders inline controls for every message; condition their visibility on the hovered message row. Ensure controls remain reachable and do not cause row-width/layout shifts.
- **Narrow layout:** `messages_view` uses full-width rows with fixed padding, avatar gutter, and action controls; message bodies have some width limits (e.g. embeds), but no obvious overall content cap. Reproduce the hang at narrow widths before choosing responsive sizing, wrapping, clipping, or a Rune-specific workaround. Keep composer/sidebar usable.
- **Syntax highlighting:** replace the single monochrome `rich(...).mono()` code span in `message_body` with token-colored spans in the active palette. Preserve language label, wrapping/overflow behavior, and plain fallback for unknown languages.

## Test plan (mock tests + headless scenes)
- **Mock/unit:** no API changes expected. Add tests for code-fence language/body tokenization, unknown-language/plain fallback, and span bounds; test narrow-width sizing/constraints if logic is extracted. Verify delete confirmation and reply/edit behavior remain unchanged.
- **Headless scenes:** extend `scene_main` or add focused scenes for hovered message actions, long fenced code at narrow widths, and mixed light/dark syntax colors. Capture snapshots at normal and narrow viewport sizes; exercise hover if scene tooling supports it. Confirm the former hang is gone.

## Risks (including account-safety/ToS for a user-token client)
- Rune hover/render behavior may make conditional action visibility inaccessible or layout-unstable; hiding controls must not block keyboard/screen-reader use.
- A narrow-width fix could mask rather than solve a Rune layout bug; reproduce and isolate with a minimal scene.
- Syntax rendering can regress wrapping or allocate excessive work for large code blocks; unknown languages and malformed fences need safe fallback.
- This project uses user tokens and user-client gateway identification. Discord restricts/does not support automating normal user accounts through self-bots; account action or termination is possible. These features add no account activity, but testing must not assume user-token usage is permitted. Never expose tokens in fixtures, logs, or snapshots.

## Effort and ordered steps
- **#11 S:** verify Rune row-hover semantics; gate actions; preserve accessibility and confirmation; test/snapshot.
- **#12 M/L:** reproduce hang and identify trigger; prototype constrained message layout; validate narrow/normal viewport scenes and scroll/composer behavior.
- **#14 M:** choose/add tokenizer or highlighting dependency; implement token spans with fallback; test languages, malformed/unknown blocks, themes, and large input.
