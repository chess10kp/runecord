# Scope: File upload (#1): composer attach, multipart POST, previews, size limits

## Goal
Let users select files in the composer, review/remove attachments, enforce upload limits, and send files with optional message text.

## Discord API/gateway
- `POST /channels/{channel_id}/messages` with `multipart/form-data`: `payload_json` (content, nonce, reply reference) plus `files[n]` parts. Do not set JSON `Content-Type` for this request.
- No new gateway event is required: `MESSAGE_CREATE` and the REST response include message attachments; reuse the existing message merge/render path.

## Model/state/worker changes by file
- `src/model.rs`: likely no change; `Message.attachments` and attachment metadata already exist. Consider adding `size` and dimensions metadata if needed for display/validation.
- `src/app.rs`: track selected files and upload status/error; add/remove attachments and validate total/per-file size before dispatch. Update send eligibility and clear composer files only on successful send.
- `src/worker.rs`: add upload command carrying channel, content, files, nonce, and reply reference; report success/failure through existing `Sent`/`SendFailed` or dedicated upload events. Keep file I/O and request work off the UI thread.
- `src/api.rs`: add multipart upload method, preserving nonce/reply payload and normal auth, timeout, HTTP error handling. Avoid retrying non-idempotent uploads unless Discord’s nonce behavior is verified.
- `src/gateway.rs`: no change expected.

## UI changes
Add an attach action and file picker to the composer, render selected-file chips/previews with remove controls, show size-limit and upload errors, and keep send enabled for attachment-only messages. Reuse existing attachment image rendering for sent messages; provide filename/link fallback for non-images.

## Test plan
- **Mock API tests:** inspect multipart field names, payload JSON, authorization, filenames/MIME types, attachment-only and reply sends; cover success decoding, HTTP errors, and size rejection without sending.
- **Headless scenes:** composer with no files, image and non-image previews, remove-file interaction, over-limit state/error, attachment-only send availability, and sent message attachment rendering.
- Worker/state tests: successful upload clears pending files and failed upload preserves them for retry.

## Risks
- Discord upload limits vary by account/server and can change. Avoid hardcoding one presumed universal maximum; use a conservative configurable client cap and clearly report Discord-side rejection.
- Buffering large files can consume substantial memory; bound sizes and avoid unnecessary copies.
- **Account safety/ToS:** this is a user-token client, and Discord generally restricts automating normal user accounts/self-bots. Uploading through undocumented or client-internal endpoints may risk account action and may violate Discord terms. Make the risk explicit; do not imply official API support.

## Effort and ordered steps
**M**
1. Define pending-file state, limits, and upload command/event behavior.
2. Implement and mock-test multipart REST upload.
3. Wire worker and composer selection/removal/error/success lifecycle.
4. Add scene coverage for previews, limits, and rendering; verify end-to-end state behavior.
