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

To release, run `scripts/release.sh VERSION [NOTES.md]`. It tests, builds, tags, publishes on GitHub
and updates the AUR packages in `packaging/aur`. If it stops partway, run it again.
