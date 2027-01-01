# Web wallet reference

The Licash wallet in a web page, for test networks only (Mutinynet,
Signet, Regtest): the wallet library (`crates/licash-wallet`) compiled to
WebAssembly (`apps/web/core`), run in a Web Worker under the view shared
with the desktop app (`apps/ui`), served by a small static server that
sets the page's security headers (`apps/web/serve`).

It works from any recent browser, and from Tor Browser at its Standard
security level (WebAssembly is off at Safer and Safest), where it reaches
hubs and swap providers on onion services too.

## What it does, and does not, yet

- Hubs by URL, from those the deploy names (`--hub`), or found announced
  on Nostr ("Find hubs"): a hub found is shown only if it answers at an
  announced URL naming the key that announced it. Hubs found come ranked,
  and with the ways in and out the swap providers advertise, not only by
  what each says of itself ("hub_ways" gives them again for a hub added).
  Adding it is the person's call.
- Licash addresses: a payment to one at a hub both wallets trust is kept
  there for the payee, who collects it from the hub's inbox. The address
  names the wallet's Nostr mailbox when a hub it trusts names relays. A
  payment the hub does not keep is mailed to the payee's mailbox, on the
  relays its hub names, at once; one no relay took is mailed again by the
  rounds, and shown to hand over (copy and send it) meanwhile.
- Payments mailed to the wallet's mailbox are collected, each once, with
  those the hubs keep: every round (20 s) looks through the mailbox on the
  relays the trusted hubs name.
- Swap providers: the deploy's (`--provider`) and those announced on Nostr
  that answer as the key that announced them, read at most every 15
  minutes and kept in memory only. The person keeps no list: the wallet
  chooses among them each time, from how each served it (see "Choosing
  among swap providers" in [wallet-cli.md](wallet-cli.md)).
- Lightning: pay and receive through those providers. LNURL-pay.
- Onchain receive: a Bitcoin code (a taproot fallback address, and a
  silent payment address when a hub serves tweaks), coins found by reading
  the chain (with no hub too, except silent payments), and each coin moved to Licash from its own sheet, through a
  swap provider. See
  [Bitcoin](#bitcoin).
- Not yet: payments to a payee at another hub (cross-hub swaps) and onchain
  sending (payouts). They need the desktop or Android app.
- Contracts: opened at a hub from Money, in every build; a contract in a tab is
  watched only while the page is open (see [Bitcoin](#bitcoin)).

## Bitcoin

The wallet reads Bitcoin from an Esplora API over `fetch`, trusted for the
chain as the desktop app trusts its source: a lying server can hide or
invent payments to the wallet, but cannot spend its coins. Mutinynet
defaults to `https://mutinynet.com/api`; elsewhere name one with
`licash-web-serve --chain URL` (`chain` in `/config.json`) or in Settings,
Network, Bitcoin, which comes first. A source is checked to serve the
wallet's network (its genesis block) before it is used. The server must
send `access-control-allow-origin: *`, and its origin must be allowed by
the page's `connect-src` (`https:` and `http://*.onion` already are).

Esplora has no compact block filters. The wallet reads them from a
block-dn server, as the Android app does, and fetches a block from the
Esplora only when its filter matches what the wallet looks for: a day away
on mutinynet is a file of filters, not thousands of block requests, and
filters tell the server nothing of the wallet's addresses. The server is
the network's own (`https://signet.block-dn.org`,
`https://mutinynet.block-dn.org`; none on regtest) unless
`licash-web-serve --cdn URL` (`cdn` in `/config.json`, empty for none) or
Settings, Network, Bitcoin, "Block server" names another ("default", a URL,
or empty for none, as Android's setting). Nothing kept is the default, so a
wallet made before the setting existed uses it; a server that is down,
serves another network, or is behind the block asked for is not used for
that block, and the wallet reads it whole, several blocks at a time, in
slices of 36 blocks between its other work; the progress is shown, and the
wallet stays usable meanwhile. A request to the block server is given up on after 20 seconds (a file of 2,000 filters is about half a megabyte), and a server that does not answer or fails (5xx) is left alone, the blocks and the Esplora's hash pages read, for 30 seconds, twice as long each time it fails again, to 10 minutes; it is asked again after, and one answer resets that. Changing the setting or reloading the page asks it afresh. Filters are read a file of 2,000 at a time
while the wallet is 100 or more blocks behind, and one by one near the tip,
where those of the last 6 blocks are never kept. The server is trusted for
the chain as the Esplora is: a lying filter can hide a payment, not invent
one. Each block fetched on a match is checked against the filter that
matched it (the filter must hold every output script of the block), and a
server whose filter does not is not used again until the page is reloaded.
The same server's headers give the blocks' hashes, 80 bytes a block in a
range of up to 2,000, in place of the Esplora's pages (ten blocks and over
4 KB each): they are used only if each links to the one before, the first
follows the last block the wallet took from them, and the last is the hash the
Esplora gives for its height, asked once a slice. A run that is not so is not
used for that slice, and the Esplora's pages are read: the hashes are exactly
as trusted as the Esplora's.
It must send `access-control-allow-origin: *`, and its origin must be
allowed by the page's `connect-src` (`https:` is).

Once caught up, each round also asks the source for payments waiting for a
block at the on-chain address Receive shows: the fallback address handed
out and not yet paid (normally one). They are shown as "waiting for a
block" and never spent. A payment to any other address the wallet watches
(the 20 past the last handed out, for a wallet restored from its words) is
not asked after; it appears once it is in a block, which the scan looks for
on all of them.

A web wallet does not look at Bitcoin until asked to: no request goes to
the chain source, and the Connections sheet has no Bitcoin row, until a
Bitcoin code is shown in Receive, a restore names a block, or "Reset chain
state" is used. The first of these checks that the source serves the
wallet's network, then starts looking from the block named, else the
current one (never from the first block, however old the wallet is). A wallet restored from its
words watches every address its earlier copy could have handed out, but
sees payments only from the block it starts at: to find coins received
before the restore, name a block to look from when restoring, or use
"Reset chain state" with a block. How far it looked is saved after each
batch of blocks, so a closed page resumes where it stopped.

## Nostr

Relays are reached from the worker over the browser's WebSocket, with
licash-nostr's protocol code (announcements, gift wraps, paging) built
without its relay client (`apps/web/core/src/relay.rs`). Nothing stays
connected: a look or a publication connects, asks, and closes. Messages
and the bytes one look takes are bounded as the native wallet's are; a
relay that asks for authentication (NIP-42) is answered with the mailbox
key.

Relays used: those the trusted hubs name for mailboxes, the deploy's
`--relay` ones (`relays` in `/config.json`), and the network's defaults
(none on Regtest). A page reaches `wss://` relays, and `ws://` ones only
on a local host or an onion service. The server's `connect-src` allows
`wss:` and `ws://*.onion`; a `ws://` relay on a local host needs `--connect`.

What is kept: nothing but by the wallet itself. A payment taken is
recorded as received (so it is never taken twice, from any relay, after any
restart), and one to mail as a delivery (`due`, `mailed`), tried again with
a growing delay until a relay takes it or its hub's days to keep it pass.
The mail already dealt with, and the providers found, are in memory only.

## Where it keeps the wallet

In the browser's origin private file system (OPFS), through SQLite:

- `licash/wallet.sqlite`: the wallet's database, as on Android, but
  without its seed.
- `licash/web.sqlite`: the entropy of the recovery words (the seed, for a wallet made when they were 24, which has none now), sealed with the password (Argon2id, then
  XChaCha20-Poly1305 bound to the format and network), and the settings
  kept beside it (the chain source, the filter CDN, the birthday).

| Found at start | Shown | What it proves |
| --- | --- | --- |
| neither file | Welcome | nothing kept here yet |
| sealed seed, wallet or not | Unlock | ours; an interrupted create resumes on unlock |
| wallet without a sealed seed | Restore with your recovery words | the seed was never sealed, or lost; the words bring it back, nothing lost |
| a `web.sqlite` this version does not read | the problem, and Erase | nothing is written over; only Erase removes it |

Nothing is deleted or written over except by "Erase this wallet from this
browser", which asks for the word `erase` to be typed. Restoring with the
The recovery words over a kept wallet reset its password, if the words are that
wallet's; other words are refused.

Where OPFS is missing (Tor Browser, private windows, some Firefox
versions), the wallet lives in the tab's memory only, and says so: "Not
saved". Closing the tab loses what only it held.

One tab at a time: a second tab of the same origin is refused (a Web
Lock), as two live copies of a wallet can lose money.

A wallet of a build before value notes (schema 7) does not open. Unlocking
it with the right password then leaves the wallet closed and the state
carries `upgrade` (what `licash_wallet::upgrade_summary` read of the file:
its coins on Bitcoin and cold storage kept, its notes, contracts not
ended and what is under way given up), as the desktop's does. Only
the view's "Keep the coins, give up the notes" (the `give_up_notes` call,
confirmed a second time when more than notes is given up), never an unlock,
gives the notes up. It first keeps the old wallet in the origin's files as
`licash/wallet.sqlite.before-value-notes/<UTC time>/wallet.sqlite` (the
wallets of its extra codes beside it, moved there), for a build before to
read, and refuses before changing anything if the files cannot take it. The
page also saves the old file as a download. Then the wallet is rewritten in
place and opened. The wallet that results has no hub (its hubs are dropped
with its notes), and it still looks for payments: the scan reads the chain
with no hub and finds coins paid to its fallback addresses and those it held.
Silent payments are found once a hub is added, as only a hub serves their
tweaks; Receive's Onchain tab says so while there is none.

## Storage the browser may delete

Safari may delete a site's script-writable storage, the origin private file system the wallet is kept in included, after 7 days of Safari use without a visit to the site (webkit.org/tracking-prevention). A site installed as a web app (Add to Dock on macOS, Add to Home Screen on iOS) is exempt, and `navigator.storage.persist()` is granted mainly to those. The page ships a web app manifest (`manifest.webmanifest`, `display: standalone`, icons) so it can be installed.

The view asks the browser (`storageRisk`: `persisted()`, the standalone display mode, whether it is WebKit):

- In a Safari tab, while the wallet holds notes, bitcoin onchain or a contract, Home and Settings show a notice that cannot be dismissed: Safari may delete the data after 7 days without a visit; install Licash and keep a backup. It says more with a contract, and links to Backup.
- Opening a contract where the browser has not promised to keep the data: the core refuses with `storage_not_kept` unless the call carries `storage_risk_accepted: true`. The view asks first, in a sheet (what is lost: the data a contract is watched from, which a forced close under way needs; in Safari, the install hint), and "Open anyway" asks again with the flag.

A contract restored from a backup file is held as Android's is: its Close fails with the hold (`close_contract` without `confirm_unused`), the sheet says it in Android's words and offers "Backup is the only copy: close", which asks again with `confirm_unused: true`, the one word that no other copy closed it or started closing it. Force close confirms by itself: before signing the request the wallet looks for one pending at its chain source, which cannot find one that never reached that source or left it, so force close only when no other copy closed or started closing the contract, else continue from that copy or a newer backup.

A contract in a tab is watched only while the tab is open. The sheet before opening one says to keep the tab open until it is ready and to come back now and then, with no date (what happens otherwise, and exits, behind its (i)); while it is set up, the Fund page and its card say closing the tab pauses it; once open, its detail says the date and time to come back by (its request's `request_by`, the block only in advanced mode). The recovery words do not restore a contract: while the wallet holds one, Backup says so, and a backup file does. A trouble the core tells on the Bitcoin connection, such as "Contracts aren't watched: no chain source", is shown whole in Settings, Network and in Connections.

A contract's opening garbles its instances in workers of their own (`garble-worker.js`, beside the wallet's worker). Before an opening begins one is started, and if none starts (its script not found, as under a deploy replaced beneath an open tab, or blocked by a policy or the network, or no word of it within 30 seconds) the opening fails at once, saying a garbling worker did not start and to reload the page, as other refusals do; a worker that stops later is dropped and the next job starts another.

## Contracts while the tab is closed

A contract is watched only while the page is open. One not opened before its deadline (`contract_safety`'s `request_by`) ends on its own: the hub's default close returns the collateral to the hub and leaves her notes at the hub, unprotected. A forced close she started needs the page open until its windows pass, or money can be lost. The view says so (`watchesClosed` is false), in notices whose glyph alone is red: the contract sheets say it, a contract's card says "Open Licash before" when its deadline is near and no exit consent is given, and a banner on Home and the contract page says "Keep Licash open until block X" during a forced close, while the browser asks before the tab is closed. What needs her is also notified while the page is hidden, if notifications are allowed. A payout whose provider sent its coin is warned of the same way when its claim deadline is within 12 blocks (Android's `nearing`): "An onchain payment must be claimed by block X, or it fails. Open Licash with a connection to claim it.", told once per payout (`licash.warned`), from the details of the payouts under way (`details`), as the exit notices are (`licash.exits-told`), so neither is repeated after a restart. The first time a wallet is open on Home, a sheet asks once whether to tell of payments (Android asks the same at that point): its "Allow" asks the browser in its own click, as browsers permit only that, and "Not now" puts it off for good (`licash.notify-asked`). It is not shown where the browser has decided or has no notifications. Settings keeps the switch.

## Backups, folders and sharing

After "Create wallet" in a browser that keeps the wallet (OPFS), the page says "Wallet created, Back up your wallet", as Android's: the recovery words first, then the Hub backups switch with its price, then an optional Backup folder where the browser can write to one, and Later, which reads Continue once the words were shown. Where the wallet is in the tab's memory only, nothing survives the tab: the words are required, with the same switch under them.

The recovery words sheet is Android's: the words, the wallet birthday under them, and Copy words past a second warning; the copy is the words and a `birthday BLOCK` line, which Restore reads back into its birthday field. That sheet (`Phrase`) is the one view of the words: Backup, the first run's Back up your wallet and the vault pages all open it, and where the wallet is in a tab's memory the page before the hub asks only that it was shown.

A contract's terms are one sheet, as Android's `Choosing` (`ChooseSheet` in `choose.tsx`): Home's offer, a coin's sheet, Send, Move and a hub's page (`ProtectSheet` in `vaults.tsx`, which asks the quote and carries paying with notes, `PaidSheet`'s web twin being its second step) all show the same rows, flow picture and buttons (`protect`, `pay-with-notes`, `cash-out-first`). A quote with no range, which no hub sends since fixed terms were dropped, opens no sheet of terms and says so. The "Protect at a hub" page (`vaults-protect`) only chooses the hub, then opens that sheet.

Restore is one page, as Android's `Restore` (`restore.tsx`): Backup folder (Backup files in a browser that cannot read a folder), Backup file and Recovery words as entries (`restore-folder`, `restore-file`, `restore-words`), each opening its own step, with the words field (`phrase`), the birthday (`restore-birthday`), Find backup (`find-backup`) and Restore (`restore`) as Android tags them. A stored wallet whose password is forgotten opens the same page at the words step, which sets a new password.

In Chromium, Settings, Backup, Automatic backup writes the sealed snapshot the core already exports (`prepare_backup`) to a folder the person picks (File System Access API). The folder is `Licash-<id>` inside the one picked (or the one picked, if it is named so); each snapshot is `s-<generation>-<writer>.lcb`, written whole, and the newest three this page wrote are kept (the core gives each a new writer, so which are its own is kept in IndexedDB beside the folder's handle). A write is made when the wallet changed and rested 30 seconds, or 5 minutes after the first change, not within 5 minutes of the last, and not for 5 minutes after a failure; only while the tab is open. The browser may lapse the permission to write: the page then says so and asks again only on a click (Back up now). Nothing is written until a folder is picked; there is none in other browsers (`backupFolder` is false there). Restoring reads such a folder too (Restore, Backup folder, "Choose the backup folder"): the page reads the `.lcb` files of the folder picked and of a `Licash-<id>` folder in it, skips any larger than `backup_file_most`, and refuses more than 4096 entries or more than 128 MiB of files in all, as the desktop app does; no core call is added. Backup files chosen one by one (Restore, Choose the files) are held to the same: at most 4096 files and 128 MiB in all, each at most `backup_file_most` (64 MiB if the core does not say). Sizes are checked before any file is read, so a set over the limit fails with nothing read, and the files are read one after the other.

**Hub backups** (Settings, Backup, "Hub backups"; the worker's `hub_backups`, `set_hub_backups`, `hub_backup_status` and `restore_from_hubs`, over the wallet's own, so the setting lives in the wallet's file) work in every browser, whether or not a folder is picked. The wallet derives their keys from the seed when it is made or unlocked and keeps them in memory, so the wallet's file still holds no seed, and the same words read the backups from the phone, desktop and command line wallets. They are on by default for a wallet made new in the browser, which records "on" when it is made. A wallet from before this that never touched the switch, one restored from its words and one restored from a file with no choice in it write nothing until its owner chooses: Home asks, "Turn on" or "Keep off", and asks again at each start until one is pressed (the host state's `hub_backups_due`); a choice already made, on or off, is kept. The Backup page says "Not on yet" while the choice is due and "On, not saved yet" until a hub keeps a backup. After updating, an existing browser wallet that showed "On" without having been asked sees that notice on Home, and writes nothing until its owner turns them on. The wallet writes a sealed checkpoint of its notes, hubs and keysets, and a record of each of its funded contracts that is not over (the signed transaction graph with the hub's signatures, which the words cannot rebuild, its status, and its recovery once it is past giving up; `licash_contracts::holder::backup`), all readable only with the recovery words, under ids that link nothing, to each trusted hub that keeps backups, and reads one back each day. Each write costs about 2 sats beyond the spend's fee per 32 KiB object at the default terms, kept for 90 days, so about 2 sats a day for each hub. The worker's `round` (`hubbackups.rs`, `hub_backups` in `worker.rs`) first hands the contracts' records to the wallet (`publish_contracts`: skipped where the wallet has no contracts, and a failure is logged and the round goes on with the records as they were; the first export in a page loads each contract in full, so it takes a while), then writes and audits once the look in blocks has caught up (or there is none), at most every 30 minutes, only while the page is open; a failure is logged and tried again later, and each hub has its own random time of day, so most calls do nothing, and a round writes and checks at one hub at most (the others wait for a later round, an urgent change of a contract's record excepted), so that two hubs never see the wallet at once. The sheet shows the switch and, per hub, when it was last saved and whether the last check passed or why it failed. The line also says when a later write was not saved after an earlier one was, and when a contract's record was not saved. Turning it off stops writes and checks; what was written stays at the hubs until they forget it. Restore, Recovery words (keys only) goes on to a step that asks the hubs the wallet has, those the build recommends and those announced (`restore_from_hubs {urls}`) for the newest checkpoint of these words and merges it in (its hubs added, its notes taken and checked, the mailboxes looked through from where it was, and its contract records imported: the answer gains `contracts` and `recoveries` (how many were kept) and `contract_problems` (records refused or whose body no hub gave); a contract brought back is held until its owner confirms at its close that the backup is the only copy in use, unless its recovery came too): the step says what it found, including "N contracts brought back" and that they are held, can be skipped, and "Look for hub backups again" in the same sheet asks again and only adds. A restore from a backup folder or file does not look at the hubs by itself. Not run in a browser by the tests here (they run the same calls natively over a hub in process, and the view's logic).

Where the page has a share sheet (`navigator.share`: phones, some browsers), a payment's hand-over, the backup file, a hub's export for a recovery device, a payment's details as JSON, and an address or request beside its Copy button can be shared, the file itself where the browser lets files be shared; elsewhere, the download and Copy as before.

## Payment links

Android opens `bitcoin:`, `lightning:` and `licash:` links in Send, read as if pasted. Settings, "Open payment links here" asks the browser, on the person's tap and never on load, to open them in this page (`navigator.registerProtocolHandler`: `bitcoin` as it is, the others as `web+lightning` and `web+licash`, the handler address being the page's own with `?link=%s`). A page opened that way keeps the link, takes it out of the address, and opens Send with it once the wallet is open (a locked one is unlocked first). Only those three schemes are taken; a wallet already open in another tab is not reached (one tab holds it), and what is open then is the "open in another tab" page.

Files, as Android's VIEW intent (`handed.ts`, `Handover.kt`): the manifest's `file_handlers` lets an installed page (Chromium) open `.licash` files, read through `launchQueue`; what the file holds decides, not its name: payment JSON opens Send as if pasted, a tar archive (a wallet backup) is never restored by opening it ("That's a wallet backup: it is never restored by opening it…"), anything else says "Not a Licash file: it holds no payment." The page has no share target: a share to a web page is a GET, so the shared text would travel in the page's address and the website that serves it would see it before any script could remove it, and shared text can be a bearer note, which whoever holds it can take; a POST would need a service worker, which the page does not have. Text and files are opened locally instead: pasted into Send, scanned as a QR code, or opened as a `.licash` file. A page installed before keeps its old manifest for a while and may still be opened with `?text=`, `?url=` or `?title=`: they are taken out of the address unread, and the wallet says "Text shared to Licash is not opened anymore: sharing sent it to the website. Paste it instead." A payment the wallet already holds says "Already received" with Android's words, not an error.

## Bearer notes

A secondary way to send and receive, in Send's first step under its "Bearer note" mode (the other is "To someone"): money written as a text and a QR code, which needs no address and no payee online. "Send as a bearer note" asks an amount, shows the fee (up to) and says the risk before it is made; "Bearer notes" lists those made or taken, newest first, each with where it stands (Waiting, Claimed by someone, Taken back, Received, Making, Taking, Failed) and its age, and asks the hubs again on opening and on its refresh button (a failed check is said softly and changes nothing).

Whoever has the text or the code can take the money, so the wallet shows it only while the note waits. Until someone takes it, the maker can open a waiting note from the list and "Take back" (asked first); someone having taken it first is said plainly ("Someone already took this bearer note"). Nothing is taken back automatically, there is no amount cap, and a note never expires.

A note too long for one QR code is shown as an animated code, its frames in turn (`bearer_frames`, `bearer_frame_ms`); Send's scanner reads them until the text is whole ("Reading animated code, 40%") and any other code once, as before. Where the browser has Web NFC (`NDEFReader`: Chrome on Android), Send's scanner also has "Tap phones": held against an Android phone showing a note with "Tap phones to send" on (see [android.md](android.md#tap-to-send-experimental)), it reads the note as an NFC tag and goes on as for a code scanned. The browser asks for NFC on that tap; nothing is read otherwise, and nothing is presented: a page cannot be read as a tag. Reading a phone's emulated tag this way is not yet tried on every phone; the camera and pasting work as ever. Pasted text goes through Send as any payment; a wallet holding nothing, whose Home has no Send, opens it from Receive's Other tab, "Take a bearer note" (beside "Open a payment file"). A note taken shows what it gives, the hub (asked to be trusted first if it is not one the wallet uses) and is taken on a tap; a note of the wallet's own offers "Take back". A bearer note's line in Activity links to the list.

A waiting note can also be handed over as a small code, in place of an animated one: "Small code", under the note wherever it is shown waiting (just made, or opened from the list), leaves the note on the Nostr relays its hub names for mailboxes, encrypted, and shows a short static QR code (one relay makes about 85 characters), its text to copy or share, the relays and until when they keep it. The code holds the secret of a one-off key, made from the note's seed, and the relays (at most two); the relays hold a gift wrap to that key, sealed by a throwaway key, never the note or the code, as they hold mail. Every press leaves the note again, for the same code. The note's own code, text and tap still work and stay the default: a small code never replaces them, and a bearer note never depends on a relay.

Relays learn the network addresses of the sender and of the one who fetches (unless through Tor), when, and that something was left for a key; the hub learns nothing it did not. The code is as good as the money while the note waits: show it as you would the note. There is no fee. Relays keep the note at least 12 days (it expires after 14 days, NIP-40, and its time may be up to 2 days early), and it carries the same 12-bit proof of work as for mail; nothing is deleted early. After that the code finds nothing, but the note still waits, to show again or take back.

A small code scanned or pasted into Send asks nothing of any relay: it names the relays and "Fetch note" asks them, which tells them this device's address. The note fetched is checked against the code (it must be the note whose seed made it), then shown and taken as any bearer note scanned. A relay is named only if a hub could name it (`wss://` of a public host, or an onion service; any on regtest). This browser reaches only `wss://` relays, and `ws://` ones of a local host or an onion service.

## Emptying the wallet

Sending everything and a bridge's "Withdraw all" (the most its account can pay out, its fee within the balance) leave nothing behind. A bridge's withdrawal shows its balance and that maximum, and an amount above the maximum says "At most" and is not sent. What a hub or a bridge holds that is too small to pay out at all is listed on Balance under "Too small to send", each with its exact amount. "Donate" gives it to the hub, or to the bridge's operator, only on a confirmation that shows to whom, the exact amount, no fee and nothing left there, and says it can't be undone; each is asked separately and nothing is ever donated by itself. It is recorded in Activity as a "Dust donation" (a bridge's also in its own account activity), pending until a bridge that could not be reached takes it. A hub or bridge too old to take donations lists nothing, and its funds stay as they are.

## What the recovery words bring back

The wallet's keys. Its balance at hubs (notes) comes back only from a
backup: the one the hubs keep (on for a new wallet), as last saved, or the
encrypted backup or backup file saved by hand. What is under way is only in
the browser's database: erasing its site data loses it. Keep balances small.

## Threat model

A web wallet is as safe as the page that runs it. What it guards against,
and what it cannot:

- **The server is trusted.** Whoever serves the page (or takes over its
  domain or TLS) can serve a page that takes the seed when it is
  unlocked. This is the main reason it is for test networks. Serve it
  yourself, or use the desktop app.
- **Other sites** cannot read it: OPFS and the Web Lock belong to the
  origin. Serve the wallet on its own origin, nothing else on it.
- **Injected script** is stopped by the content security policy (only the
  page's own scripts, no inline script or `eval`; WebAssembly allowed),
  Trusted Types (only the worker's own URL is ever turned into script),
  and the view never writing HTML from data. `connect-src` must allow any
  `https:` origin and `http://*.onion`, as hubs and providers are any, and
  `wss:` and `ws://*.onion`, as relays are.
- **Clickjacking and window tricks**: `frame-ancestors 'none'`,
  `Cross-Origin-Opener-Policy: same-origin`.
- **Device access**: `Permissions-Policy` withholds every capability the
  wallet does not use; the camera is allowed to the page's own origin
  alone, for reading QR codes, and only once asked for.
- **Leaks**: no referrer, no cookies or credentials sent to hubs and
  providers, answers capped in size and time.
- **At rest**: the seed is sealed with the password; the database is not.
  Someone with the browser profile sees the history, and preimages and
  keys of what is under way, but cannot spend without the password or
  the words. A weak password falls to an offline guess: Argon2id slows
  it, it does not stop it.
- **In use**: an unlocked wallet is in the tab's memory; malware on the
  computer or a malicious browser extension with access to the page can
  read it. Lock it when done.
- **Phishing**: a look-alike domain serving a look-alike page. Bookmark
  the address; the onion address is announced with `Onion-Location`.
- **Hubs and providers** are trusted as in every Licash wallet: no more,
  no less.
- **Redirects**: the web wallet follows none. A browser sends a redirected
  request wherever the answer points, a private network's address among
  them, and the page cannot check it as the native wallets do at every hop.
  A hub, service or Lightning Address that redirects fails in the web
  wallet; name its final address.

## Tor Browser

- Onion hubs and providers are reached from the page as any other: an
  `https://` page may fetch `http://*.onion`. Served as an onion service
  itself (`--onion`, `Onion-Location`), the page stays within Tor.
- Relays: a `ws://` relay on an onion service works only from a page served
  by an onion service (`--onion`); from an `https://` page only `wss://`
  relays do, and the network's default relays are `wss://`. Hubs that name
  only onion relays are mailed and read from the onion page.
- Tor Browser keeps no OPFS: the wallet is "Not saved" there. Write the
  recovery words down before receiving anything.

## Building and serving

```sh
apps/web/core/build.sh                 # wasm-bindgen output in apps/web/core/pkg
cd apps/ui && bun install && bun run build.ts web   # the page in apps/ui/dist/web
cargo run --manifest-path apps/Cargo.toml -p licash-web-serve -- \
  --root apps/ui/dist/web --listen 127.0.0.1:8080 --network mutinynet
```

The wasm build needs the `wasm32-unknown-unknown` target, a clang that
targets it, and `wasm-bindgen-cli` of the version in
`apps/web/core/Cargo.lock`. `apps/web/serve/Dockerfile` builds all of it;
`apps/web/serve/README.md` lists the server's flags and headers. Serve it
behind TLS (or as an onion service): browsers give OPFS and Web Locks only
to secure origins.

## GitHub Pages

CI publishes the page from `main` (the `pages` job of
`.github/workflows/ci.yml`) to try it without running a server. It is the
`pages` build (`bun run build.ts pages`): the web build, with the content
security policy of `licash-web-serve` (read from its source) as a
`<meta>` tag, and a `config.json` for Mutinynet written by the job. The
repository variables `LICASH_PAGES_HUBS`, `LICASH_PAGES_PROVIDERS` and
`LICASH_PAGES_RELAYS` (URLs separated by spaces, commas or lines) set its
defaults; with none, the wallet finds hubs and providers on Nostr.
`LICASH_PAGES_CHAIN` names an Esplora API other than mutinynet.com's.
`LICASH_RECOMMENDED_HUBS`, JSON of hubs by network
(`{"mutinynet":[{"url":"https://hub.example.org","name":"example.org"}]}`),
is read when the page is built. A new wallet adds these hubs for its network
while you back it up. The deploy's discovery URLs alone don't grant trust.
Restoring, reopening or upgrading a wallet leaves its hubs alone. In Settings,
Hubs you can find more or remove unused hubs. Share a new address after a
removal: the wallet stops collecting payments at that hub. Without a hub,
Receive offers to add one instead of generating a Licash address, and its
Onchain tab says that silent payments are found once a hub is added while
payments to its address arrive without one.
Unset or empty, none, and a first run lists the hubs
it finds on Nostr; a value of another shape fails the build. The job
runs for a push to `main` or a manual run, after the web wallet's tests
pass, never for a pull request. One manual step, once: Settings, Pages,
Source: GitHub Actions.

Pages sends no response headers of its own, so against a deploy of
`licash-web-serve` it loses:

- `frame-ancestors` and `X-Frame-Options`: only the page's own script
  refuses to render in a frame, which a browser that blocks scripts or an
  attacker who strips it from a copy of the page defeats.
- `Cross-Origin-Opener-Policy`, `Cross-Origin-Resource-Policy` and
  `Permissions-Policy`.
- `Onion-Location`.
- The worker's own policy: a policy in a `<meta>` tag covers the page, and
  a worker's policy comes from its script's response headers, which Pages
  does not set.
- An origin of its own: every Pages site of one owner shares
  `<owner>.github.io`, and with it OPFS. A page of that owner's other
  sites can read the wallet's database.

Whoever can push to `main`, or take over the repository, the Pages
environment or GitHub's hosting, can serve a page that takes the seed
(the threat model above, with GitHub as the server). Use it with test
coins you would not mind losing, and run `licash-web-serve` (or its Docker
image) for more than trying it.

## Tests

The core's own tests run natively (`cargo test --manifest-path
apps/web/core/Cargo.toml`). `apps/web/e2e/run.sh` drives two web wallets
in Chromium against the regtest stack of `apps/e2e`: created under a
password, paid and paying over Lightning, paying each other at one hub,
unlocked after a reload, refused in a second tab, with no content
security policy violation, then hubs and providers found announced on
Nostr, and a payment mailed to a web wallet (by a helper test of
`apps/e2e`) collected, the wallet's code naming its mailbox. CI runs both.
