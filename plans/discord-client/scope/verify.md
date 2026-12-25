# Verification and manual checklist (#13)

## Goal

Verify current Discord-client behavior using local mocks and offline Rune scenes, then provide a short checklist the user can run manually if they independently choose to use an authorized test account. This is not a live-Discord test plan for the agent and does not add product features.

## Safety and scope

- No real Discord token, account, or contact is used in this verification.
- User-token clients and private Discord endpoints may violate Discord’s terms or risk account restrictions. The manual section is optional and for the user only; perform it only if permitted, on an account/server/channel you control. Never share a token with the agent or put one in logs/screenshots.
- The only soak on a real account is the read-only `live_soak` below. Do not send floods, force reconnects, or repeat non-idempotent actions after an ambiguous response.
- Never start or kill `./target/debug/runecord`. Scene snapshots must use a separate copy of the binary and the `timeout 90 <copy> --scene NAME --snap out.png` form.

## Offline verification gate

Run from the repository with the target directory kept out of the default location:

```sh
CARGO_TARGET_DIR=/home/jac/repos/runecord/target CARGO_INCREMENTAL=0 cargo test
CARGO_TARGET_DIR=/home/jac/repos/runecord/target CARGO_INCREMENTAL=0 cargo clippy --all-targets
rustfmt --edition 2024 --check src/api.rs src/app.rs src/tests.rs src/worker.rs
git diff --check
```

The ignored tests `tests::live_smoke`, `tests::live_soak` and `tests::soak_survives_reconnect_chaos` are intentionally not part of this offline gate.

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
- [ ] **Typing, embeds, links and Ctrl+K:** See someone typing and have them see you; post a link and watch its preview arrive; open a message link in the app; jump to a channel with Ctrl+K.
- [ ] **Reading (#19-#23, #31, #32, #34, #35):** Stickers, forwards, polls, voice messages, the media viewer, and older history on scroll.
- [ ] **Writing (#25, #26, #28-#30):** Drafts survive switching channels; autocomplete, emoji, sticker and GIF pickers; a silent message.
- [ ] **Apps and search (#24, #36-#38):** A slash command, a button, a menu and a form; search filters. Do not send a test report.
- [ ] **Read state and tray (#39-#43):** Read a channel here and see it read in the official client, and the reverse; close to the tray and get an alert.
- [ ] **People and servers (#44-#53, #56):** Status and presence, a profile, a group DM; make, arrange and leave a test server.
- [ ] **Threads, forums and events (#54, #55, #57):** Create a thread, a tagged post and an event on the test server.
- [ ] **Moderation and server settings (#58, #59):** On the test server only, with a second account you own.
- [ ] **Login methods and accounts (#60-#62):** QR code, backup code, security key; switch between accounts.
- [ ] **Language (#63):** Switch to Spanish and back.
- [ ] **30-minute soak:** Run the read-only soak below, then leave the window open for 30 minutes with `RUNECORD_DEBUG=1`. Note each gateway close reason and confirm that messages still arrive afterwards.

### Read-only live checks

These log in and receive; they send no messages. Counts and errors are printed, never message content or the token. `read -rs` keeps the token out of the shell history.

```sh
read -rs DISCORD_TOKEN && export DISCORD_TOKEN
cargo test live_smoke -- --ignored --nocapture
RUNECORD_DEBUG=1 cargo test live_soak -- --ignored --nocapture 2>&1 | tee soak.log
unset DISCORD_TOKEN
```

`live_soak` lasts 30 minutes (`SOAK_SECS` changes it). It fails if the token is rejected or the gateway stays offline for two minutes. Lines such as `14:03:22 gateway disconnected: closed 4009: Session timed out.` are the close reasons to record.

## Record for a user-run manual check

- Date/version:
- Account/server used (do not record tokens):
- Items attempted:
- Pass/fail and brief notes:
- Rate limits, permission failures, or unexpected duplicate actions:
- Follow-up needed:
