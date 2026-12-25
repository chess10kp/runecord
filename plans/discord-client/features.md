# Remaining Discord features

Status of the text-chat feature set. Each item ships as its own commit with tests (mock-verified; not yet exercised on real Discord).

| # | Feature | Status |
|---|---------|--------|
| 0 | Token file fallback when the keyring is unavailable | done |
| 1 | Live edit/delete (MESSAGE_UPDATE, MESSAGE_DELETE), edited marker, edit/delete own messages | done |
| 2 | Replies (referenced message preview, reply action) | done |
| 3 | Reactions (show, toggle, live updates; custom emoji as images) | done |
| 4 | Typing indicators (TYPING_START shown with expiry, our typing announced every 8 s) | done |
| 5 | Embeds (provider/author, title link, markdown description, fields, footer, proxied image/thumbnail) | done: link previews are applied from the live unfurl (`MESSAGE_UPDATE`); bare image/GIF/video/audio links draw without a card; video and audio play in place (GStreamer at runtime, else a browser link), GIF links loop while on screen |
| 6 | Channel categories in the sidebar, collapsible, voice channels shown disabled | done |
| 7 | Date separators and 7-minute message grouping | done |
| 8 | Custom emoji images | done: static/animated inline tokens render cached CDN images with text fallback; reactions use the correct image format |
| 9 | Channel topic in the header | done |
| 10 | Friends list, live relationship updates, one-to-one/group DM creation, and incoming friend-request accept/decline (#5) | done (mock-verified; accept handles an empty 204, duplicate actions are suppressed, DM lookup requires type 1, group recipients are unique and capped at nine plus the current user) |
| 11 | User profiles from friends, members, and message authors (#6) | done (mock-verified; requests the selected guild context, resolves role IDs to names when available, and bounds profile details with scrolling) |
| 12 | Guild and DM message search (#3) | done (mock-verified; explicit guild-wide searches and per-open-DM searches, results jump to nearby history) |
| 13 | Pinned messages (#4) | done (mock-verified; current `/messages/pins` routes with cursor pagination, stateful pin/unpin actions and gateway refresh; Discord enforces permissions and errors surface) |
| 14 | Notifications (issue #7): desktop/in-app alerts, mention/DM-priority unread badges, local controls, and searchable mute/unmute-all-server palette actions (#16) | done (mock/headless verified) |
| 15 | File upload (composer attach, multipart send, previews, size limits) | done |
| 16 | #8 Real unread state seeded from READY, advanced by messages and acknowledged after history loads | done |
| 17 | Unicode emoji reaction verification and picker | done: mock-verified unicode add/remove and targeted searchable picker for unicode, guild custom emoji, and DM-visible custom emoji |
| 18 | Hover-only message actions | done: reply/edit/delete reveal on hover or keyboard focus; reserved action space; delete confirmation retained |
| 19 | Narrow message column / Rune layout | done: message width capped, code/prose wrap anywhere, navigation compacts and members hide below breakpoint |
| 20 | Syntax highlighting in fenced code | done: Rust, Python, JavaScript/TypeScript and JSON token colors; unknown and oversized blocks stay plain |
| 21 | Threads and forum channels | done (mock-verified): active forum posts, read-only thread history, and live thread lifecycle updates |
| 22 | Animated GIF attachments and embed images | done: GIF-preserving media proxy URLs, Rune animation playback with a 300-frame/size budget, and first-frame fallback |
| 23 | Live DM channel updates and activity sorting | done (mock-verified): DM/group-DM create/delete events update the sidebar; newer messages advance and sort the channel by activity |
| 24 | Archived threads, replies, and forum-post creation | done (mock-verified): public archives from forum/text channels, replies in active unlocked threads, text-only forum posts, and starter-author precedence |
| 25 | Mock/headless verification and manual checklist (#13) | done: 107 tests passed, 2 live tests ignored; 35 prior scenes plus mute-all and quote scenes rendered; optional user-run checklist documented, no real Discord contact |
| 26 | Auto-growing message composer (#17) | done (headless verified: expands for wrapped, multiline and pasted drafts up to 8 lines plus padding; scrolls past cap; caret, Shift+Enter, send and attachment controls covered) |
| 27 | Markdown blockquotes (#18) | done (parser and headless render coverage: line-start `> ` / lone `>` markers, adjacent-line grouping, inline formatting and code spans; ordinary comparisons stay plain; indented/nested/`>>>` quote forms are not supported) |
| 28 | Server folders | done (mock-verified): the account's folder layout from READY and settings updates orders the server rail; folders open and close (session only) |
| 29 | Slash commands | done (mock-verified): `/` lists application commands from the server or DM index and the account's installed apps (subcommands as their own entries), plus `/me`, `/shrug`, `/spoiler`, `/tableflip`, `/unflip`; arguments are typed as `name:value`, with suggestions for choices, booleans, users, channels, roles, attachments and bot autocomplete; "used /command" headers, private replies (dismissable) and "thinking" replies. Not supported: reply buttons and menus (components), forms (modals); the list is not filtered by your permissions (Discord refuses what you may not run); user options suggest only already-loaded members (IDs and mentions work) |
| 30 | GIF search | done (mock-verified): `/gif <search>` shows up to 12 results from Discord's undocumented `/gifs/search` above the message box after a short typing pause; click one, or pick with arrows or Tab and press Enter, to post its link (attached files stay in the box). Previews load straight from the GIF provider (Klipy, Tenor or Giphy hosts), without credentials, so it sees this machine's address. No trending list, favourites or GIF button |
| 31 | Hover message toolbar | done (mock-verified, including real pointer input in a virtual X server): a floating bar at the message's top-right, on hover or keyboard selection, with add reaction, reply, edit, pin, copy text, copy link, mark unread and delete (press twice); it stays inside the list when the top of a long message is scrolled away, and read-only channels keep copy, link and unread. Deleting others' messages is not offered (moderation is out of scope) |

Offline verification is complete. The optional live-account checklist is documented for the user and was not run by the agent. DM search is limited to the currently open conversation; private archived-thread browsing, moderation, voice and video remain out of scope (voice needs voice gateway, UDP, Opus, E2EE).
