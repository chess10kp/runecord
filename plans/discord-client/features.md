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
| 28 | Server folders | done (mock-verified): the account's folder layout from READY and settings updates orders the server rail; folders open and close, and stay that way |
| 29 | Slash commands | done (mock-verified): `/` lists application commands from the server or DM index and the account's installed apps (subcommands as their own entries), plus `/me`, `/shrug`, `/spoiler`, `/tableflip`, `/unflip`; arguments are typed as `name:value`, with suggestions for choices, booleans, users, channels, roles, attachments and bot autocomplete; "used /command" headers, private replies (dismissable) and "thinking" replies. commands you may not run are left out, user options find members who aren't loaded, and apps' commands on people and messages are in their menus |
| 30 | GIF search | done (mock-verified): `/gif <search>` shows up to 12 results from Discord's undocumented `/gifs/search` above the message box after a short typing pause; click one, or pick with arrows or Tab and press Enter, to post its link (attached files stay in the box). `/gif` without a search opens the picker on favourites. Previews load straight from the GIF provider (Klipy, Tenor or Giphy hosts), without credentials, so it sees this machine's address. The GIF button adds trending GIFs and favourites |
| 31 | Hover message toolbar | done (mock-verified, including real pointer input in a virtual X server): a floating bar at the message's top-right, on hover or keyboard selection, with add reaction, reply, edit, pin, copy text, copy link, mark unread and delete (press twice); it stays inside the list when the top of a long message is scrolled away, and read-only channels keep copy, link and unread. |
| 32 | Voice, screen sharing (#15, camera video is still missing) | done: server and DM voice with E2EE, Go Live and watching streams |
| 33 | Reading: system messages, stickers, forwards, polls, all of Discord's Markdown, in-app links, scrollback, media viewer, voice messages (#19-#23, #31, #32, #34, #35) | done (mock-verified): Lottie stickers draw their first frame; spoilers are covered, not blurred |
| 34 | Writing: drafts per channel, autocomplete, full emoji, sticker and GIF pickers, silent messages, file descriptions (#25, #26, #28-#30) | done (mock-verified) |
| 35 | App components: buttons, menus, layouts, forms (#24) | done (mock-verified): forms that ask for a file say so and can't be sent |
| 36 | Search filters, reaction details, reports (#36-#38) | done (mock-verified) |
| 37 | Read state across sessions, mention badges, account notification settings, tray (#39-#43) | done (mock-verified; closing to the tray, alerts while closed and reopening checked in a virtual X server) |
| 38 | Status, presence, friends, blocking, group DMs, profiles, server identity (#44-#49) | done (mock-verified) |
| 39 | Joining, making, leaving and arranging servers, live updates, channel access, following and publishing (#50-#53, #56) | done (mock-verified) |
| 40 | Threads, forum tags and gallery, scheduled events (#54, #55, #57) | done (mock-verified) |
| 41 | Moderation and server settings (#58, #59) | done (mock-verified) |
| 42 | Login by QR code, backup code and security key (#60) | QR and backup codes done (mock-verified); security keys are written but no key has been tried |
| 43 | Several accounts, account and privacy settings (#61, #62) | done (mock-verified) |
| 44 | Interface languages (#63) | done: English and Spanish; `lang/*.tsv` holds one translation per line |

Nothing here has been checked against real Discord by the agent; the live-account checklist (#13) is the user's. Undocumented routes in use: `/gifs/*`, `settings-proto`, DM search, `/sticker-packs`, `/reporting/*` and the remote-auth gateway.
