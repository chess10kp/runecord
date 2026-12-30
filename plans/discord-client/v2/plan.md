# Runecord v2

Status: [Phase 0 — characterize the existing client](phase-0.md). No cutover yet.

Keep the existing client usable while building a replacement beside it. Preserve the protocol, authentication, codecs, Markdown parser, Rune tooling and behavioral tests where they earn their keep. Replace shared mutable application state, event coordination, retention policy and view preparation. Do not change toolkits before measuring the renderer.

## Contracts

Rendering cost follows the viewport, not account size. Updates follow the change, not the size of the session. Every retained resource has an owner, a budget and a release condition. Every derived value has an owner responsible for freshness. A performance regression is a correctness regression.

Provisional targets, not measurements. Calibrate on a named reference machine with release builds before making them gates. Report process PSS and GPU allocations separately.

| Scenario | Target |
|---|---:|
| Cold start to usable UI | <300 ms |
| Idle CPU (one core) | <0.1% |
| Minimized / active text chat / large account PSS | <30 / 60 / 100 MiB |
| Open Ctrl+K / cached channel switch, input to visible frame | <16 ms each |
| Scroll frame CPU, p95 | <4 ms |
| Composer keystroke processing | <2 ms |
| Repeated identical workloads | Stable plateau after warmup |

## Ownership and seams

Start with a Rust workspace. `desktop` depends on `core` and `runtime`; `runtime` depends on `discord` and `core`; `discord` depends on `core`. `test-support` supplies deterministic inputs to the same interfaces. Keep domain modules inside `core`, not one crate per feature.

- **Core** owns `Session` on one thread. No Rune, Tokio, filesystem, HTTP or platform dependencies. `apply(event)` and `dispatch(action)` return changes and effects. Session coordinates cross-domain operations; private modules own the behavior. No feature receives unrestricted mutable app state.
- **Discord** translates wire payloads to typed events. Convert snowflakes to distinct `u64` ID types here. Preserve non-snowflake identifiers explicitly.
- **Runtime** executes effects: network, persistence, image decoding, audio and video. Bound queues, coalesce obsolete demand and discard late results from old accounts or requests. No UI decisions.
- **Desktop** composes Session, Runtime and Workspace. Workspace owns navigation, draft editing, focus, overlays and preferences. Rune renders prepared rows, reports viewport changes and sends actions. It owns platform handles, not Discord truth.

| Deep module | Interface for callers | Hidden implementation and invariants |
|---|---|---|
| Directory | Channel/user by ID, ordered visible channels, permissions | Indexed entities, category membership, role and parent changes, permission expiry; no account scan per lookup |
| Timeline | Open conversation, logical rows, message lookup, page demand | Sliding history, deduplication, adjacent grouping, separators, blocked runs, edits, deletions and stable scroll anchors |
| Unread | Channel, guild and account badges | Read markers, manual unread, thread totals, mute and visibility changes; update affected aggregates only |
| Search | Recent destinations and ranked local matches | Compact index of IDs, bounded top results; empty query never traverses account. Remote message search stays separate |
| Media | Visible demand, status and activity mode | Deduplication, priority, cancellation, disk policy, bytes retained across decoded frames and desktop handles |
| Voice | Join, leave, participants and stream demand | Call lifecycle, reconnect state and effect ordering; device and codec work stays in runtime |

Use maps for identity, ordered IDs for display, sets for membership and bounded windows for history. Store shared entities once, preserving historical message snapshots where required. No public backing collections or mutable dereference escape hatches. Test observable behavior through the interface. Avoid speculative traits, a global reactive framework, ECS or universal cache.

## Updating and rendering

A background message advances the affected read state and rail badge, not the active timeline. An avatar completion changes only interested rows, not search. A rename changes the directory and matching search records regardless of event source. Batch changes before requesting presentation work. Never depend on every event handler remembering to clear unrelated caches.

Maintain compact logical rows incrementally. Prepare Markdown, text and media near the viewport; instantiate only visible widgets plus overscan. Preserve the anchor while paging in either direction. Views do not sort collections, traverse unrelated servers, initiate downloads or evict resources.

## Initial resource limits

| Resource | Starting policy |
|---|---|
| Active timeline | 500 messages, up to 1,000 during scrollback; page both ways |
| Recent conversations | 8 inactive tails of 30 messages |
| Decoded avatars / attachment previews / emoji and icons | 4 / 12 / 4 MiB |
| Prepared rich text | 4 MiB |
| Image downloads / decodes | 4 / 2 concurrent |

Count actual bytes, including animation frames and in-flight reservations. Downsample or defer oversized resources. Do not treat item counts as byte budgets. Keep directory and unread metadata for the session, content for the conversation, prepared assets for the viewport and temporary geometry for the frame.

Active: render on demand, animate visible media only. Obscured: pause animations and reduce downloads. Minimized: stop rendering, suspend visual downloads, compact tails and release reclaimable assets. Keep gateway and ongoing voice alive. On restore, reconcile missed changes before showing stale content. Schedule the next required wakeup rather than polling.

## Milestones and exit criteria

0. **Characterize.** Inventory behavior, capture scenes, establish synthetic accounts, compare renderers, measure interactions and investigate retention. Exit when representative workloads replay without Discord and major costs can be attributed.
1. **Foundation.** Establish workspace, IDs, events, effects, fixtures and measurement harness. A headless session processes deterministic events without Rune or network access.
2. **Directory and navigation.** Guilds, channels, DMs, permissions, unread, rail, sidebar, history and Ctrl+K. Stress-account navigation meets calibrated gates.
3. **Text chat.** Login, restoration, send/receive, editing, deleting, reactions, replies, mentions, Markdown, drafts and bidirectional virtual scrolling. A usable daily text client passes scaling checks before wider migration.
4. **Media and lifecycle.** Byte budgets, image and animation demand, viewer, cancellation, sleep and restore. Repeated media-heavy sessions reach a plateau.
5. **Parity.** Cover the [feature inventory](../features.md), including calls and streaming, notifications, people, forums, commands, administration, multi-account, localization, accessibility and shortcuts. Require behavioral and performance checks per feature.
6. **Cutover.** Verify settings and credential compatibility, compare release builds, run authorized live soaks, switch the executable, then remove the old implementation. No permanent dual architecture.

## Regression gates

Vary account size independently of viewport size. Track instructions and allocations for isolated operations, frame distributions and input latency for interactions, and PSS, private memory and GPU residency for long sessions. Require bounded browsing, no unrelated timeline or search rebuilds, no minimized rendering and correct restoration. Keep measured baselines versioned and explain intentional changes; never auto-accept a regression.