# Plan: composer resize and Markdown blockquotes

## Five-question brief

1. **What:** Implement runecord issues #17 and #18: a bounded auto-growing message composer and blockquote presentation for Markdown message content.
2. **Why:** Long drafts are difficult to review in the fixed-height composer, and quoted messages currently lack a visual block treatment despite inline Markdown rendering already being available.
3. **Before / after:** Before, the composer input and bar use a fixed 44 scaled-pixel height, and message content is split only into prose/code blocks. After, the editor grows for wrapped and multiline drafts within a cap while controls remain usable, and quoted lines render as grouped, distinct blocks without breaking inline styles.
4. **Decisions:** Implement in two isolated worktrees using one Sonnet agent per issue; integrate only after review. Recognize a quote marker only at a line start (with whitespace or end after `>`), group adjacent quote lines, and preserve inline parsing within quote text. Use Rune's available sizing/scroll behavior rather than replacing the persistent `TextEdit`. Do not add live Discord checks or broaden into #15 voice/video.
5. **Observable acceptance:** Regression tests cover multiline/wrapped growth and the cap/control layout as feasible in the existing headless UI test setup; parser/render coverage covers quotes mixed with normal text and inline formatting, adjacent quote grouping, and ordinary greater-than text; full tests, clippy, and diff checks pass.

## Current state and evidence

- **Checkout:** Initial scoping was clean at `688a64c`. Both issue commits have been integrated locally: `d899707` (#18 blockquotes), `421ae77` (#17 composer), and `6268f41` (formatting only for new code). At code verification, `master` was clean at `6268f41`, 14 commits ahead of `origin/master`; this evidence refresh is local and no remote changes were made.
- **Issue #17:** Open. The issue requires expansion for wrapped and pasted multiline text, a sensible maximum height with scroll and send/attachment access, and stable draft/caret state.
- **Issue #18:** Open. The issue requires blockquote styling, grouping consecutive quote lines, avoiding false positives for ordinary greater-than characters, and renderer coverage with inline formatting.
- **Implementation evidence:** `src/app.rs` retains the persistent `State.draft` and uses Rune `auto_grow` with an eight-line-plus-padding cap. Its regression checks hard lines, wrapping, paste, over-cap caret scrolling, shrinking, Shift+Enter, and send/attach control bounds. `src/markdown.rs` adds `Block::Quote`, groups `> ` / lone `>` lines, and message rendering uses `markdown_el()` inside the quote rail. Parser tests and `tests/quote_scene.rs` cover inline styling, quoted code and ordinary comparisons.
- **Existing constraints:** The prior review work is committed locally; keep #15 out of scope. The repo-wide `cargo fmt -- --check` baseline reports drift including untouched files, so avoid mass-reformatting unrelated code.

## Acceptance criteria

1. **Composer grows naturally:** Wrapped and multiline/pasted drafts increase the visible editor height without replacing or resetting its `TextEdit` state.
2. **Composer remains bounded and usable:** Growth has a documented sensible cap; the editor scrolls beyond it; send and attachment controls remain reachable and laid out correctly.
3. **Quotes render as blocks:** A quote marker at line start produces a distinct visual treatment; adjacent quoted lines are grouped; ordinary greater-than operators or text are not treated as quote blocks.
4. **Markdown compatibility:** Inline styles, mentions, links, emoji, and normal prose retain existing behavior inside and around quotes; fenced code behavior is not regressed.
5. **Verified local changes:** Focused regressions and the complete local test suite pass; clippy and `git diff --check` pass. No real Discord request is made.
6. **Remote boundaries:** Issues #17/#18 remain open; no push, issue closure, release, or voice/video implementation occurs.

## Scope and non-goals

**In scope:** `src/app.rs` composer layout and its UI tests; `src/markdown.rs` block parsing and parser tests; `src/app.rs` message block rendering and relevant headless UI tests; concise feature/audit evidence updates.

**Out of scope:** Voice/video (#15), Discord live-account tests, unrelated markdown features, attachment behavior changes except keeping the control accessible, UI-wide reformatting, push/PR/release, and issue closure.

## Decisions resolved

- The composer cap is eight text lines plus padding, using Rune auto-grow/scroll behavior.
- Blockquotes recognize `> ` and a lone `>` at line start. Indented, nested and `>>>` forms remain out of scope.

## Ordered implementation steps

1. **Implement #17** (AC 1–2): inspect Rune sizing/scroll behavior, add bounded auto-grow while retaining draft state, and test wrapping, multiline paste, cap, caret and controls. Completed in `421ae77`.
2. **Implement #18** (AC 3–4): add grouped quote blocks, inline rendering, parser coverage and headless renderer coverage. Completed in `d899707`.
3. **Review and integrate** (AC 1–6): inspect both Sonnet diffs and test reports; integrate the isolated commits with no conflicts.
4. **Verify and document** (AC 1–6): run the full suite, clippy and diff checks; record formatter drift without mass-reformatting; update feature evidence and this plan.
5. **Finish locally** (AC 6): confirm clean state and open issue state; leave changes unpushed and both issues open; update `.pi/handoff.md`.

## Verification matrix

| Criterion | Verification |
|---|---|
| AC 1 | `composer_grows_with_the_draft_up_to_a_cap_and_keeps_controls_visible` covers hard lines, wrapping, paste, draft/caret stability, shrink and Shift+Enter. |
| AC 2 | The composer test checks the eight-line-plus-padding cap, overflow/caret scroll, and attach/send rectangles inside the bar and window. |
| AC 3 | Parser tests cover quote grouping, surrounding prose and ordinary greater-than comparisons; `quote_scene_renders_grouped_blockquotes_and_plain_comparisons` checks rendered grouping. |
| AC 4 | Quote coverage includes bold/link text and quoted inline code; existing Markdown/code tests pass. |
| AC 5 | Integrated `cargo test`: 106 unit and 1 headless integration test passed, 2 ignored; clippy with warnings denied and `git diff --check` passed. `cargo fmt -- --check` remains non-green due existing repository-wide drift; new code was formatted without mass-formatting old code. |
| AC 6 | Issues #17 and #18 remain open; commits remain local/unpushed and no Discord contact occurred. |

## Material risks and rollback

- The new UI coverage is headless; no real-window visual check was performed. User-entered and pasted text follows the caret, while direct programmatic draft assignment alone does not reposition the view.
- Quote syntax is intentionally limited to `> ` and lone `>` at line start. Indented/nested/`>>>` forms are unsupported, and a fence that opens inside a quote but closes outside one is not treated as a code block.
- If either feature regresses, revert only its local feature commit (`421ae77` or `d899707`) and any narrowly scoped follow-up needed; do not reset or discard unrelated commits.

## Verification results

- `cargo test`: **107 passed, 2 ignored** (106 unit tests plus the blockquote headless scene integration test).
- `cargo clippy --all-targets --all-features -- -D warnings`: passed.
- `git diff --check`: passed.
- `cargo fmt -- --check`: not green because of existing repository-wide drift, including untouched areas of `src/app.rs` and `src/markdown.rs` and unrelated files. New code was locally formatted; no broad reformat was applied.
- Real Discord and real-window checks were not run. Both features have headless coverage.
- #17 and #18 remain open; no push or issue closure was performed.
