# Plan: composer resize and Markdown blockquotes

## Five-question brief

1. **What:** Implement runecord issues #17 and #18: a bounded auto-growing message composer and blockquote presentation for Markdown message content.
2. **Why:** Long drafts are difficult to review in the fixed-height composer, and quoted messages currently lack a visual block treatment despite inline Markdown rendering already being available.
3. **Before / after:** Before, the composer input and bar use a fixed 44 scaled-pixel height, and message content is split only into prose/code blocks. After, the editor grows for wrapped and multiline drafts within a cap while controls remain usable, and quoted lines render as grouped, distinct blocks without breaking inline styles.
4. **Decisions:** Implement in two isolated worktrees using one Sonnet agent per issue; integrate only after review. Recognize a quote marker only at a line start (with whitespace or end after `>`), group adjacent quote lines, and preserve inline parsing within quote text. Use Rune's available sizing/scroll behavior rather than replacing the persistent `TextEdit`. Do not add live Discord checks or broaden into #15 voice/video.
5. **Observable acceptance:** Regression tests cover multiline/wrapped growth and the cap/control layout as feasible in the existing headless UI test setup; parser/render coverage covers quotes mixed with normal text and inline formatting, adjacent quote grouping, and ordinary greater-than text; full tests, clippy, and diff checks pass.

## Current state and evidence

- **Checkout:** At initial scoping `/home/jac/repos/runecord` was clean at `688a64c`, nine commits ahead of `origin/master`. The plan is recorded in local commit `21834bd`; the primary tree remains clean at that commit, ten ahead. Implementation worktrees are isolated at the shared code baseline `688a64c`.
- **Issue #17:** Open. The issue requires expansion for wrapped and pasted multiline text, a sensible maximum height with scroll and send/attachment access, and stable draft/caret state.
- **Issue #18:** Open. The issue requires blockquote styling, grouping consecutive quote lines, avoiding false positives for ordinary greater-than characters, and renderer coverage with inline formatting.
- **Implementation evidence:** `src/app.rs` currently gives `text_input(&s.draft, ...)` `.h(sc(44.0))` and wraps it in a bar with the same fixed height. The `TextEdit` is persistent in `State`. `src/markdown.rs` currently exposes `Block::{Text, Code}`, `blocks()` for fenced code and `parse()` for inline formatting; `message_body()` renders those blocks and calls `markdown_el()` for inline styles.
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

## Real open decisions

- The precise composer height cap should follow the existing scale/layout conventions and be asserted against a deterministic boundary; choose a practical cap after checking Rune's sizing and scroll API.
- Quote marker support should match the issue's line-level request. Do not treat an inline comparison such as `1 > 0` as a quote; avoid adding nested/multiline `>>>` semantics unless the existing format/test evidence makes that necessary.

## Ordered implementation steps

1. **Isolate and implement #17** (AC 1–2): create a worktree from the verified base; inspect Rune text-input sizing/scroll semantics; add a capped content-aware editor layout without replacing draft state; add focused headless/UI coverage.
2. **Isolate and implement #18** (AC 3–4): create another worktree from the same base; represent quote groups in the block parser and render them with a clear quote rail/indent; retain `markdown_el()` within quote bodies; add parser/render coverage.
3. **Review and integrate** (AC 1–6): inspect both Sonnet diffs and commit/test evidence; cherry-pick or apply only the reviewed commits; resolve overlapping app/test hunks deliberately.
4. **Verify and document** (AC 1–6): run focused tests, `cargo test`, `cargo clippy --all-targets --all-features -- -D warnings`, and `git diff --check`; run `cargo fmt -- --check` to record the known drift without mass-reformatting; update `features.md` and this plan with actual results.
5. **Finish locally** (AC 6): verify clean/staged state and issue state; leave changes unpushed and both issues open; update `.pi/handoff.md`.

## Verification matrix

| Criterion | Verification |
|---|---|
| AC 1 | Focused headless/layout test for short, multiline, and wrapped composer text; inspect that the persistent `TextEdit` remains the bound state. |
| AC 2 | Assert the configured cap and scroll-capable editor; inspect/render composer scene showing send and attach controls remain accessible at the cap. |
| AC 3 | Parser/render tests for one quote line, adjacent quote lines, prose before/after, and ordinary `>` comparisons. |
| AC 4 | Mixed quote content containing inline bold/link/emoji or existing parser assertions; fenced-code tests remain green. |
| AC 5 | Focused tests, complete `cargo test`, clippy with warnings denied, `git diff --check`; report formatter drift if present. |
| AC 6 | `gh issue view 17/18` confirms open; local `git status`/`git log` confirms no push or issue closure. |

## Material risks and rollback

- Rune sizing may not auto-measure text input height or preserve caret during a changed constraint; prefer existing component semantics and prove behavior with a headless scene/test before expanding scope.
- Quote parsing can accidentally alter fenced code or inline comparison text; keep parsing line-oriented and test quote/text/code boundaries.
- Both features touch `src/app.rs` and may touch test locations. Separate worktrees avoid write races; review and integrate patches deliberately.
- If a patch fails review or verification, omit/revert only that task's own isolated commit; preserve the clean base and all unrelated commits. Do not force-reset or discard user data.

## Verification results

Pending implementation.
