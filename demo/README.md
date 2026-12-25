# Public demo

A demo of Meron's web version for anyone to try, as served at
https://demo.meron.im: a mail server with three accounts (Alice, Bob and
Carol at `demo.meron.im`) holding mail, calendars and contacts, and Meron
with all three added and two kanban boards. Everyone who visits shares them,
and it all starts afresh every day. Everyone and everything in it is made up.

- **[stalwart/](stalwart/)**: a [Stalwart](https://stalw.art) mail server that
  sets itself up on first start. It delivers mail only between the demo's
  accounts: anything else is refused with "Relay not allowed".
- **[meron/](meron/)**: Meron's web version, built from the commit in
  [../meron.rev](../meron.rev). On first start [seed.py](meron/seed.py) fills
  the accounts and adds them to Meron, then it serves Meron.
- **port** serves it on http://127.0.0.1:8080, for whatever brings visitors
  to it.

Meron runs as a demo because `MERON_WEB_DEMO_PASSWORD` is set: the sign-in
page shows that password, and accounts can't be added, removed or signed in
again. It sits only on internal networks too, so it reaches the demo's mail
server and nothing else, whatever server a visitor types in.

## Run it

You need Docker with Compose. [.env.example](.env.example) lists the
settings, should any default need changing in a `.env` next to it. Then:

```sh
./reset.sh
```

The demo is on http://127.0.0.1:8080 (`DEMO_PORT` to change it).

`reset.sh` throws away the containers and their data, builds what changed and
starts everything afresh, so it is also the daily reset. With cron:

```cron
0 4 * * * /path/to/meron-lab/demo/reset.sh >> /var/log/meron-demo.log 2>&1
```

Visitors who are in the demo at that moment are signed out.

`docker compose logs -f meron` shows what Meron is doing, and
`docker compose ps` whether everything is up.

### A newer Meron

The demo builds the Meron commit in `../meron.rev`. Update that file (see the
[contributing guide](../CONTRIBUTING.md#check)) and run `./reset.sh`.

To try changes that aren't pushed yet, point `MERON_SOURCE` at a copy of your
checkout holding only the files git knows of, as Docker sends the whole folder
to the build:

```sh
git -C ../../meron ls-files -co --exclude-standard | rsync -a --files-from=- ../../meron/ /tmp/meron-src/
MERON_SOURCE=/tmp/meron-src ./reset.sh
```

## What visitors can't do

- send mail outside `demo.meron.im`, or reach any server but the demo's own
- add, remove or sign in again to accounts, calendars or address books
- restore a settings backup, which would bring its accounts with it

## Known limits

- Calendar events are at a time of day, not in a time zone (10:00 is meant
  to be 10:00 anywhere), but the web version reads such times in the
  server's zone, UTC here, so visitors elsewhere see them shifted.
- Meron finds sender pictures online, which the demo can't reach, so
  [seed.py](meron/seed.py) draws them ([avatars.py](meron/avatars.py)) and
  puts them in meron-core's picture cache (`meron-core/src/avatar/disk.rs`).
  Should that cache change, the demo shows initials instead.
