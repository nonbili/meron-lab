<h1 align="center">Meron GNOME</h1>
<div align="center">
  <p>Meron, at home on GNOME</p>
  <img src="https://raw.githubusercontent.com/nonbili/meron/main/metadata/flatpak/jp.nonbili.meron.png" width="128" alt="Meron">
</div>

Meron GNOME is a native GNOME version of [Meron](https://github.com/nonbili/meron),
the email app with chat and kanban views. It is built with GTK 4 and libadwaita
on the same engine as Meron's other apps.

## Screenshots

| Chat view | Kanban board |
| --- | --- |
| ![Chat view](screenshots/chat-view.png) | ![Kanban board](screenshots/kanban-board.png) |

| Compose | Calendar |
| --- | --- |
| ![Compose](screenshots/compose.png) | ![Calendar](screenshots/calendar.png) |

| Contacts | Dark |
| --- | --- |
| ![Contacts](screenshots/contacts.png) | ![Dark](screenshots/dark.png) |

## Install

Download the AppImage or the tarball for x86_64 from
[GitHub Releases](https://github.com/nonbili/meron-lab/releases).

Both use your system's libraries: libadwaita 1.7 or newer, GTK 4 and
WebKitGTK 6.0. Debian 13, Fedora 42, Ubuntu 25.04 and later have them.
Ubuntu 24.04 is too old.

| System | Packages |
| --- | --- |
| Debian, Ubuntu | `libadwaita-1-0` `libwebkitgtk-6.0-4` |
| Fedora | `libadwaita` `webkitgtk6.0` |
| Arch | `libadwaita` `webkitgtk-6.0` |

Recording voice messages in chats also needs GStreamer's tools and its base
and good plugins: `gstreamer1.0-tools` `gstreamer1.0-plugins-good` on Debian
and Ubuntu, `gstreamer1-plugins-good` on Fedora, `gst-plugins-good` on Arch.
Without them there is no button to record.

**AppImage**: make it executable and run it.

```sh
chmod +x meron-gnome-linux-amd64.AppImage
./meron-gnome-linux-amd64.AppImage
```

**Tarball**: unpack it into `~/.local` to have Meron GNOME among your apps.

```sh
mkdir -p ~/.local
tar -xzf meron-gnome-linux-amd64.tar.gz -C ~/.local --strip-components=1
```

Either tells you of a new version, and installs it once you ask it to. "Check
for Updates" in the main menu looks for one at once, and Preferences has a
switch for looking in the background. Tools that update AppImages work too.

## Using it with Meron

If you have Meron from its AppImage or tarball, Meron GNOME opens the same
accounts and mail. Only one of the two can run at a time, and the second offers
to quit the first. To try Meron GNOME apart from your mail, give it a profile
of its own:

```sh
MERON_PROFILE=meron-gnome ./meron-gnome-linux-amd64.AppImage
```

## Features

- Unified inbox, kanban boards and chat view
- Tags, smart folders, and rules for arriving mail
- IMAP/SMTP email, with sign-in for Google and Microsoft, and RSS/Atom feeds
- Rich-text writing, drafts, and mail sent later
- Calendars, tasks and contacts, with CalDAV, CardDAV and Google
- Chats on Telegram, Signal and Matrix
- End-to-end OpenPGP encryption
- Sync of settings between devices
- Optional access for AI assistants over MCP, allowed per account
- Mail kept on a [Meron server](https://github.com/nonbili/meron/tree/main/server)
  instead of this computer: sign in under "Meron Servers" in the main menu

It has nearly everything Meron's desktop app has; see the
[full comparison](docs/features.md). Not there yet: languages other than
English.

With a server open, the app offers what the server does. Feeds, encryption,
sync between devices, CalDAV and CardDAV accounts, local folders and access for
AI assistants work only with this computer's mail. Accounts that sign in in the
browser, such as Google's, are added on the server's web page. The app shows
one of the two at a time: with a server open, this computer's own accounts raise
no notifications.

The tray icon shows where the desktop has a tray. GNOME needs an extension for
that, such as
[AppIndicator](https://extensions.gnome.org/extension/615/appindicator-support/),
which Ubuntu comes with.

## Feedback

Tell us what breaks or is missing in
[an issue](https://github.com/nonbili/meron-lab/issues). The log, under
Preferences, helps; look it over before sharing it.

## Development

See [CONTRIBUTING.md](CONTRIBUTING.md) for building, testing and releasing.
This repository also holds the [demo](demo/README.md) of Meron's web version
at https://demo.meron.im.

## License

Meron GNOME is licensed under the
[GNU Affero General Public License v3.0](LICENSE).

Copyright © 2026 Nonbili Inc.
