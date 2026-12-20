# runecord plan

## Brief
1. **What:** A native desktop Discord client in Rust. It uses the anomalyco **Rune** GPU UI framework for the interface and logs in with a user account.
2. **Why:** A fast, lightweight, GPU-rendered alternative to the Electron client. It also serves as a real-world test of Rune.
3. **Before / after:** The repo is an empty `cargo init` binary. After this plan it is a window that logs in, lists guilds and channels, and shows and sends messages live.
4. **Decisions:** See Open decisions.
5. **Acceptance:** See Acceptance criteria.

## Implementation status (2026-12-20)
Steps 1-6 are implemented in `src/`. Tests: `cargo test` (mock Discord REST + gateway); UI: `cargo run -- --scene main --snap out.png`.
- Done: A (headless render), B (token login, keyring, `DISCORD_TOKEN` override), C (heartbeat, resume verified against a mock after a dropped connection), D, E, F.
- Not yet verified against real Discord: no token was available. Guilds, channels and history use REST (`/users/@me/guilds`, `/guilds/{id}/channels`, `/channels/{id}/messages`), so the user-account READY payload is not parsed.
- Headers now match endcord's desktop profile (`src/client.rs`): Electron User-Agent, `X-Super-Properties`, `Priority`/`Sec-Fetch-*`, and a gateway identify with `capabilities: 30717`, `client_state`, and `compress=zlib-stream`. Not yet re-verified on real Discord (the earlier token was revoked). Endcord's permessage-deflate and `/api/v9/gateway` discovery are not mirrored.
- H (email + TOTP/SMS login, captcha falls back to token paste) is implemented and tested against the mock. Remaining: G (30 minute soak) and real-Discord verification.

## Current state
- `cargo init` binary `runecord` only. No dependencies yet.
- Rune is pre-release. The details come from secondary sources and need checking against the repo (`examples/hello`, `crates/rune/README.md`).

## Acceptance criteria
1. A: a Rune window opens on Linux and renders an element tree.
2. B: login works with a token, and the token is stored in the OS keyring.
3. C: the Gateway connection stays alive (heartbeat, resume, reconnect).
4. D: the guild and channel sidebar is populated from READY.
5. E: the selected channel's message history loads (REST) and new messages appear live.
6. F: the user can send a message.
7. G: the client works with no panics across a 30 minute idle/reconnect test.
8. H (optional, later): email/password login works with TOTP/SMS MFA, and a captcha response falls back to token paste.

## Scope / non-goals
- In scope: text channels and DMs, with plain text and basic markdown.
- Non-goals for v1: voice and video, threads, forum channels, embeds beyond images, and macOS, Windows and web builds.
- Risk: user-account automation violates Discord's ToS and can get the account banned. Use a throwaway account for testing.

## Architecture
- `gateway`: tokio and tokio-tungstenite WebSocket with zlib-stream, plus session state and resume.
- `api`: reqwest REST client with rate-limit buckets.
- `model`: serde types for the subset of Discord objects we use.
- `store`: normalized in-memory cache (guilds, channels, messages) fed by gateway events through a channel into the UI.
- `ui`: Rune views (sidebar, channel list, message list, composer). It renders from store snapshots.
- `auth`: login and keyring storage.

## Open decisions
- How the Rune event loop and tokio runtime interoperate. This is likely a background runtime plus a channel into the UI, but it depends on Rune's API.
- ~~How a user token is obtained~~ Decided: paste a token for v1 and store it in the OS keyring. This follows endcord. Email/password login with MFA is deferred to step 8, and there is no QR login, because those flows can trigger a CAPTCHA.
- Whether to reuse twilight-model and twilight-gateway or write our own types. Reusing is faster, but user-account payloads differ from the bot ones.

## Steps
1. Spike: add Rune and render hello-world (A).
2. Add `model`, `api` and `auth`, with token validation via `/users/@me` (B).
3. Add `gateway` with heartbeat, identify, resume and reconnect (C).
4. Add `store`, then the sidebar UI (D).
5. Add the message list, history fetch and live updates (E).
6. Add the composer and send (F).
7. Soak test, then fix rate-limit and reconnect bugs (G).
8. Later (optional): email/password login with TOTP and SMS MFA, following concord's `password_auth.rs`. It uses `POST /api/v9/auth/login`, then `/auth/mfa/{totp,sms}`, with web-client headers. If Discord returns a captcha, fall back to token paste (H).

## Verification
| Criterion | Check |
|---|---|
| A | Run the app. Render a PNG and inspect the element tree. |
| B | Integration test against `/users/@me`. Restart the app and confirm it restores the session. |
| C | Unit tests with a mock gateway. Drop the network and confirm it resumes. |
| D, E, F | Manual run against a throwaway account and server. Unit tests for the store reducers. |
| G | 30 minute run with a log scan for panics. |
| H | Manual login with a throwaway account, with and without MFA. Unit tests for response parsing, including the captcha case. |

## Rollback
Everything lives in a new crate. Revert the commits if needed.
