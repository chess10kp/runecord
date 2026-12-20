# Remaining Discord features

Status of the text-chat feature set. Each item ships as its own commit with tests (mock-verified; not yet exercised on real Discord).

| # | Feature | Status |
|---|---------|--------|
| 0 | Token file fallback when the keyring is unavailable | done |
| 1 | Live edit/delete (MESSAGE_UPDATE, MESSAGE_DELETE), edited marker, edit/delete own messages | done |
| 2 | Replies (referenced message preview, reply action) | done |
| 3 | Reactions (show, toggle, live updates; custom emoji as images) | done |
| 4 | Typing indicators (TYPING_START shown with expiry, our typing announced every 8 s) | done |
| 5 | Embeds (provider/author, title link, markdown description, fields, footer, proxied image/thumbnail) | done |
| 6 | Channel categories in the sidebar, collapsible, voice channels shown disabled | done |
| 7 | Date separators and 7-minute message grouping | done |
| 8 | Custom emoji images | partial: images in reactions; inline `<:name:id>` in text shows as `:name:` |
| 9 | Channel topic in the header | done |
| 11 | Hover-only message actions | done: reply/edit/delete reveal on hover or keyboard focus; reserved action space; delete confirmation retained |
| 12 | Narrow message column / Rune layout | done: message width capped, code/prose wrap anywhere, navigation compacts and members hide below breakpoint |
| 14 | Syntax highlighting in fenced code | done: Rust, Python, JavaScript/TypeScript and JSON token colors; unknown and oversized blocks stay plain |

Later / out of scope for now: file upload, threads and forums, search, pins, friends and DM creation, profiles, notifications, voice and video (needs voice gateway, UDP, Opus, E2EE).
