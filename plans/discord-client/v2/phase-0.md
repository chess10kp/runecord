# Phase 0 — existing client baseline

[Rewrite plan](plan.md) · [Behavior inventory, items 0–44](../features.md) · [Instruction baseline](../../../benches/view_instructions.baseline)

## First observations — 2026-12-30

Linux x86-64, installed `runecord-bin 0.5.6-1`, same running process at both observations. No controlled user interaction or lifecycle transition. The second observation is the last of 11 samples one second apart.

| MiB | Earlier snapshot | Later snapshot |
|---|---:|---:|
| RSS | 206.6 | 105.6 |
| PSS | 184.7 | 84.1 |
| Resident anonymous | 110.1 | 28.4 |
| Swap | 0 | 80.1 |
| DRM resident | 92.0 | 0 |

The earlier RSS high-water mark was 271.3 MiB. Anonymous resident memory plus swap changed little. A drop in RSS alone does not establish that the application freed those allocations. The 10-second sample is not a leak test. Track swap alongside PSS during the controlled cycles below.

All seven synthetic scenes exported nonempty JSON trees on Linux x86-64, headless Rune, development build of 0.5.7 with local directory and palette changes. Default scene dimensions and scale, isolated configuration. Raw `trees/` and `scenes.csv` are in Instabox job `4647fa7de3034025` under `src/`. These are reference captures, not release speed targets.

| Scene | Layout nodes | Tree bytes |
|---|---:|---:|
| login-token | 15 | 13,164 |
| main | 257 | 221,701 |
| unread | 257 | 221,702 |
| switcher | 323 | 293,335 |
| gif | 221 | 182,398 |
| bench | 606 | 489,935 |
| bench-dms | 630 | 520,998 |

## Reference behavior

Preserve observable behavior, not internal state or known bugs. The inventory records mock coverage, not proof of live parity. Track [mention insertion #91](https://github.com/chess10kp/runecord/issues/91) and [scrolling #92](https://github.com/chess10kp/runecord/issues/92) as defects rather than golden behavior.

| Area | Reference | What to preserve |
|---|---|---|
| Account | `login-token`, `login-mfa`, `login-offline`, `settings` | Authentication choices, recovery, local preferences and account isolation |
| Reading | `main`, `unread`, `quote`, `code`, `narrow` | Message order, divider, Markdown, wrapping, anchor and compact navigation |
| Navigation | `switcher`, `palette`, `search`, `friends`, `profile` | Ranking, selected destination, history, DM identity and permissions |
| Writing | `upload`, `upload-limit`, `emoji`, `hover-actions` | Drafts, selection, completion, attachments and keyboard actions |
| Media and calls | `gif`, `embed`, `voice`, `voice-dm`, `voice-error` | Fallbacks, visibility, call state and error recovery; snapshots do not test devices |
| Account scale | `bench`, `bench-dms` | 2,000 messages and 300 members; 400 DMs with 200 messages open |

Scene registry: `src/app.rs`, `spec()`. Cover remaining behavior with existing reducer, mock gateway and desktop interaction tests, particularly live changes, administration, notification delivery, tray restore and reconnect. Keep live credentials and private message content out of fixtures and reports.

## Reproduce

Run from the repository root on Linux. `scripts/baseline.py` uses the Python standard library. Keep raw samples and synthetic UI trees outside the checkout. Label each run with revision, compiler profile, renderer, platform, display size and scale. Do not compare debug builds to release builds.

```sh
# Read only process counters; use the PID of the client under observation.
python3 scripts/baseline.py sample PID --count 61 --interval 5 > memory.csv

# Use a tooling-enabled binary built on the designated build VM.
# cargo build --locked --release --features bench
python3 scripts/baseline.py scenes /path/to/runecord /tmp/runecord-scenes
```

Scene runs use separate processes and empty homes. Tree export includes startup and serialization; it is NOT input latency or a scrolling benchmark. Keep the existing `cargo bench --features bench --bench view_instructions` gate separate: it measures selected functions, not end-to-end frames. Its checked-in view counts are 10,484,675 instructions for `bench` and 4,291,805 for `bench-dms`.

## Remaining experiments

- [ ] Establish empty Rune, login, post-READY, server and active chat costs separately. Compare CPU-only and hardware rendering on the same host, release build, window and scale. Check which renderer actually ran after startup.
- [ ] Replay Ctrl+K, typing, cached channel switching, steady scrolling and older-page crossings separately. Capture input-to-present and frame CPU p50/p95/p99, dropped frames, allocation counts and instructions. Separate cold and warm trials.
- [ ] Replay a fixed loop through 20 channels, return to the original anchor and settle for 30 seconds. Do three warmups then ten measured cycles in the same process. Repeat with text only, then fixed media, then minimize/restore. Record per-cycle settled PSS, anonymous memory, private dirty pages and per-client GPU residency. Do not sum GPU counters with RSS. Compare retained bytes, live allocations and cache occupancy before attributing growth to a leak.
- [ ] Build seeded, offline account fixtures below. Generate paged history on demand. Hold the visible rows constant while varying unrelated account size, then vary one dimension at a time.
- [ ] Calibrate thresholds and verify repeatability before gating CI. Preserve raw results separately from the summaries.

| Fixture | Guilds | Channels | DMs | Users | Available messages |
|---|---:|---:|---:|---:|---:|
| Small | 3 | 100 | 20 | 100 | 500 |
| Typical | 50 | 2,500 | 300 | 5,000 | 50,000 |
| Stress | 200 | 20,000 | 2,000 | 50,000 | 1,000,000 |
