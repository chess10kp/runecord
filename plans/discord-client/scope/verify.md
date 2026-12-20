# Verification and manual checklist (#13)

## Goal

Verify current Discord-client behavior using local mocks and offline Rune scenes, then provide a short checklist the user can run manually if they independently choose to use an authorized test account. This is not a live-Discord test plan for the agent and does not add product features.

## Safety and scope

- No real Discord token, account, or contact is used in this verification.
- User-token clients and private Discord endpoints may violate Discord’s terms or risk account restrictions. The manual section is optional and for the user only; perform it only if permitted, on an account/server/channel you control. Never share a token with the agent or put one in logs/screenshots.
- Do not run an automated soak, send floods, or repeat non-idempotent actions after an ambiguous response. Voice/video remains out of scope.
- Never start or kill `./target/debug/runecord`. Scene snapshots must use a separate copy of the binary and the `timeout 90 <copy> --scene NAME --snap out.png` form.

## Offline verification gate

Run from the repository with the target directory kept out of the default location:

```sh
CARGO_TARGET_DIR=/home/jac/repos/runecord/target CARGO_INCREMENTAL=0 cargo test
CARGO_TARGET_DIR=/home/jac/repos/runecord/target CARGO_INCREMENTAL=0 cargo clippy --all-targets
rustfmt --edition 2024 --check src/api.rs src/app.rs src/tests.rs src/worker.rs
git diff --check
```

The two ignored tests, `tests::live_smoke` and `tests::soak_survives_reconnect_chaos`, are intentionally not part of this offline gate.

## Verified offline results (2026-12-20)

- `cargo test`: **88 passed, 0 failed, 2 ignored**. The ignored tests are the live smoke and soak checks listed above.
- `cargo clippy --all-targets`: passed.
- `rustfmt --edition 2024 --check src/api.rs src/app.rs src/tests.rs src/worker.rs`: passed.
- `git diff --check`: passed.
- All 35 scenes listed below rendered using a separate copied binary and `timeout 90`; the DM-search, archived-thread, and forum-create snapshots were visually checked.
- No real Discord account, token, or host was contacted. The optional manual checklist remains unrun.

### Coverage map

| Area | Offline evidence |
|---|---|
| API and worker | Local HTTP/WebSocket mocks assert endpoint paths, payloads, response decoding, errors, retry behavior, and command-to-event routing in `src/tests.rs`. No real Discord host is contacted. |
| State/reducers | `src/app.rs` tests cover DM sorting/lifecycle, unread/notifications, friend/profile/DM state, search result scope/staleness, uploads, reactions, and thread/archive/post flows. |
| Headless UI | Synthetic scenes cover login, main/narrow layouts, unread/notifications, friends/profiles, uploads, GIF/emoji, guild/DM search, pins, forums, active threads, archived threads, and forum-post creation. Scene mode must not log in or use a real account. |
| Quality | The gate above must pass; keep test counts and any failures with the final change summary. |

### Headless scene names

Use representative scenes (or all names below) with a copied binary:

- Login/settings: `login-token`, `login-mfa`, `login-error`, `settings`
- Main and activity: `main`, `normal`, `narrow`, `unread`, `notifications`, `switcher`
- Social/DM: `friends`, `friends-empty`, `friends-loading`, `profile`, `profile-minimal`, `search-dm`
- Search/pins: `search`, `search-empty`, `search-error`, `pins`, `pins-empty`
- Messages/uploads/media: `embed`, `gif`, `upload`, `upload-limit`, `emoji`, `emoji-empty`, `emoji-error`, `code`, `hover-actions`
- Forum/threads: `forum`, `forum-empty`, `thread`, `archived-threads`, `forum-create`

Example (replace `NAME` and use an output path of your choice):

```sh
timeout 90 <copy of binary> --scene NAME --snap out.png
```

Scene fixtures use synthetic data. Do not set a token or API override for these runs.

## Optional manual checklist (user-run only)

Only perform these checks if use of the client/account is permitted. Prefer a disposable test server and your own test messages. Do not paste credentials into this chat. Mark each item after a manual run; none of these live checks are claimed as completed here.

- [ ] **Login, logout, and zoom:** Sign in through your chosen supported local flow, confirm the main view loads, verify zoom in/out/reset shortcuts, then log out and confirm the login screen returns.
- [ ] **Guild messages and timestamps:** Open a text channel, confirm history and new messages appear in order, and verify displayed times use the local timezone.
- [ ] **DMs and controls:** Open one-to-one and group DMs; verify the DM list reorders after new activity. Check Mute/Unmute (Block label) on a DM and a guild channel, and confirm the selected state survives a restart if configuration persistence is expected.
- [ ] **Guild and DM search:** Search a guild, open a result, and confirm nearby history loads around it. In a DM, search only the currently open conversation, open a result, and verify switching conversations does not show stale results. Check empty/error presentation if available.
- [ ] **Forums and threads:** Browse active and public archived posts; verify archived/locked threads are read-only and an unlocked active thread accepts a reply. If you choose to test creation, create one text-only forum post once and confirm it opens without duplicate retry.
- [ ] **Attachments:** Attach a small image and a non-image file, inspect/remove a selection, then send a test message. Confirm an over-limit file is rejected and a failed upload keeps its draft/files available for retry.
- [ ] **Reactions and live message actions:** Add/remove a Unicode reaction and an available custom emoji reaction. Verify your own edit/delete controls and a reply; avoid deleting other users’ content.
- [ ] **Unread and notifications:** With another channel/DM open, observe an incoming message and a mention; open the target to clear unread state. Confirm your own/open-channel messages do not create an unrelated alert.
- [ ] **Reconnect (optional):** If a normal transient disconnect occurs and it is safe, confirm the client returns online and loads current history. Do not run a soak or deliberately stress the account.

## Record for a user-run manual check

- Date/version:
- Account/server used (do not record tokens):
- Items attempted:
- Pass/fail and brief notes:
- Rate limits, permission failures, or unexpected duplicate actions:
- Follow-up needed:
