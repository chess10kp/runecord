# Voice and screen share (#15)

**Status:** implemented in `feat/voice-video`, rebased onto 0.3.1. Verified live on Linux/Wayland on 2026-12-24: guild voice both ways with end-to-end encryption, including a third person joining, and Wayland screen capture streamed to a viewer. Not verified live: watching someone else's stream (a first attempt showed no picture; the viewer now requests a keyframe), stream previews, DM/group calls, stage channels, X11 capture.

## Scope

- Guild and stage voice: join, move, leave, mute, deafen, participants, microphone capture and speaker playback.
- Existing DM/group-DM calls: join and leave. No call ringing; Concord does not implement it.
- DAVE end-to-end voice encryption, Opus, Discord RTP encryption, reconnect and resource cleanup.
- Screen-share watch and video broadcast on Linux. No system-audio capture or camera/video-call capture.
- Stream previews: upload a thumbnail of our own share every minute and show others' under each live participant.
- Keyboard shortcuts for mute, deafen, DM call, disconnect, screen share and watching (`Ctrl+/` lists them).
- No real Discord credentials in tests.

## Implementation

1. Extend the existing main Gateway worker with voice-state/server dispatches and opcode-4 requests. Pair the local voice state with server credentials before starting a voice session; replace/cancel sessions on channel changes and disconnect.
2. Adapt Concord's voice gateway, UDP discovery, RTP, DAVE, Opus and Linux audio-device paths. Keep media I/O off the UI thread and gate transmit/playback from mute/deafen state.
3. Add stream create/update/server/delete dispatches and gateway ops 18/19/20. Pair stream server details with the active voice state, then connect to the per-stream voice gateway for watch/broadcast.
4. Add Linux screen capture using the desktop portal/PipeWire on Wayland and X11 capture where available, GStreamer H.264 encoding and RTP packetization. `gst-launch-1.0` with the PipeWire/X11 and H.264 plugins is required to broadcast; `mpv` is required to watch. Expose join/leave, mute/deafen, watch and broadcast controls in Rune.
5. Preserve upstream attribution and list adapted Concord modules in `THIRD_PARTY_NOTICES.txt`.

## Licensing and account risk

Concord 2.8.0 (`79cc3c4`, <https://github.com/chojs23/concord>) is GPL-3.0-only. Any copied or adapted Concord implementation requires preserving attribution and using GPL-3.0-only metadata for the combined work.

Discord warns that user-token automation may result in suspension or termination. Voice adds more undocumented user-account protocol surface. Use an account you can afford to lose; bot/OAuth support requires a different authentication path.

## Verification

- Deterministic unit tests for pairing, protocol payloads, RTP/DAVE/Opus and cleanup/reconnect.
- Build and focused tests for voice/gateway/worker code; render and inspect voice and private-call headless scenes.
- DM calls, stream watching and stage channels still need a live check before they are described as working.

## Known gaps

- A reconnect of the main Gateway ends the call locally; rejoin from the sidebar.
