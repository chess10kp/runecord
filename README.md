# runecord

Unofficial personal Discord client using user tokens. Discord does not officially support user-token
clients; automating a normal user account may violate its Terms of Service and can lead to account
restriction or termination. Use at your own risk. This project is not affiliated with or endorsed
by Discord.

Building needs the libudev headers (`libudev-dev` on Debian and Ubuntu), for security keys.

The interface follows the system language or the one chosen in Settings: English, German, Spanish,
French or Brazilian Portuguese. No native speaker has read the translations through yet; please
report mistakes as issues. [lang/README.md](lang/README.md) has what each covers and how to add one.

Settings > Game overlay draws who is in your call and new messages in a corner of the game you play.
It is off by default, can be kept off single games, and never takes the keyboard or the mouse. In
streamer mode it hides names, pictures and messages. Linux has no way to leave it out of recordings
of the whole screen. It looks for running games by itself; only "Find running games" shows them on
your account. Where it works depends on the desktop:

- Wayland with layer-shell (KDE Plasma, Sway, Hyprland and others): also above fullscreen games.
- Wayland without layer-shell (GNOME): through XWayland, which has to be installed. Some fullscreen
  games may cover it.
- X11: above windowed and borderless games. One in exclusive fullscreen may cover it.
- Not inside gamescope (Steam's Game Mode), nor on Wayland with neither layer-shell nor XWayland.

With several screens the desktop picks one: the main one on X11, usually the one in use on Wayland.

## Reviewing how it looks

`scripts/visual.py` draws the views listed in `scripts/visual.json` before and after your change, and
writes `target/visual/index.html`. It needs Python, fontconfig and what building needs, but no
display, graphics driver or account. The first run downloads two fonts. Each run builds Runecord itself
anew, in the same target folder as `cargo build`, and keeps the dependencies.

    scripts/visual.py                          # against where the branch left the default one
    scripts/visual.py --base HEAD              # only what isn't committed yet
    scripts/visual.py --only 'chat*'           # some of the views
    scripts/visual.py --twice                  # this tree against itself; fails if anything differs

The page works offline. It shows views that changed with the difference marked, then added and removed
ones; click the pictures to see them at full size. Each view links the Discord article it was compared
with, and says what is different on purpose. All pictures are in `before/` and `after/` beside it.

On pull requests, the "Visual review" workflow attaches the same as an artifact. Views that look
different don't fail it. It fails if a view can't be drawn, if your change or its base doesn't build,
if the script's own tests fail, or if something it needs, like fontconfig or the fonts, is missing.

To add a view, write a scene in `src/app/scenes.rs` with made-up data, and add a line to
`scripts/visual.json` with its name, scene, size and reference. `scale`, `theme`, `system` (what the
"auto" theme follows), `density`, `compact_messages` and `language` are optional. A reference's `client`
is the Discord version its pictures show; it is empty where the article doesn't say.

A scene must look the same every time, so whatever is drawn takes the time from `crate::clock` and
nothing from this computer. What is sent to Discord keeps using the real time. `--twice` checks that
two drawings are the same.

## Releasing

To release, run `scripts/release.sh VERSION [NOTES.md]`. It tests, builds, tags, publishes on GitHub
and updates the AUR packages in `packaging/aur`. If it stops partway, run it again.
