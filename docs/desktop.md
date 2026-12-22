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
  one event, `state`. The two calls that hand over the seed or the whole
  state (`words`, `export_state_bundle`; `licash_desktop::confirmation`) are
  forwarded only after the person confirms them in a native dialog, so a
  script in the page cannot read them silently; declined, they fail with
  "declined in the confirmation". No plugin is loaded: the view has no file, shell,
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

A wallet of a build before value notes (schema 7) does not open. The state
then carries `upgrade` (what `licash_mobile::upgrade_summary` read of the
file: its coins on Bitcoin and cold storage kept, its notes, contracts not
ended and what is under way given up) and the view shows what is
kept and given up, with "Keep the coins, give up the notes". Only that
button, never a start of the app, gives the notes up: the `give_up_notes`
call sets the wallet as it was aside in `wallet.sqlite.before-value-notes/`
(with its backup record, for a build before to read), makes it a wallet of
this build and opens it. What is worth something or under way is given up
only after the view's extra confirmation. The wallet that results has no
hub (its hubs are dropped with its notes), and it still looks for payments:
its scan reads the chain with no hub, finds coins paid to its fallback
addresses and those it held, and Home shows the scan's progress as with a
hub. Silent payments are found once a hub is added, as only a hub serves
their tweaks; Receive's Onchain tab says so while there is none.

## Bitcoin and Tor

Bitcoin is read from an Esplora server or a Bitcoin Core node
(`esplora+https://host/api`, `core+http://user:pass@host:port`), by
default Mutinynet's own Esplora server. Signet and Regtest have none: the
user names one. The source is trusted for the chain, as there is no light
client on the desktop yet: it could hide payments or show some that are
not there. A new wallet asks it for its network and height first, and is
refused if it does not serve that network.

Beside an Esplora server the wallet reads compact block filters (BIP158)
from a block-dn server, as the Android app does, and fetches a block only
when its filter matches what the wallet looks for; the same server's
headers give the hashes of blocks, 80 bytes each in a range, instead of a
request each. The server is the network's own (`https://signet.block-dn.org`,
`https://mutinynet.block-dn.org`) unless Settings, Network, Bitcoin, "Block
server" names another, or none (empty), as Android's setting (`cdn` in
`desktop.json`; none kept is the default, so a wallet of an earlier version
uses it). It is trusted for the chain as the Esplora is: a lying filter can
hide a payment, not invent one; each block fetched on a match is checked
against its filter (it must hold every output script of the block), a run
of headers is used only if each links to the one before and the last is the
hash the Esplora gives for its height, and a server that fails either is not
used again. One that is down, serves another network or is behind is not
used for that block, and the wallet reads whole blocks as it did, so nothing
is lost by it. A Bitcoin Core node serves its own filters, and none is
named beside it. With Tor on, the block server is reached through Tor too.

With Tor on, hubs, swap providers, Nostr relays and the chain source are
all reached through the wallet's own Tor client (onion services
included), and the chain source's names are resolved through Tor too.

## Contracts while the app is closed

The app has a tray icon while it runs (the menu bar on macOS), with Open Licash and Quit; a click on the icon opens the window. Settings, "Keep watching when closed" (on by default) makes closing the window hide it to the tray instead of quitting: the host's rounds (payments, what is under way, the mailbox, the contracts' exits and forced closes) run on threads of their own, not through the window, so they go on as when it is open. Off, closing the window quits, and nothing is watched until the app is opened again. The first time the window hides, a notification says that Licash keeps watching in the background and where to quit it; it is shown once (`background.json`, beside the wallet, with the choice). On macOS a click on the Dock icon shows the window. The Quit of the tray quits at once, except while a forced close is under way: the window is then shown and asks first.

Settings, "Start at login" (off by default, never switched on by itself) registers the app with the system's own login items (the autostart plugin); a launch at login carries `--hidden` and starts in the tray, window hidden. It is not offered from an AppImage, whose path exists only while it runs.

Linux draws the tray with libayatana-appindicator (or libappindicator), loaded when the app starts. Without it, or where there is no tray to show it in, no icon is made, closing the window quits whatever the switch says (the app is never hidden with no way back), and Settings says so. GNOME shows no tray icon without its AppIndicator extension; launching the app again (from the menu or a link) hands off to the running one and shows its window, which is the way back to a window hidden there.

What the app watches closed is what Android's background job watches (the contracts' deadlines, exits and forced closes, payments, the payouts it must claim in time), every round (20 seconds) while the computer is awake and the app runs: not while it is asleep, off, or not logged in. The view says so as Android's does (`watchesClosed` is true while "Keep watching when closed" is on and the tray exists): a contract's sheets say to open Licash now and then, and what needs her is notified out of sight in Android's words (a contract's exit, a forced close to keep Licash online for, a hub's answer to dispute). With the switch off, or no tray (`watchesClosed` is false), a contract is watched only while it is open: one not opened before its deadline (`contract_safety`'s `request_by`) ends on its own, the hub's default close returning the collateral to the hub and leaving her notes at the hub, unprotected; a forced close she started needs the app open until its windows pass, or money can be lost. The view then says so, as the web page does with "Licash" for "this tab": the contract sheets say it, a contract's card says "Open Licash before" when its deadline is near and no exit consent is given, and a banner on Home and the contract page says "Keep Licash open until block X" during a forced close. Closing the window then asks first while a forced close is under way or a contract is being opened: the app holds the close back (`main.rs`, `keep_open`) and the view confirms it (`quit`). Payments and what needs her are notified while the window has no focus, hidden or not. A payout whose provider sent its coin is warned of when its claim deadline is within 12 blocks (Android's `nearing`): once per payout (`licash.warned`), from the details of the payouts under way, in Android's words ("Licash claims it once open with a connection" where the app watches closed). The exit notices are kept as told across launches too (`licash.exits-told`). The app never asks for the permission: the notification plugin is always granted on Linux, Windows and macOS desktops, so Settings keeps only the switch (on by default).

## Payment links

The app opens `bitcoin:`, `lightning:` and `licash:` links in Send, as Android's does (Tauri's deep-link plugin, `plugins.deep-link.desktop.schemes` in `tauri.conf.json`). The installers register the schemes (the Linux package's MIME types, Windows' registry, macOS's `CFBundleURLTypes`); for an AppImage, a portable build or `cargo install`, Settings, "Open payment links here" registers them on the person's tap, never at launch (macOS has only the installed app). A second launch with a link is handed to the running app (single-instance plugin: the wallet's directory is held by one), which shows its window and opens Send. A link that is not one of those three schemes is dropped.

**Restored contracts.** A contract restored from a backup file is held as Android's is: its Close fails with the hold, the view says it in Android's words and offers "Backup is the only copy: close", which calls `close_contract` again with `confirm_unused: true` (the host's `Option<bool>`, false when absent). Force close confirms by itself, and the app's chain source, as the phone's light client, cannot see requests pending at another node: force close only when no other copy closed or started closing the contract, else continue from that copy or a newer backup.

**Payment files.** `tauri.conf.json`'s `bundle.fileAssociations` registers `.licash` (a payment handed over as a file) with the installers. The system hands the path in the launch's arguments (Linux, Windows; a second launch's go to the running app by the single-instance plugin) or as a `file:` URL (macOS); `main.rs` keeps the newest path (`Files`, `file_of_args`, `file_of_urls`: a file named `*.licash` that exists) and the view takes its start with `take_file` (at most 1 MiB and a byte, the view names no path) and tells what it holds as the browser's `launchQueue` does (`handed.ts`): a payment opens Send, a wallet's backup is never restored by opening it, anything else is not a Licash file. Registering the type with the system, and a second launch, were not verified on a display.

## Bearer notes

A secondary way to send and receive, in Send's first step under its "Bearer note" mode (the other is "To someone"): money written as a text and a QR code, which needs no address and no payee online. "Send as a bearer note" asks an amount, shows the fee (up to) and says the risk before it is made; "Bearer notes" lists those made or taken, newest first, each with where it stands (Waiting, Claimed by someone, Taken back, Received, Making, Taking, Failed) and its age, and asks the hubs again on opening and on its refresh button (a failed check is said softly and changes nothing).

Whoever has the text or the code can take the money, so the wallet shows it only while the note waits. Until someone takes it, the maker can open a waiting note from the list and "Take back" (asked first); someone having taken it first is said plainly ("Someone already took this bearer note"). Nothing is taken back automatically, there is no amount cap, and a note never expires.

A note too long for one QR code is shown as an animated code, its frames in turn (`bearer_frames`, `bearer_frame_ms`); Send's scanner reads them until the text is whole ("Reading animated code, 40%") and any other code once, as before. Pasted text goes through Send as any payment; a wallet holding nothing, whose Home has no Send, opens it from Receive's Other tab, "Take a bearer note" (beside "Open a payment file"). A note taken shows what it gives, the hub (asked to be trusted first if it is not one the wallet uses) and is taken on a tap; a note of the wallet's own offers "Take back". A bearer note's line in Activity links to the list.

A waiting note can also be handed over as a small code, in place of an animated one: "Small code", under the note wherever it is shown waiting (just made, or opened from the list), leaves the note on the Nostr relays its hub names for mailboxes, encrypted, and shows a short static QR code (one relay makes about 85 characters), its text to copy or share, the relays and until when they keep it. The code holds the secret of a one-off key, made from the note's seed, and the relays (at most two); the relays hold a gift wrap to that key, sealed by a throwaway key, never the note or the code, as they hold mail. Every press leaves the note again, for the same code. The note's own code, text and tap still work and stay the default: a small code never replaces them, and a bearer note never depends on a relay.

Relays learn the network addresses of the sender and of the one who fetches (unless through Tor), when, and that something was left for a key; the hub learns nothing it did not. The code is as good as the money while the note waits: show it as you would the note. There is no fee. Relays keep the note at least 12 days (it expires after 14 days, NIP-40, and its time may be up to 2 days early), and it carries the same 12-bit proof of work as for mail; nothing is deleted early. After that the code finds nothing, but the note still waits, to show again or take back.

A small code scanned or pasted into Send asks nothing of any relay: it names the relays and "Fetch note" asks them, which tells them this device's address. The note fetched is checked against the code (it must be the note whose seed made it), then shown and taken as any bearer note scanned. A relay is named only if a hub could name it (`wss://` of a public host, or an onion service; any on regtest).

## Emptying the wallet

Sending everything and a bridge's "Withdraw all" (the most its account can pay out, its fee within the balance) leave nothing behind. A bridge's withdrawal shows its balance and that maximum, and an amount above the maximum says "At most" and is not sent. What a hub or a bridge holds that is too small to pay out at all is listed on Balance under "Too small to send", each with its exact amount. "Donate" gives it to the hub, or to the bridge's operator, only on a confirmation that shows to whom, the exact amount, no fee and nothing left there, and says it can't be undone; each is asked separately and nothing is ever donated by itself. It is recorded in Activity as a "Dust donation" (a bridge's also in its own account activity), pending until a bridge that could not be reached takes it. A hub or bridge too old to take donations lists nothing, and its funds stay as they are.

## What the 24 words bring back

The same as on Android: the wallet's keys and what it holds on Bitcoin,
but not its balance at hubs (notes), which only a backup holds, or the
backup the hubs keep of it (Backups, Hub backups). Two copies of one wallet
running at once can lose money.

## Backups

Settings, Backup offers the recovery words, an automatic backup to a folder, the backup as files to save by hand (Encrypted backup) and one file of everything (Backup file).

After "Create wallet", the page says "Wallet created, Back up your wallet", as Android's: two short facts, each said once (the folder must be synced off the computer, and restoring takes it and the 24 words), then the recovery words behind an entry, the automatic backup, and Later.

**Automatic backup** writes what Android's does (`licash_mobile`'s `prepare_backup`, the same format) into a folder the person chooses in the system's folder dialog (the app's `choose_folder` command; the view never names a path). The host writes the files; `start_backups`, `backup_again` and `stop_backups` are its calls, and the state's `backup` (folder, time of the last backup in ms, problem) is what the view shows.

**Restoring from that folder** (Restore, "Choose the backup folder"): the view takes the path from the same dialog and asks the host to read it (`read_backup_folder {path}`, answering `Staged[]` as `find_backup` takes them). The host reads only backup files (`s-<generation>-<writer>.lcb`, `b-<name>.lcb`) in that folder and in a `Licash-<id>` folder directly inside it (or the folder itself, if so named), none larger than `backup_file_most`, never through a link, at most 4096 entries and 128 MB in all; anything else in the folder is not read. Words and `find_backup` then go as for chosen files.

- The files go in `Licash-<id>` inside the chosen folder (or in the chosen folder itself if it is named so). `<id>` comes from the seed and the network and tells nothing of the wallet.
- A snapshot is `s-<generation>-<writer>.lcb`; the newest three of this install are kept, older ones are deleted once a newer one is whole. A large contract state is `b-<name>.lcb`, kept while any snapshot names it. Each file is written to a new temporary file of an unpredictable name (`.<name>.<random>.part`, created exclusively so a link planted in the folder is never followed), synced, renamed, and checked to be a regular file of the right length; a sync tool never sees one in part. A `Licash-<id>` folder that is a link is refused, and links in it are neither read nor listed. A temporary file left by a crash is not cleaned up. Snapshots of other installs of the wallet are never deleted.
- When: right after the folder is chosen and on Back up now; then, on each round (every 20 s), once the wallet has changed and rested 30 seconds, or 5 minutes after the first change at the latest. With no change, an hourly look, which writes one only if the last is a day old or gone from the folder. After a failure, none is tried for 5 minutes.
- A folder that is gone is not made again, and one that cannot be written fails the backup: the Backup page then says "Failing: <why>", the last time that worked stays, and the next backup that works clears it. The wallet carries on either way.
- Turn off stops further backups and forgets the folder; the files in it stay.

What is kept, in `desktop.json`: `backup_folder` (the path) and `backup_at` (ms). Both absent, as in the settings of a version before this one, or of a wallet whose person never chose a folder: off, and nothing is written anywhere. The folder is recorded before the first backup is written. A desktop upgrading finds no folder chosen, and stays that way until the person chooses one. The web page has no such folder (`backupFolder` is false there).

**Hub backups**, on by default (Settings, Backup, "Hub backups"; the wallet's `hub_backups` and `set_hub_backups`, so the setting lives in the wallet's file). The wallet writes a sealed checkpoint of its notes, hubs and keysets, and a record of each of its funded contracts that is not over (the signed transaction graph with the hub's signatures, which the words cannot rebuild, its status, and its recovery once past giving up; `licash_contracts::holder::backup`) (readable only with the recovery words, under ids that link nothing) to each trusted hub that keeps backups, and reads one back each day to check the hub still holds it. Each write costs about 2 sats beyond the spend's fee per 32 KiB object at the default terms, kept for 90 days, so about 2 sats a day for each hub; a hub frozen or asking more than the wallet accepts is passed over. The rounds (`hub_backups.rs`) call the wallet's `hub_backup_round`, which first hands the wallet its contracts' records (skipped when the backups are off or the wallet has no contract, and a failure is logged and the round goes on with the records as they were; the first export in a process loads each contract in full, so it takes a while), once the scan has caught up (or the wallet reads no chain), at most every 30 minutes, after the round is told over, logging failures: each hub has its own random time of day, so most calls do nothing, and a round writes and checks at one hub at most (the others wait for a later round, an urgent change of a contract's record excepted), so that two hubs never see the wallet at once. The sheet shows the switch and, per hub (`hub_backup_status`), when it was last saved and whether the last check passed or why it failed. The line also says when a later write was not saved after an earlier one was, and when a contract's record was not saved. Turning it off stops writes and checks; what was written stays at the hubs until they forget it. It is independent of the folder backup.

**Restoring from the hubs.** Restore, Recovery words (keys only) goes on to a step that asks the hubs the wallet has, those the build recommends and those announced for the backup of these words (`restore_from_hubs {urls}`): the newest whole checkpoint is merged in (its hubs added, its notes taken and checked against their hubs, the mailboxes looked through from where it was, and its contract records imported: the answer gains `contracts` and `recoveries` (how many were kept) and `contract_problems` (records refused or whose body no hub gave); a contract brought back is held until its owner confirms at its close that the backup is the only copy in use, unless its recovery came too) and the step says its date, the notes taken, the contracts brought back and that they are held, what can be spent, and how many of its hubs did not answer. It can be skipped at any time, and nothing found is no error. Settings, Backup, Hub backups has "Look for hub backups again", which asks the same and only adds, so a hub that was down is taken by a later look. A restore from a backup folder or file already holds the hubs and notes it had and does not look at the hubs by itself. A desktop upgrading finds the backups on: its first round writes one at each hub that keeps them, as soon as the hub's time of day has come, and nothing else changes.

## Building

```sh
cd apps/ui && bun install && bun run build.ts desktop
cd ../desktop/app && cargo run --release
```

The hubs a first run recommends are chosen when the view is built, by the
environment variable `LICASH_RECOMMENDED_HUBS`, JSON of hubs by network
(`{"mutinynet":[{"url":"https://hub.example.org","name":"example.org"}]}`).
New wallets add them all while you back up. Restoring, reopening or
upgrading a wallet leaves its hubs alone. Settings, Hubs lets you add
more or remove unused ones. Receive makes no Licash address without a hub,
and its Onchain tab says that silent payments are found once a hub is added
while payments to its address arrive without one.
Unset or empty, none: a first run then lists the hubs it finds on Nostr, or
takes one by its address. A value of another shape fails the build. CI reads
it from the repository variable of the same name, for the desktop builds and
the web page (docs/web.md).

`cargo build` and `cargo install --path apps/desktop/app` make the app as
released, with the view built into it (the `custom-protocol` feature, on
by default). Build the view first, as above.

On Linux, Tauri needs WebKitGTK and libsoup (`libwebkit2gtk-4.1-dev`,
`libsoup-3.0-dev`, `librsvg2-dev` on Debian and Ubuntu;
`webkit2gtk4.1-devel`, `libsoup3-devel`, `librsvg2-devel` on Fedora), and
the tray's library to bundle (`libayatana-appindicator3-dev` on Debian and
Ubuntu; `libayatana-appindicator-gtk3-devel` on Fedora). macOS and Windows
need nothing more.

Installers are made with Tauri's CLI, pinned in `package.json`, which
builds the view itself:

```sh
cd apps/desktop/app && bun install && bun run tauri build --bundles deb,rpm,appimage
```

(`dmg` on macOS, `msi,nsis` on Windows.) CI builds and lints the app on
Linux, macOS and Windows. On a push to main it makes the
installers (`.deb`, `.rpm`, `.AppImage`, a universal `.dmg`, `.msi` and
setup `.exe`) and releases them with the Android app (docs/releases.md),
listed in the same `SHA256SUMS`, but for the `.dmg`: it follows when its
own jobs pass, with a `.sha256` beside it.

They are not signed by default: macOS asks to open them from the Finder's
context menu, Windows SmartScreen warns. The `.dmg` is signed and
notarized when the repository has the `APPLE_CERTIFICATE`,
`APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY` (and for
notarizing `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID`) secrets.
