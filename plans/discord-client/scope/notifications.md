# Scope: Notifications (#7)

## Goal
Notify the user about relevant incoming messages while the channel is not open, with clear unread state and optional desktop alerts. Avoid notifying for their own messages; make mention/DM priority and user controls explicit.

## Discord API/gateway endpoints and events involved
- No new REST endpoint is needed for live notifications; `MESSAGE_CREATE` is already handled.
- Gateway `MESSAGE_CREATE` supplies author, channel, mentions, and message content. Existing gateway identify/dispatch handling should be checked to ensure required intents/events are available; avoid adding privileged intents without need.
- Optional notification preferences could be local configuration only; no Discord API calls required.

## Model/state/worker changes by file
- `src/model.rs`: likely reuse `Message` and `mentions`; add a notification-preference model only if preferences are persisted.
- `src/gateway.rs`: likely no new dispatch event. Verify message delivery across reconnect/resume and avoid duplicate alerts.
- `src/worker.rs`: likely no change unless notification delivery is deliberately routed through the worker; keep OS/UI notification side effects out of gateway parsing.
- `src/app.rs`: extend `State` and `MESSAGE_CREATE` reduction to classify incoming messages (DM, mention, ordinary unread), suppress own/open-channel alerts, and track any deduplication or notification preference state. Current `unread` is channel-level only.

## UI changes
- Preserve current unread indicators in the rail/sidebar; distinguish mention/DM urgency if desired.
- Add notification controls (e.g. enabled, mentions-only) in Settings if preferences are in scope.
- If desktop notifications are supported by Rune/platform APIs, present a concise author/channel/message preview and make activation navigate to the channel. Otherwise scope this feature to in-app unread badges and mention indicators.

## Test plan (mock tests + headless scenes)
- Reducer tests: incoming other-user message in a closed channel marks unread; own/open-channel messages do not; mention/DM classification; duplicate/replayed message does not duplicate an alert; opening channel clears unread.
- Gateway fixture test: decode `MESSAGE_CREATE` including `mentions` and verify event mapping.
- Headless scenes: unread channel, unread DM, mention-priority state, and Settings preference state (if added). Confirm no live login/network access.

## Risks
- **Account safety/ToS:** this is a user-token client, not an official bot integration. Automating user-account behavior or mimicking the official client may violate Discord terms and risks account restrictions. Keep notifications passive, avoid token exposure, and do not claim official support.
- Desktop notification APIs/permissions may vary by platform and Rune support; avoid blocking the event reducer on OS calls.
- Reconnect/resume can replay or duplicate messages; dedupe before triggering external alerts.
- Mention matching and notification noise need careful policy; `mentions` is available, but “everyone”/role mention semantics may need additional fields.

## Effort
**M** for in-app unread/mention prioritization; **L** if cross-platform desktop notifications and persisted preferences are required.

## Ordered steps
1. Decide whether #7 means in-app unread/mention indicators only or OS desktop notifications too.
2. Define notification rules and preference scope; inspect Rune/platform notification support.
3. Add classification/state and message deduplication in `app.rs` (and model/config only if needed).
4. Add event/reducer and gateway fixture tests.
5. Add UI indicators/preferences and headless scenes; verify no network/login in scene mode.
