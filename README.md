<h1 align="center">Meron GNOME</h1>
<div align="center">
  <p>Messages that spark joy</p>
  <img src="https://raw.githubusercontent.com/nonbili/meron/main/metadata/flatpak/jp.nonbili.meron.png" width="128" alt="Meron">
</div>

Meron GNOME is a fast and secure email app with kanban boards and a chat-style view, and your Telegram, Signal and Matrix chats next to your mail. It is the native GNOME version of [Meron](https://github.com/nonbili/meron), which also runs on Windows, macOS, Android and iOS.

## Install

### Flatpak

For x86_64 and ARM, on any distribution with [Flatpak](https://flatpak.org/setup/):

```sh
flatpak install --user https://flatpak.meron.im/meron-gnome.flatpakref
```

It keeps accounts and mail of its own, apart from any other Meron on your computer. Updates come with those of your other Flatpaks.

### AppImage and tarball

Download them for x86_64 from GitHub.

[<img src="https://img.shields.io/badge/GitHub%20Releases-100000?style=for-the-badge&logo=github"
      alt="Get it on GitHub"
      height="50">](https://github.com/nonbili/meron-lab/releases/latest)

They need Debian 13, Fedora 42, Ubuntu 25.04 or later. If you already use Meron from its AppImage or tarball, Meron GNOME opens the same accounts and mail.

<details>
<summary>AppImage notes</summary>

Make it executable and run it. It then appears among your apps, and tells you
when there is a new version.

```sh
chmod +x meron-gnome-linux-amd64.AppImage
./meron-gnome-linux-amd64.AppImage
```

The AppImage and tarball use the system's libraries, so they need libadwaita
1.7 or newer and WebKitGTK 6.0 installed:

| System | Packages |
| --- | --- |
| Debian, Ubuntu | `libadwaita-1-0` `libwebkitgtk-6.0-4` |
| Fedora | `libadwaita` `webkitgtk6.0` |
| Arch | `libadwaita` `webkitgtk-6.0` |

</details>

See the [usage notes](docs/usage.md) for the tarball, voice messages, the tray icon, separate profiles and uninstalling.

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

## Features

- Unified inbox, kanban boards and chat-style mail
- Telegram, Signal and Matrix chats next to your mail
- Web pages as columns of a board
- Tags, smart folders, and rules for arriving mail
- IMAP/SMTP email, with sign-in for Google and Microsoft, and RSS/Atom feeds
- Rich-text composing, drafts and send later
- Built-in calendar, tasks and contacts, with CalDAV, CardDAV and Google
- End-to-end OpenPGP encryption
- Sync of settings between devices
- Optional MCP access for AI assistants, allowed per account
- Mail on a [Meron server](docs/usage.md#meron-servers) instead of this computer

See how it [compares](docs/features.md) with Meron's desktop and mobile apps.

## Development

See [CONTRIBUTING.md](CONTRIBUTING.md) for building, testing and releasing. Tell us what breaks or is missing in [an issue](https://github.com/nonbili/meron-lab/issues).

## License

Meron GNOME is licensed under the [GNU Affero General Public License v3.0](LICENSE).

Copyright © 2026 Nonbili Inc.
