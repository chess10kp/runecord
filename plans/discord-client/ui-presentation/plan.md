# UI presentation improvements (#11, #12, #14)

## Brief
1. **What:** Add hover/focus-revealed message actions, make the message pane behave at narrow widths, and add lightweight syntax coloring to fenced code.
2. **Why:** Keep message chrome quiet, make long code readable without adding a large dependency, and avoid clipped or pathological layouts when the window is narrow.
3. **Before / after:** Message actions are always painted, code is monochrome, and sidebars can leave little room for chat. Afterwards, actions reveal on row hover or keyboard focus without changing layout, code has safe language-aware colors, and narrow windows use a more compact layout with wrapping code.
4. **Decisions:** Use Rune's hover groups and focus-within behavior; use a small in-tree lexer for Rust, Python, JavaScript/TypeScript and JSON (unknown languages stay plain); reserve action space; hide the members panel and reduce navigation widths at narrow sizes; avoid `min_w(0)`, `w(0)` and `row().wrap()`.
5. **Observable acceptance:** Controls are quiet until hover/focus (or while delete confirmation is armed), still have labels and preserve two-click delete; long code wraps and common languages get distinct syntax spans; unknown/large code stays plain; narrow and normal headless scenes render without hanging and retain a usable composer/sidebar.

## Current state and evidence
- `src/app.rs::actions` paints reply/edit/delete for each message, and `messages_view` places them beside a growing body column.
- `src/markdown.rs::blocks` already separates fenced code and records an optional language, but there is no code tokenizer or highlighter dependency.
- At a 640×480 headless capture, the fixed sidebars and member pane crowd the chat and overflow the viewport. This run completed, so the observed issue is clipping/constraint pressure rather than a reproduced infinite hang.
- Rune provides `hover_group`, `group_opacity`, and `group_focus_within`; hidden controls can remain in the tree and retain keyboard access.

## Acceptance criteria
1. **#11 Actions:** Reply is available for every message, edit/delete only for our messages; actions are visually hidden at rest, revealed by hover or keyboard focus, and delete confirmation remains visible and two-click.
2. **#12 Layout:** The message column is capped on wide windows; narrow layouts reclaim space from navigation and omit the members panel; long code can wrap without zero-width constraints or wrapping rows.
3. **#14 Highlighting:** Known languages receive UTF-8-safe token spans and palette-aware colors; unknown languages and inputs above the lexer safety cap render as ordinary monospace text.
4. Existing mock-backed behavior and the headless scene path remain clean; no new network activity or heavy dependency is added.

## Scope and non-goals
- In scope: message presentation, responsive navigation/member layout, code tokenization, tests, and scenes.
- Out of scope: Discord API/gateway changes, new message features, a third-party parser/highlighter, and custom user-configurable syntax palettes.

## Open decisions
- None. The lightweight lexer is deliberately limited to common lexical forms; it is presentation-only and unknown syntax falls back safely.

## Ordered implementation steps
1. Add the bounded lexer and syntax spans, tests for aliases/fallback/UTF-8 bounds, and a long-code scene (**#14**, acceptance 3–4).
2. Add Rune hover-group opacity to the action slot, preserving its width and keyboard focus; retain armed delete visibility and add a hovered scene (**#11**, acceptance 1 and 4).
3. Add width-aware navigation/member choices and a capped message column; wrap long prose/code and add normal/narrow scenes (**#12**, acceptance 2 and 4).
4. Run formatting, mock/unit tests, clippy, and headless snapshots; update the feature table and verify only intended files are committed (**all**).

## Verification matrix
| Criterion | Verification |
|---|---|
| 1 | UI-state tests for edit ownership and two-step delete; headless hover/focus tree and snapshot. |
| 2 | `--scene narrow --size 640x480 --scale 1 --snap ...` under `timeout`, plus normal-size scene; inspect snapshots and tree. |
| 3 | Unit tests for Rust/Python/JS/JSON, unknown tags, oversized input, and UTF-8 range boundaries. |
| 4 | `cargo test`; `cargo clippy --all-targets`; no new dependencies or network test endpoints. |

## Implementation evidence and verification
- **#14:** The in-tree lexer colors Rust, Python, JavaScript/TypeScript, and JSON tokens. Unknown languages and blocks over 64 KiB stay plain. Unit coverage includes aliases, token kinds, and UTF-8-safe ranges. `--scene code` shows colored and fallback blocks plus a long line.
- **#11:** Action slots stay in layout and use Rune `hover_group`/`group_opacity`; buttons are explicitly focusable and labeled. Armed delete keeps the slot visible. `--scene hover-actions` shows the hovered controls; the existing delete test confirms two clicks.
- **#12:** The message column is capped at 960 scaled points. Prose and fenced code wrap anywhere. Below 900 scaled points the member panel and header toggle are hidden and the channel list narrows; below 680 the rail and list compact further. Headless normal (1040×680) and narrow (640×480) scenes completed under timeout; the narrow snapshot keeps navigation and composer visible and did not hang.
- **Checks:** `cargo test` — 41 passed, 2 ignored (live smoke and optional soak); `cargo clippy --all-targets` — clean. No real Discord connection or token was used.

## Risks and rollback
- A small lexer is not a full language parser; keep its coverage explicit and preserve plain fallback.
- Fully transparent controls must remain reachable by keyboard and not intercept pointer hits; verify focus-within and hovered scenes.
- Rune narrow-window regressions may be device/scale-specific; exercise both standard and reduced sizes.
- Rollback: revert the individual feature commits; no model, worker, gateway, or API state changes are involved.
