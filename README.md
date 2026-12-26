# runecord

Unofficial personal Discord client using user tokens. Discord does not officially support user-token
clients; automating a normal user account may violate its Terms of Service and can lead to account
restriction or termination. Use at your own risk. This project is not affiliated with or endorsed
by Discord.

Building needs the libudev headers (`libudev-dev` on Debian and Ubuntu), for security keys.

The interface follows the system language or the one chosen in Settings. To add a language, copy
`lang/es.tsv` (English, a tab, the translation) and list it in `src/i18n.rs`.

To release, run `scripts/release.sh VERSION [NOTES.md]`. It tests, builds, tags, publishes on GitHub
and updates the AUR packages in `packaging/aur`. If it stops partway, run it again.
