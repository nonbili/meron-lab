# Contributing to Meron Lab

Each frontend lives in its own directory and talks to the `meron-core`
process of [Meron](https://github.com/nonbili/meron), whose checkout is needed
to build it.

- [gnome/](gnome/): Meron GNOME, in Rust with GTK 4, libadwaita and WebKitGTK.
- [demo/](demo/): the public demo of Meron's web version at
  https://demo.meron.im. See [its README](demo/README.md).

## Build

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

## Check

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

One more test needs a running
[meron-server](https://github.com/nonbili/meron/tree/main/server) whose mail
server has the user `alice@mail.test` with the password `testpass`, as Meron's
end-to-end tests set one up. It sends mail and drafts to that user:

```sh
MERON_KEYRING=file MERON_TEST_SERVER=http://127.0.0.1:8080 \
  MERON_TEST_CORE="$PWD/../../meron/meron-core/target/debug/meron-core" \
  cargo test --locked -- --ignored a_real_server
```

To check staged Rust formatting and whitespace before committing, run
`git config core.hooksPath .githooks` from the lab root.

## Package

`gnome/package.sh` packs the release builds as a tarball and an AppImage in
`gnome/dist/`, for x86_64. Neither holds libraries. Beside them goes
`latest.json`, by which installed copies learn of the release and check what
they download. Only these two packages update themselves. To try that, point
`MERON_UPDATE_MANIFEST_URL` at a manifest of your own.

A distribution's package made from `install.sh` leaves updates alone. Set
`MERON_DISABLE_SELF_UPDATE=1` to have either package say that updates are
handled elsewhere.

## Release

The app shares its major and minor version with the Meron it is built with;
the patch version is its own. `package.sh` refuses any other. To release:

1. Set `meron.rev` to a released Meron, as told by
   `git -C ../meron rev-parse 'vX.Y.Z^{commit}'`. The two apps share a mail
   database, which a newer core would upgrade past what the released desktop
   app knows, so CI refuses others.
2. Set the version in `gnome/Cargo.toml`, and run `cargo check` for the lock file.
3. Write what is new in `metadata/changelogs/vX.Y.Z.txt`, which starts the
   release's notes. CI refuses a tag without it.
4. Push a tag such as `gnome/v0.6.0`. CI builds it on Debian 13 and
   publishes it as the latest release, where installed copies look for
   `latest.json`. To try the packages first, run the workflow by hand: it only
   builds.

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
