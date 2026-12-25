# Meron Lab

Experimental frontends for [Meron](https://github.com/nonbili/meron).
Each experiment lives in its own directory and talks to the shared
`meron-core` process. Feature coverage varies by frontend.

## GNOME

[gnome/](gnome/) is a native Rust client using GTK 4, libadwaita, and WebKitGTK.
Keep the two checkouts side by side, for example in `~/repo/meron` and
`~/repo/meron-lab`. For a different layout, export `MERON_DIR` as the
absolute path to the Meron checkout before building.

From the lab root, run the following with Rust, `protoc` and the GTK,
libadwaita, WebKitGTK 6.0 and D-Bus development packages installed. On Nix,
enter `nix-shell gnome/shell.nix` first.

```sh
cargo build --locked --manifest-path "${MERON_DIR:-../meron}/meron-core/Cargo.toml"
MERON_PROFILE=meron-lab cargo run --locked --manifest-path gnome/Cargo.toml
```

The example uses a separate mail profile. Without `MERON_PROFILE`, debug
builds use `meron-dev` and release builds use `meron`. Set `MERON_CORE_BIN`
at launch to use a different core executable. The Meron checkout is still
needed at build time for metadata, translations and shared constants.

Release builds run the core installed with them: `meron-core` beside
`meron-gnome`, or in the `libexec` folder next to its `bin`. To install a
release build with its desktop entry and icon, under `~/.local` unless
given another prefix:

```sh
cargo build --release --locked --manifest-path "${MERON_DIR:-../meron}/meron-core/Cargo.toml"
cargo build --release --locked --manifest-path gnome/Cargo.toml
gnome/install.sh
```

`gnome/package.sh` packs the same builds as a tarball and an AppImage in
`gnome/dist/`, for x86_64. Neither holds libraries: they need libadwaita 1.7,
GTK 4 and WebKitGTK 6.0 on the system, as Debian 13, Fedora 42, Ubuntu 25.04
and later have. Unpack the tarball anywhere, or into `~/.local` with
`tar -xzf meron-gnome-linux-amd64.tar.gz -C ~/.local --strip-components=1`.

An installed build uses the `meron` profile, the desktop app's own. Only one
of the two can have it open at a time.

## Demo

[demo/](demo/) runs the public demo of Meron's web version at
https://demo.meron.im: a mail server with three made-up accounts and Meron,
started afresh every day. See [its README](demo/README.md).

## Development

Local builds use the current Meron working tree. CI checks out the commit
in [meron.rev](meron.rev) alongside the lab. After testing against a newer
published Meron commit, update the pin from the lab root with
`git -C "${MERON_DIR:-../meron}" rev-parse HEAD > meron.rev`.

Run the GNOME checks from `gnome/`.

```sh
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

### Releasing

The app shares its major and minor version with the Meron it is built with;
the patch version is its own. `package.sh` refuses any other. To release:

1. Set `meron.rev` to a released Meron, as told by
   `git -C ../meron rev-parse 'vX.Y.Z^{commit}'`. The two apps share a mail
   database, which a newer core would upgrade past what the released desktop
   app knows, so CI refuses others.
2. Set the version in `gnome/Cargo.toml`, and run `cargo check` for the lock file.
3. Push a tag such as `gnome/v0.6.0`. CI builds it on Debian 13 and drafts a
   prerelease, to be looked over and published by hand.

To check staged Rust formatting and whitespace before committing, run
`git config core.hooksPath .githooks` from the lab root.

## Feature comparison

[Features by frontend](docs/features.md) is a snapshot of Desktop & Web,
GNOME and Mobile. It estimates coverage from command usage and explicit
`// feature: <id>` comments. It does not test end-to-end behavior.

Run `bun run features:generate` from this repository to refresh the snapshot.
The generator reads GNOME here and the core, desktop and mobile code from
`../meron` or `MERON_DIR`. It uses the working trees, including local edits.
No commit hook or CI job requires an update.

Edit [the catalog](docs/features.yml) to group new commands by feature.
Uncategorized commands appear under “Not yet listed”. Use
`bun run features:validate` to check the snapshot without rewriting it and
`bun test scripts/features` to test the generator in isolation.
