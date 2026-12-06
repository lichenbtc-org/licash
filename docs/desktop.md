# Desktop app reference

The Licash wallet for Linux, macOS and Windows, for test networks only
(Mutinynet, Signet, Regtest): the Android app's wallet core
(`apps/mobile/core`) run natively by a host (`apps/desktop/host`), under
the wallet view shared with the web page (`apps/ui`) in a Tauri window
(`apps/desktop/app`).

## How it is made

- **The view** (`apps/ui`, Preact and TypeScript, built with Bun) is the
  same in the desktop app and the web page. It knows the wallet only as a
  `Core`: calls by name with JSON arguments, a state pushed as it changes,
  and what the wallet can do there (Tor, Bitcoin onchain, kept on disk).
- **The host** (`licash-desktop`, in the apps workspace) owns the wallet
  directory and everything that runs: the calls (`Host::call`, one name
  each for what the Android app's screens do), and the rounds the Android
  app's engine makes, every 20 seconds or sooner when a call changes the
  wallet: blocks looked in for payments, what is under way finished, the
  mailbox looked in, notes kept in shape. Its tests run it against an
  in-process hub and a mock Esplora server.
- **The app** (`apps/desktop/app`, its own Cargo workspace, as Tauri needs
  the system's web view libraries) gives the view one command, `call`, and
  one event, `state`. No plugin is loaded: the view has no file, shell,
  network or updater access of its own. Its content security policy lets
  it load only its own files and talk only to the app over IPC.

The host's answers are checked against the view's types: its tests
(`apps/desktop/host/tests/view.rs`) write one of each as typed TypeScript
(`apps/ui/test/fixtures.ts`), which the view's type check reads. A change
on either side that the other does not follow fails one of them; after a
deliberate change, write the fixtures again with
`LICASH_BLESS=1 cargo test -p licash-desktop --test view`.

## Where it keeps the wallet

In the app's data directory (`org.licash.desktop` under the system's
usual place), or the one `LICASH_DESKTOP_DATA` names:

- the wallet's database, as on Android, with its seed in it, unencrypted:
  anyone who can read the directory can take the wallet's money. This is
  why the app is for test networks only, and refuses to make or open a
  wallet on Bitcoin.
- `desktop.json`: where Bitcoin is read from and whether through Tor.
  Absent, the defaults (the network's usual source, no Tor). Unreadable,
  the wallet stays closed with the problem shown, and the file is never
  written over.
- `desktop.lock`: held while the app runs. A second window on the same
  directory is refused, as two live copies of a wallet can lose its money.
- `logs/app.log` (and `app.log.1`): the app's log, at most about 2 MiB,
  readable by the user only. Hub URLs, amounts, ids and errors; URL
  credentials and anything named as a seed, phrase, password, secret,
  preimage or token are cut. Settings, About, Export logs saves it with a
  short header; Advanced, Show the log shows the newest lines.
- `tor/`: the Tor client's state and cache, which Settings, Tor, Reset Tor
  deletes and makes again.

Settings, Advanced, Delete wallet (typing `delete`) removes everything in
the directory except `desktop.lock`, `logs` and `tor`, only if it is a real
directory holding `desktop.lock` (links inside it are removed, never
followed). Settings, About, Storage shows what each part takes.

## Bitcoin and Tor

Bitcoin is read from an Esplora server or a Bitcoin Core node
(`esplora+https://host/api`, `core+http://user:pass@host:port`), by
default Mutinynet's own Esplora server. Signet and Regtest have none: the
user names one. The source is trusted for the chain, as there is no light
client on the desktop yet: it could hide payments or show some that are
not there. A new wallet asks it for its network and height first, and is
refused if it does not serve that network.

With Tor on, hubs, swap providers, Nostr relays and the chain source are
all reached through the wallet's own Tor client (onion services
included), and the chain source's names are resolved through Tor too.

## Vaults while the app is closed

The app has no background job, tray or service, so a vault is watched only while it is open (Android's is every 15 minutes). A vault not opened before its deadline (`contract_safety`'s `request_by`) ends on its own: the hub's default close returns her reserve to her and leaves her notes at the hub, unprotected. A forced close she started needs the app open until its windows pass, or money can be lost. The view says so (`watchesClosed` is false): the vault sheets say it, a vault's card says "Open Licash before" when its deadline is near and no exit consent is given, and a banner on Home and the vault page says "Keep Licash open until block X" during a forced close. Closing the window then asks first: the app holds the close back (`main.rs`, `keep_open`) and the view confirms it (`quit`). What needs her is also notified, as payments are, while the window has no focus. The app never asks for the permission: the notification plugin is always granted on Linux, Windows and macOS desktops, so Settings keeps only the switch (on by default).

## Payment links

The app opens `bitcoin:`, `lightning:` and `licash:` links in Send, as Android's does (Tauri's deep-link plugin, `plugins.deep-link.desktop.schemes` in `tauri.conf.json`). The installers register the schemes (the Linux package's MIME types, Windows' registry, macOS's `CFBundleURLTypes`); for an AppImage, a portable build or `cargo install`, Settings, "Open payment links here" registers them on the person's tap, never at launch (macOS has only the installed app). A second launch with a link is handed to the running app (single-instance plugin: the wallet's directory is held by one), which shows its window and opens Send. A link that is not one of those three schemes is dropped.

## What the 24 words bring back

The same as on Android: the wallet's keys and what it holds on Bitcoin,
but not its balance at hubs (notes), which only a backup holds. Two
copies of one wallet running at once can lose money.

## Backups

Settings, Backup offers the recovery words, an automatic backup to a folder, the backup as files to save by hand (Encrypted backup) and one file of everything (Backup file).

After "Create wallet", the page says "Wallet created, Back up your wallet", as Android's: the recovery words behind an entry, the automatic backup, and Later.

**Automatic backup** writes what Android's does (`licash_mobile`'s `prepare_backup`, the same format) into a folder the person chooses in the system's folder dialog (the app's `choose_folder` command; the view never names a path). The host writes the files; `start_backups`, `backup_again` and `stop_backups` are its calls, and the state's `backup` (folder, time of the last backup in ms, problem) is what the view shows.

- The files go in `Licash-<id>` inside the chosen folder (or in the chosen folder itself if it is named so). `<id>` comes from the seed and the network and tells nothing of the wallet.
- A snapshot is `s-<generation>-<writer>.lcb`; the newest three of this install are kept, older ones are deleted once a newer one is whole. A large contract state is `b-<name>.lcb`, kept while any snapshot names it. Each file is written once under a temporary name (`.part`), renamed, and checked for its length; a sync tool never sees one in part. Snapshots of other installs of the wallet are never deleted.
- When: right after the folder is chosen and on Back up now; then, on each round (every 20 s), once the wallet has changed and rested 30 seconds, or 5 minutes after the first change at the latest. With no change, an hourly look, which writes one only if the last is a day old or gone from the folder. After a failure, none is tried for 5 minutes.
- A folder that is gone is not made again, and one that cannot be written fails the backup: the Backup page then says "Failing: <why>", the last time that worked stays, and the next backup that works clears it. The wallet carries on either way.
- Turn off stops further backups and forgets the folder; the files in it stay.

What is kept, in `desktop.json`: `backup_folder` (the path) and `backup_at` (ms). Both absent, as in the settings of a version before this one, or of a wallet whose person never chose a folder: off, and nothing is written anywhere. The folder is recorded before the first backup is written. A desktop upgrading finds no folder chosen, and stays that way until the person chooses one. The web page has no such folder (`backupFolder` is false there).

## Building

```sh
cd apps/ui && bun install && bun run build.ts desktop
cd ../desktop/app && cargo run --release
```

The hubs a first run recommends are chosen when the view is built, by the
environment variable `LICASH_RECOMMENDED_HUBS`, JSON of hubs by network
(`{"mutinynet":[{"url":"https://hub.example.org","name":"example.org"}]}`).
Unset or empty, none: a first run then lists the hubs it finds on Nostr, or
takes one by its address. A value of another shape fails the build. CI reads
it from the repository variable of the same name, for the desktop builds and
the web page (docs/web.md).

`cargo build` and `cargo install --path apps/desktop/app` make the app as
released, with the view built into it (the `custom-protocol` feature, on
by default). Build the view first, as above.

On Linux, Tauri needs WebKitGTK and libsoup (`libwebkit2gtk-4.1-dev`,
`libsoup-3.0-dev`, `librsvg2-dev` on Debian and Ubuntu;
`webkit2gtk4.1-devel`, `libsoup3-devel`, `librsvg2-devel` on Fedora).

Installers are made with Tauri's CLI, pinned in `package.json`, which
builds the view itself:

```sh
cd apps/desktop/app && bun install && bun run tauri build --bundles deb,rpm,appimage
```

(`dmg` on macOS, `msi,nsis` on Windows.) CI builds and lints the app on
Linux, macOS and Windows. On a push to main or a beta tag it makes the
installers (`.deb`, `.rpm`, `.AppImage`, a universal `.dmg`, `.msi` and
setup `.exe`) and releases them with the Android app (docs/releases.md),
listed in the same `SHA256SUMS`.

They are not signed by default: macOS asks to open them from the Finder's
context menu, Windows SmartScreen warns. The `.dmg` is signed and
notarized when the repository has the `APPLE_CERTIFICATE`,
`APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY` (and for
notarizing `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID`) secrets.
