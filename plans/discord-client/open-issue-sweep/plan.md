# Open issue sweep — implementation plan

## Five-question brief

1. **What:** Audit all open runecord issues against the current implementation, patch any concrete code/test gaps in parallel, and separate work that requires a user-run live Discord session.
2. **Why:** The GitHub issue list is still open even though the local feature ledger marks most text-client work complete; the next implementation work should be driven by verified gaps, not duplicate features.
3. **Before / after:** Before, issues #1–16 are open while `plans/discord-client/features.md` marks #1–12, #14 and #16 done; #13's real-account checks are explicitly not run. After, every issue has a code-backed status, remaining offline gaps have focused fixes and tests, and real-account-only checks remain clearly separated.
4. **Decisions:** Keep #15 voice/video out of scope as its issue says. Do not connect to a real Discord account, send messages, use stored credentials, push, publish, or close issues in this sweep. Work only in isolated worktrees; implement only reproducible acceptance-criteria gaps.
5. **Observable acceptance:** Each #1–16 issue is checked against its body and current code/tests; concrete offline gaps are fixed with regression coverage; `cargo fmt --check`, `cargo test`, `cargo clippy --all-targets`, and `git diff --check` pass for integrated work; #13's live pass remains documented as user-run.

## Current state and evidence

- **Repository:** `/home/jac/repos/runecord`, branch `master`, HEAD `555e2b3`, clean and aligned with `origin/master`.
- **Resume packet:** `.pi/handoff.md` existed but was stale (it recorded `7ec4a44` and the previous task as complete); this packet is refreshed for the issue sweep.
- **Issue state:** GitHub currently lists #1–#16 open.
- **Feature ledger:** `plans/discord-client/features.md` marks upload, threads/forums, search, pins, friends/DMs, profiles, notifications, unread state, emoji, hover actions, layout, syntax highlighting, and mute-all complete with mock/headless evidence.
- **Known boundary:** #13 asks for a live pass/soak. Prior task notes say it was not performed and prohibit real-account testing without explicit direction. #15 itself says voice/video is tracking only/out of scope.

## Acceptance criteria

1. **Issue audit:** Compare each open issue's full acceptance/body with implementation, tests, and feature ledger; record issue-by-issue status and evidence.
2. **Offline fixes:** For every demonstrated gap that can be addressed without a real Discord account, implement the smallest consistent fix and a regression test. Do not redo work already covered.
3. **Live-only boundary:** Do not use saved tokens or contact Discord. Keep #13's account-dependent portion pending for the user; identify any safe offline substitute or checklist improvement.
4. **Out-of-scope boundary:** Do not implement voice/video (#15); preserve its documented tracking status.
5. **Integrated quality:** Reconcile isolated worktree commits without dropping existing work; run formatter, full tests, clippy, and diff checks; update feature evidence and this resume packet.
6. **No remote side effects:** Do not push, publish releases/packages, or close GitHub issues as part of this sweep.

## Scope and non-goals

**In scope:** Source/test audit and offline implementation fixes for issues #1–#12, #14, and #16; documentation evidence for #13; issue-by-issue status review for #15.

**Out of scope:** Voice/video implementation, real Discord login or messaging, stored-token inspection, release/AUR work, pushing commits, creating PRs, and closing/relabeling GitHub issues.

## Work tracks

| Track | Issues | Focus |
|---|---|---|
| A | #1, #2, #4 | Upload, threads/forums, pinned messages |
| B | #3, #7, #8, #16 | Search, notifications, unread state, mute all |
| C | #5, #6, #9, #10, #14 | Friends/DMs, profiles, emoji, syntax highlighting |
| D | #11, #12, #13, #15 | Message actions, layout, live-verification boundary, voice/video status |

Each track is audited in a separate worktree. Agents should make changes only for concrete gaps and commit only their own worktree changes.

## Audit findings and isolated fixes

| Issues | Audit outcome |
|---|---|
| #1, #2, #3, #7, #8, #9, #10, #11, #12, #14 | No reproducible offline gap found; existing implementation and mock/headless evidence cover the issue request. |
| #4 | Added Pin for all messages and Unpin in the pins panel; Discord enforces permission, failed operations preserve local state. Mock tests for PUT/DELETE/permission failure and non-own-message availability passed. Integrated commits `f91381b`, `a6aaf4a`. |
| #5 | Added group-DM creation and incoming-request accept/decline flows with mock coverage. Integrated commit `69aaa04`. API assumptions are documented in `features.md` and remain unverified live. |
| #6 | Added profile role IDs and mutual-server details with mock coverage; role IDs are displayed because role names are not in the tested response shape. Integrated commit `69aaa04`. |
| #13 | Offline checklist exists; real-window pass, 30-minute soak, and gateway-close-reason capture remain user-run. No account was accessed. |
| #15 | Left out of scope as requested by the issue. |
| #16 | Added a `mute-all` headless scene and matching-query coverage for both palette actions; focused test and rendered scene passed. Integrated commit `b4cd245`. |

All implementation commits were made in isolated worktrees and have been cherry-picked into the root checkout for integrated verification. The runecord issue states remain open pending final verification and user review.

## Ordered steps

1. **Refresh task state** (AC 1, 3–6): verify branch/HEAD/clean state, refresh `.pi/handoff.md`, and create this durable plan.
2. **Parallel issue audits and fixes** (AC 1–4): run the four tracks in isolated worktrees; use mocks/headless tests only; report completed criteria, gaps, test results, and commit IDs.
3. **Integrate and reconcile** (AC 2, 5): inspect every patch, apply non-overlapping fixes, resolve any conflicts deliberately, and update the feature ledger with verified evidence.
4. **Verify as a whole** (AC 5): run `cargo fmt --check`, `cargo test`, `cargo clippy --all-targets`, and `git diff --check` with the repository's pinned Rust toolchain.
5. **Handoff** (AC 3, 6): update the resume packet with remaining live-only work and the next safe user-run action. Leave issue states and remote repositories unchanged.

## Verification matrix

| Criterion | Verification |
|---|---|
| AC 1 | Per-issue evidence from `gh issue view`, relevant source, tests, and `features.md`; report all #1–#16. |
| AC 2 | Regression tests for any implemented gap, plus review of each worktree diff and commit. |
| AC 3 | Confirm no Discord token/credential or production endpoint is used; preserve #13 manual checklist and mark live tests unrun. |
| AC 4 | Confirm no voice/video code or dependency changes were made. |
| AC 5 | Full format, test, clippy, and diff-check commands on the integrated checkout. |
| AC 6 | `git status`, `git remote -v`, and issue state unchanged; no push or issue close commands. |

## Integrated verification results

- `cargo test`: 93 passed, 2 ignored.
- `cargo clippy --all-targets`: no issues.
- `git diff --check`: passed.
- Debug-only synthetic `mute-all` scene rendered successfully with an isolated `XDG_CONFIG_HOME`; its snapshot showed both palette actions. No token was loaded and no Discord endpoint was contacted.
- `cargo fmt --all -- --check` still reports formatting differences in pre-existing code across the checkout. The newly added pin, group-DM, profile, and mute-all hunks were formatted; the repository-wide baseline is not clean. No broad reformat was applied.

## Material risks

- Several tracks touch `src/app.rs`; isolation avoids shared-file races, but integrating multiple valid changes may require careful conflict resolution.
- Discord endpoints and Rune layout behavior may be undocumented. Use local mocks and existing UI scenes; do not treat mocked behavior as live compatibility.
- The current feature ledger may overstate coverage or use stale test counts. Update it only from evidence gathered in the sweep.

## Rollback

Each agent's work is confined to its own branch/worktree. If a patch fails review or verification, omit that commit from integration; the base implementation remains unchanged. Do not reset or discard existing user work.
