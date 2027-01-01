# Android app reference

The Licash wallet for Android: the wallet core (`apps/mobile/core`, Rust
over UniFFI) and the light client (`apps/mobile/chain`, Go over gomobile)
under a Jetpack Compose UI.

## What it shows

### First run

With no wallet, the app opens on three slides: Pay like cash, Keep
payments private and Stay in control. Skip goes to the last slide.
Settings keeps the five-slide explanation of digital cash, hubs and
contracts, where Skip leaves the tour.
Its last slide creates or restores the wallet (and picks a test network,
"Use mainnet" going back). It never shows for a wallet already there.
Settings' "How Licash works" ends on "Guide me to a contract"
while no contract is opening or protecting, which sets a contract up as below
even for a wallet in use, until a contract asked for since protects or "Hide
guide" is tapped. With a contract already, it ends on "Done" alone. The pictures are drawn
in Compose, the same shapes in the dark and light themes.

A new wallet is then set up a screen at a time, with nothing else on the
screen (`ui/Setup.kt`), in Home's place:

1. **Back up.** For a wallet made here, before anything is in it: the
   recovery words first, then the sealed backups that hold the balance
   (hubs hold it, so the words alone do not bring it back), each with its
   switch: Hub backups, saying their price, and the phone's own backup.
   Both are on unless turned off here or in Settings, and the page changes
   nothing by itself. Last, Backup folder, optional, for those who sync one:
   its sheet says what it saves, that the folder must sync off the phone and
   that restoring still needs the words, and has no "Back up now" (the first
   backup is written at once). Continue stands out once the words are written
   down, folder or not; "Later" puts it off; Home still suggests the words once
   the wallet holds something. Viewing or copying the words does not
   dismiss that reminder. "I wrote them down" does. This does not verify
   a backup: check the last successful write and that the folder syncs
   off the phone. Restored wallets and earlier installations keep their
   existing reminder state.
2. **Hubs.** A new wallet adds the recommended hubs for its network
   (Mutinynet only for now) while you back it up. If none are available,
   find one on Nostr, enter its address or choose Later. None found on
   Nostr says so for the wallet's network ("No hubs found on mainnet"). In Settings,
   Hubs, you can add more or remove an unused hub. Payments sent to a
   removed hub are no longer collected there. Share a new Licash address
   after removing a hub. Reopening, restoring or upgrading a wallet
   doesn't add recommendations.
3. **Fund.** "Send at least 50,000 sat.": one figure at every hub; under it, from the
   first hub's live terms, where it goes as a flow picture of her side only
   ("You send" on the left; on the right "To spend now", "Back when it ends"
   for the reserve held for her until the contract ends, and the hub's flat
   "Hub fee", so sending more puts more of it into "To spend now"; the hub's
   side is not known before the contract opens, so it is not drawn;
   "Interest comes off the part to spend now." where the hub takes interest on
   her part); folded under "How much to
   send", a bit more than she expects to spend, the contract sized by the
   deposit, room to swap some out later to receive more; the address as a
   QR code with a copy button, and where it stands (Waiting, Seen, In a block,
   Opening contract, Ready), the marks joined by a line. One block is all a
   deposit is said to need, and "In a block" is done once reached; how
   deep it is is under "Details". Nothing opens without a tap: "Open your
   contract" is under "In a block", disabled until then. With notes held
   already, more than a hub's reserve and opening fee, the page leads with
   "Use your balance" instead, the address folded under "Send bitcoin
   instead": the hub's page opens on its protection, paid from the notes
   (a swap provider pays the contract's coin out to the wallet, and the contract
   opens on it by itself once it confirms, as "Opening contract"). Home's
   card for notes not protected says the same while no contract is open.
4. **Open your contract.** The offer on a page of its own, what it is for
   in sight, its exact protected amount under More. A hub refusing for
   want of room says "This hub can't open new contracts right now" and offers
   another hub. "If the hub goes silent", under More, says how long the
   money may take to come back onchain, the sum of the recovery windows the
   hub chose: quiet up to a week, tinted toward the error color up to two,
   and past two weeks in sight with a warning to choose it only if she
   trusts it to stay up. Any of them opens. A hub's
   "Fees and limits" sheet says the same, and Force close says the
   contract's own, as signed.
5. **Opening.** A progress bar and how long is left, kept in sight until
   it protects; under "Details", the step, its confirmations and how much
   was sent so far. "See your contract" opens its page, and Back from there
   is Home. Home's card shows the same bar, with no button: the card itself
   leads back.
6. **Ready.** Said once, with a check drawn and a haptic, and what joined
   the balance to spend beside the reserve, in it too, held until the contract
   ends. Shown at once
   from wherever she is, but Send or Receive, where a line at the top says
   "Your contract is ready" instead. A contract opened without the guide, seen
   turning on while the app is open, is said the same on a page of its own. It is
   announced once: in the app while it is in the foreground, else by a notification.

"Not now" (and the back gesture) leaves for Home, whose step card ("Set up
your contract", where it stands) leads back. A wallet in use is never set up
unasked: one with a hub that holds or ever paid with notes goes to Home as
before, and so does every wallet of an earlier version past its first
funding. Send is grayed while there is nothing to send (no balance and no
contract) and, tapped, leads to the funding with why. Receive says, under
what is paid into a hub with no contract, "No contract yet: what you receive is
held by your hub, not protected.", each time.

Progress is felt and seen: a haptic and a check drawn when the wallet is
made, its words shown, a hub chosen, a deposit seen, the contract opening and
ready; money in, on any screen, is said from the top with a check and a
haptic, and a tap on it opens its line of the history (the history, for
several coins at once), as does a tap on what Receive says it received.

### Home

Home shows the available Licash balance, with onchain bitcoin separate.
When only onchain bitcoin remains, it is the main figure, labeled
"Held onchain". Only available Licash funds count toward the contract
coverage gauge. Tap the amount for **Balance**, which includes pending
amounts and shows the contract coverage, uncovered funds and onchain coins.

**Balance > Empty wallet** reviews outstanding payments, connected
accounts, unclaimed bearer notes, contracts and coins. Opening the page
does not withdraw anything or check a bearer note with its hub. Review
each item separately. Wait for recoveries to finish before spending
their fee coins. Cold storage is not part of this wallet.

Exact sweeps come first: "Send all" for the notes, and "Withdraw all" in a
bridge's Withdraw sheet, which fills in exactly the most the bridge can pay
out now, leaving nothing. What is left at a hub or a bridge that is too
little to pay out at all appears under "Dust", with the exact amount, as
the hub or bridge offers it; old servers offer none, and their funds stay
shown and untouched. Tapping one shows who gets it (the hub, or the
bridge's operator), the exact amount, fee 0, nothing left there, and that
it can't be undone; only "Donate" gives it, once, never by itself. It is
a "Dust donation" in Activity, outgoing with no fee, pending if a bridge
did not answer until a later top-up round settles it. If the balance
changed meanwhile it is refused and the list is read again.

Receive identifies compatible senders. Contract coverage is shown on
Money and on each hub's page, not on Receive.

Contracts of graph 18 and later, the only ones hubs quote and the app opens,
hold no reserve of hers; what is said of a reserve here and below is of
earlier contracts, which the app now refuses.
The balance counts the reserve of each contract whose price is paid (its
funding spending her coin, or buried) until it is over or a forced close
past giving up spends it on fees: hers, on Bitcoin, but not to spend until
it ends, so opening a contract takes only its cost from the total. It is a
row of its own, "In reserve", in its own color (blue) on the bar there,
apart from what contracts cover (green) and bitcoin held onchain (amber). The part of a contract's cap she funded herself counts
as protected too, from its funding's block until her wallet holds the notes
its hub issues for it a few blocks later (her recovery claims them either
way); they are issued in public, so the wallet pays them to itself (a
refresh) as they come, as any notes its hub knows the amount of. A recovery
claims them with the proof they were issued with. A payment
finding too little says the reserve counted is not to spend. Each
contract's reserve is read from its stored terms, never fetched; one this
build cannot read (opened under RISC Zero) is not counted. Balance samples
for Stats do not record it. At its end the reserve leaves the balance until
it comes back, as notes or on Bitcoin.
A payment to someone else under way (to a payment code, or a Lightning
invoice not failed) is out of the balance from the start, its change alone
counted as pending; moves between hubs and payouts on Bitcoin, which may be
to the wallet itself, count until done. Send's "Under way" or "Sending"
result has "See progress", opening the payment's details (a code waiting
for a swap opens that swap), as the history does later.
Amounts in notes are shown, and typed, in sat with up to three decimals
(`12,345.5 sat`), as hubs count them to the millisatoshi; amounts on
Bitcoin, and a contract's cap and price, in whole sats.
The step is, the most pressing first: setting up the first contract, above; the offer
for bitcoin that arrived; bitcoin no contract is offered for, to add; saving
the recovery words of a wallet made here, once it holds something (a
wallet restored, or of an earlier version, is never asked); renewing a
contract ending within two weeks of blocks, unless another at its hub takes
over; protecting what a hub holds beyond its contracts. The rest waits behind a tap: where the money
is behind the balance (a page for each hub, to cash out and protect, and
one for what is on Bitcoin), the history behind Activity (or a swipe up),
and behind its chart button Stats, what the history came to, what a payment
cost and how it was made behind its line, what a word means
behind its (i). Times are said as times, never as blocks; ids, notes and
providers show in advanced mode only. With no hub, Receive offers to add
one instead of making a Licash address, and its Onchain tab says "Silent
payments are found once you add a hub. Payments to this address arrive
without one." with a button to add one. While a new
wallet first catches up with Bitcoin, Home says the step under way in
plain words and how far (each step, block numbers and all, in advanced
mode), the headers this release pins counted as downloaded, then as
stored; once caught up, never again. A dot beside the network shows how
the connections stand (Tor if on, Bitcoin, up once caught up while it
keeps up with new blocks as usual and only behind once 30 s behind or with
no node, each hub as it answered when
last asked, every 5 minutes, and the mailbox's relays as last looked in,
a problem if one holds more than a look reads through (page after page of
500 messages, back 16 days, 64 MB from all relays together), since newer
mail, junk anyone can send, can then hide an older payment, all kept in
memory only); tapped, it says each with how long it took to
answer (Bitcoin's nodes' shortest ping, a hub's fastest answer of the last
minutes, a round trip on a circuit already open, a look in the
mailbox finding nothing to redeem), lists Bitcoin's steps under it while catching up in advanced
mode, reconnects one tapped (a hub asked again, even one the rounds pass
over since it did not answer, the relays looked in, and Tor or the light
client started again keeping what they learned, only while not up and,
for the light client, not while it imports pinned headers; not a hub that
needs Tor while Tor is off), and offers turning Tor off once Tor keeps the app from Bitcoin for
3 minutes (not connected, or no node answering through it, not counting
the minutes importing pinned headers before any node is asked), or says
it is stuck. Notifications are asked for once a wallet
is made or restored, for payments and contracts' deadlines. A hub, or any host, that did not answer is passed
over by what the app does by itself (looking for payments, finishing what
is under way, the inbox, learning what each hub serves) for 30 s, then 1,
2 and 5 minutes while it keeps not answering, rather than waited on again
for up to two minutes with the wallet held; what the user asks for asks
it still, and any answer ends the rest. Looking for payments on Bitcoin
asks every hub it trusts serving silent payment tweaks at once, without
holding the wallet while they answer, and looks in each block with the
tweaks any of them serves: one that lags, is stuck or does not answer
within 10 s of another that served every block asked for holds nothing
back while another serves them, and each of them learns how far the
wallet has looked, as the one asked alone did before.

Protection is offered for a coin at a trusted hub that takes it whole in
the smallest contract it fills, its fee and interest (not its reserve, which
stays hers, in the balance) no more than half the coin: the largest contract first, then the
cheapest. Home says when bitcoin paid to the wallet waits outside the
balance and no protection is offered for it ("N sat not in Licash yet", its card's
button "Open a contract"), and why, as far as the wallet found: none of its hubs
opens contracts, each has one of hers already (or one still closing), the
coin is too little for the least contract, a contract would cost more than half
of it, no contract takes it whole, or the best hub did not answer. Before the
wallet has looked (after a start, until it has caught up with Bitcoin), it
gives no reason. Bitcoin that
the live contracts have room to cover whole (`liveRoom`) is never offered a
contract: its card says to open one with it. It
opens the page for what is on Bitcoin: its amount, where it stands, and
its coins. Each coin's row opens that coin's sheet, which acts on that
coin only: "Send onchain" and "Open a contract", with one line over them.
"Open a contract" opens one chooser: the hub (the first whose live contracts
have room for the coin, else the first, changeable among the hubs that
open contracts), then "Add to balance" or "Open
a contract", one recommended with a line why ("Your contract covers it" when
that hub's live contracts have room for the coin, else a contract when the hub
opens one for it). "Open a contract" goes on in the contract's own sheet for
that coin, and once it is confirmed the hub's page shows (where Home's
"Opening a contract" line leads), with the contract setting up there; "Add to balance" moves the coin to the chosen hub whole, and opens
the move's page, which lists its steps (the coin sent, confirmed, added to the
balance), as a cash-out's does. It warns first if the coin is held back for a
forced close's fees. With no hub to move it to, the coin's sheet says so and
"Open a contract" is grayed. The card Home shows for bitcoin not in Licash yet opens the same
chooser, and the card for a protection offered for bitcoin that arrived does the same:
accepting it shows the hub's page. That
page is always one tap from the balance: its row says "Open a contract with it"
while bitcoin is held and nothing is being added, and the Bitcoin address in
Receive points there. Its rows explain its total, none shown at zero: in the
wallet, of it going into your contract (the coin a contract being opened will
deposit, which the coins list leaves out), kept for fees, being added, change
coming back, arriving. The Balance page leaves out a share (protected by
contracts, not protected) that holds nothing. A payment that finds too little to pay with, in notes or none, while
bitcoin is held or coming, says so in plain words and offers to fix it:
"Add to balance, protected" opens a contract for it first, whenever a hub
opening them takes a coin held (offered unasked, or asked there and then),
and "Open a contract", when none is offered for it,
opens the chooser for the coin she chooses, the largest at first; a coin still on its way gets no button, and with
nothing held, Receive. While protection is being set up, Home says
so instead of how much is protected.

Send shows the current step and the two most recent ones as the wallet
works. Advanced mode adds the time spent on each. A wait for other wallet
work counts toward the total. The hub's confirmation ends a direct payment;
mailbox delivery, when needed, continues in the background. Older payments
are checked on the regular rounds, not as part of paying again.

Every tap answers. A button doing work shows it, with the seconds; a wait
that knows its stage says it beside a spinner with the seconds, and says "You
can leave this screen" where the work goes on without it (closing a
protection, moving a coin: both are carried on by the app, not the sheet); a
sheet that starts work gives the reason in place if it fails. Moving notes to another hub (advanced mode, on a hub's page) opens
the move's line of the history once it starts, so its progress shows until
it arrives. A payment's outcome, a finished action and a switch are felt as a
short haptic, which follows the system's touch feedback setting and asks no
permission, and an outcome's title is announced by a screen reader. Screens
fade and slide a little the way they go, and the steps of a payment fade;
the system's animation setting scales both, or turns them off.

### Fees and Stats

Tap a fee in a payment review or its history for the amount, percentage,
and supplied recipient split. Current direct-payment estimates show base
plus percentage times amount, rounded up like the hub. Payouts and moves
split their fee by who gets it, as quoted or recorded: the hub, the payout
or swap provider, and the Bitcoin network for a payout's claim. Historical
rates or splits that were not saved are identified as unavailable, never
reconstructed from today's terms.

Stats covers a day, week, month, year or all of it, each stepped back to
the one before: the fees paid (with their share of what was sent), the
balance over the period, what came in and went out and how many, each by
way (in Licash, over Lightning, on Bitcoin), and what each way of paying
usually cost and took, the cheapest first, its average a tap away. Fees are
by purpose (sending, moving, refreshing notes, hub backups, protection) and, folded,
by whom they were paid; times are how long each kind of payment, and a refresh,
took. It is worked out on the phone from the wallet's own
records when it opens: nothing is stored or asked of the network, so a wallet
of an earlier version has all its past at once. Fees count once settled (a
payment that failed costs nothing), and the usual is the median. A refresh, which the
history shows in advanced mode only, counts as upkeep. A hub backup's payment has its own line, "Hub backups", after refreshing, counted apart from it and with no time or share.
A payment's time is known only for those done, and the balance is replayed
from when notes came and were spent and coins were found and spent, so it is
about, not exact, around a move from Bitcoin into notes. The notes a swap
brings, and the part of a protection returned as notes, are not counted as
received (the latter is found as the receipt of exactly that amount at that
hub, after the contract was asked for).

How much of the balance was protected on average (all protected over all
held, so a dust balance does not weigh as a large one) cannot be known after
the fact, since coverage is worked out live. The app writes its balance down
as it changes (within a minute of the last, one row; an unchanged balance
once a day), in a `stats` component of `wallet.sqlite` that the first sample
makes: opening, reading or restoring a wallet makes none, so a wallet of an
earlier version has nothing before the first run of this one, which Stats
says, with how much of the period was written down. A sample holds until the
next; across more than a day and a half with a changed balance at the end,
nothing is claimed. The table is in backups and restored with them, but its
rows alone are no reason to write one, and an unreadable `stats` component
(another version, or half made) leaves everything else working.

### Settings

Settings' first page holds the hubs (each tapped for its fees, more added by
address or found on Nostr; one added from those found goes by the name it
announced, kept in the app's settings, in the hubs, the balance and
protecting; its address under it in the hubs), Backup, Network (saying
whether Tor is on, and opening a page with Bitcoin, each step of catching up:
Tor, the nodes, the block headers and filters against the best peer's
height, and the wallet's payments from its birthday, with their progress;
and the Tor switch, with a page of its bootstrap progress, what it is doing,
why it seems stuck, and a confirmed reset forgetting only its state and
directory cache), About (the
version, the storage used and the logs to export) and advanced mode, whose
own page holds the notes, the log, the light
client's settings, resetting its chain state and deleting the wallet.
Tor is off by default, to be quick: a wallet made by an earlier version,
which had it on by default (but on regtest), keeps it as it had it, written
down once at the first launch of this one as if chosen. With Tor off, hubs
and swap providers announced only as onion services are never asked (a
service announcing a clear URL too is asked there), relays that are onion
services are left out, and a hub added at an onion address shows "Needs
Tor" under Network, never asked until Tor is on. With Tor on, the app runs
one Tor client and starts the light client
through it at launch once a wallet is here or its network is chosen (a test
network tapped, a wallet made or restored): a first launch follows no chain.
When a wallet is open, the chain directories of other networks are deleted,
as it never reads them. A wallet made before its client caught up is born at
the block the release pins for its network (regtest: the first), never
scanned from the start.
Its state lives in `files/tor`; an earlier version's, in the wallet's
directory, moves there once (left where it is if it cannot).

Cold storage is available in Settings without Advanced mode. Scan or
enter the extended public key of an external wallet's account (a zpub,
or an xpub with native segwit or taproot addresses chosen), a threshold,
an amount kept and a fee limit in percent (1,000,000 sat, 200,000 and 1% at
first), and an optional wallet birthday (by default the chain's height
then). Compare the full public key and address type against your cold
storage before enabling withdrawals. A withdrawal can start on the next
sync. Each withdrawal is at least the threshold over what is kept: with
less than that at one hub, it waits. On each sync, once the notes exceed
the threshold, all but what is kept is paid out from the hub holding the
most (those frozen for a recovery device, below, neither counted nor
paid out from), through the provider preferred within the fee limit, to an address
of the key never used before, one withdrawal at a time; the page shows
what the key's addresses hold from the birthday (found with block filters),
the next address, and how to bring funds back: send them to a Bitcoin
address shown in Receive.

"Vary timing and amounts" (off at first) makes withdrawals harder to link
to the payments that caused them. Once the notes exceed the threshold, the
wallet draws a wait of 1 to 24 hours and an amount between three quarters
and 39/40 of the threshold over what is kept (less where the fee limit
would not fit under it; with more than half the threshold kept, no amount
is drawn and all but what is kept goes), and withdraws that amount once
the wait is over, the fees never taking from what is kept. The plan is kept across restarts
and syncs, dropped if the notes fall back to the threshold, and drawn
anew for each withdrawal. A withdrawal can still start only on a sync, so
a wallet that is not running withdraws later. Should more than twice the
threshold be held beyond what contracts can recover, the wait is skipped
and all but what is kept is withdrawn, as without the switch (the amount
drawn, if no hub holds that much). Smaller
withdrawals mean more of them, and more in fees. The page shows the
ranges and, while one waits, the next withdrawal and its time. The ranges
are the wallet's own; those set with `licash-wallet cold set` are kept
as long as the threshold, amount kept and fee limit stay the same. The app calls the rail "onchain" ("N sat onchain", "Sent onchain", the
Onchain tab), and keeps "Bitcoin" for the network it catches up with,
its fees and the money itself. How the app looks and speaks, and the shared
parts to build a screen of, are in [apps/DESIGN.md](../apps/DESIGN.md).

## Networks and advanced mode

A wallet is made on Bitcoin unless "Use a test network", on the first
screen, picks signet, Mutinynet or regtest first: a wallet keeps the network
it is made on. Settings shows the backup, the hubs, the tour and About;
Bitcoin and Tor are folded under Network, a problem with them in sight. The Advanced mode switch in Settings turns on
advanced mode: the networks on the first screen, the light client's peers and
its block-dn server, the block explorer transactions link to, the notes
held (contracts that cannot be read hold every hub to no fee until they
can, under Privacy), and how each payment was made: its transactions, block
heights and providers.

### Notes and background work

Like the CLI, the app pays the notes a hub knows the amount of to the wallet
itself (a refresh) as it receives them and on each sync. A refresh costing
more than 2 sat or more than 10% of the notes spent waits, so the hub still
knows their amounts (see [the wallet CLI reference](wallet-cli.md)).
Apart from it, a job every 4 hours or so while
the phone rests (idle, with a network) syncs a round with Bitcoin, so coins
paid to the wallet are found without opening the app. Behind Bitcoin in
sight for more than 15 seconds, or at once when far behind (headers being
imported, or more than 144 blocks to download or look in: a first start,
or days away), the app starts its foreground service, so catching up
continues should she leave it: its notification shows the step and how
far, and it stops once caught up, or after an hour. This is checked every
second in sight, apart from the sync rounds, since Android lets the
service start only then. While catching up, the service holds a partial
wake lock (an hour at most) so the download does not halt with the screen
off. A Lightning invoice the payer may still pay (until it expires and a
minute after, within a day of the last asked) also keeps the service and
its wake lock, its notification "Waiting for a Lightning payment", with a
round every 20 seconds: once paid, the wallet has about 15 blocks to claim
the provider's lock before the payment goes back to the payer, minutes on
Mutinynet, and a payer's wallet waits on that claim. Invoices of an extra
code are claimed as before, in sight or by the periodic job. In advanced mode only, History shows each
refresh as "Refreshing notes", its fee alone, with how many notes went in
and how many it keeps. An amount paid to the wallet's own address is "Paid
to yourself", in every mode, its fee alone shown as its cost. A hub's backup payment is "Hub backup", in every mode: the price that hub asks to keep part of the wallet's encrypted backup, which only the recovery words open, plus its fee for the payment, shown as one cost. The home line tells it in advanced mode only, like a refresh, and no notification speaks of it. The drawing of
any line's notes says how many went in and out and how many of those out it
kept (its change; the hub's fee is one bar, not notes). In advanced mode, a line's "Export as JSON"
shares everything known of it (the line, its details and its notes, each
by its id) for debugging, after saying what it reveals.

## Hubs and payments

The app needs a hub on the same network: `licash-hub run --network signet
--chain URL`, with `--nostr-relay` (or
`--mailbox-relay`) for payments between wallets through their mailboxes,
and `--tweaks` for silent payments: the app's code holds a silent payment
address only if a hub it uses serves tweaks. Hubs make no Lightning
invoices and take no deposits of their own: swap providers announced on
the hubs' relays do. One taking payments for wallets (`licash-swaps run`
with `--lnd` and `--receive`) makes the invoice Receive shows, given an
amount, its node holding the payment until the provider locks its notes to
the app at a hub it trusts, which the app claims. With the amount, a memo
may be typed for the payer, at a provider that puts one in its invoices;
the history shows it, as it shows the description of an invoice the app
paid. One taking deposits on Bitcoin (`licash-swaps run` with `--deposits`)
moves a coin of the app's into notes: moving one to Licash pays that coin whole
to the first such provider the market ranks, tells it of the payment once confirmed, and
claims the notes it locks; the move's details name the provider and its
fee. Hubs take no deposits, so with no such provider announced there is
none to move it with. Nothing is trusted to a
provider, but it sees the amount, the memo and which payments go to one
wallet. Receive says the provider's fee taken.
Receive has a tab each for the Licash address (the wallet's payment code,
as the app calls it everywhere: its hubs, and its silent
payment address), Lightning (asking an amount first) and Onchain (the bare
address any wallet pays, handed out only once asked for), each asking an
amount of its own, none reaching another; the code alone, the
silent payment address alone, a bearer note
to take and a payment file to open are under a fourth tab, Other. A shown
invoice is replaced by "New invoice", which asks the amount again and sends nothing
to the provider: the old one expires on its own. Under a shown invoice,
"Keep Licash open and online until it's paid, or the payment goes back to
the payer.": its payment waits on the app's claim (see background work
above), as on the web and desktop apps.
Once a swap provider announced on the hubs' relays takes donations
(`licash-swaps run` with `--lnd` and `--lnurl-url URL`) at a hub of the code, Other also
offers a donation address: a static LNURL any Lightning wallet pays, again
and again, while the phone is offline, the provider paying each donation in
notes at the code's hub, less its fee. Once shown, its provider and code
are kept and shown again, even unreachable, as an address handed out stays:
the code while all its hubs are trusted, hubs added since or not; another
takes its place only once it takes no more donations, or has failed to for a
week while another can. Where the provider serves Lightning Addresses, the
address is also shown and copied as one, `NAME@HOST`: registered at the
provider once shown, and the first time resolved as payers resolve it, it
is kept and shown from then on with that provider. Where a new name costs
something there, Receive offers "Get a Lightning Address (FEE)" instead,
paid in notes only on that tap, at most the fee shown plus the hub's, and
once however often tapped; a name registered already (another install or
a restore) is shown unpaid (the QR code keeps the
LNURL, which payers reach without the name). A way not open says why, grayed
out in Other (no hub or provider taking Lightning, no hub indexing silent payments,
no provider taking donations, or still looking for one). Tapping a hub in Settings lists its fees. Silent payments
before the first block the hub indexed are not found; payments to the
fallback address are, from the day before the wallet was made, with or
without a hub: a wallet with no hub looks for these alone.

Send pays Bitcoin addresses and silent payment addresses from notes too (a
`bitcoin:` code at its `sp=` address first), through a swap provider paying
out on Bitcoin (`licash-swaps run --chain URL`) announced on a relay a hub of
the app names (`--nostr-relay URL --announce-url URL`); a hub's page, behind
the balance, cashes out notes there to an address that way, all of them or
an amount chosen. A `licash:` code is paid in notes only, through a swap to
a hub it names if the app trusts none. A code's memo
(`memo=`) shows as "For" before paying, and its reference (`ref=`) as
"Reference" in place of the note field: it is sent as the payment's note,
nothing typed with it, and a hub keeping no notes refuses it, nothing paid.
The web and desktop wallets show them the same way. A `licash:` code that
names no amount also offers "Send all" under the amount: all the notes at the
one hub of the code the wallet trusts and holds most at (never a swap), the
amount calculated to the millisatoshi after the fee for a payment without
change. When the notes cannot be spent together, a smaller whole-sat
payment can leave a remainder. The review shows the hub and, when known,
what will remain available there. It
is reviewed as any payment, held to the amount and fee quoted, and refused
with nothing paid if the notes or the hub's terms changed. The web and desktop
wallets offer it too (`pay_all_quote`). Lightning invoices carry their amounts
and have no "all". An amount outside what providers
pay out says so with the one bound it passes ("The smallest onchain payment is
5,000 sat."), with a button to use the nearest amount allowed, raised to the
least or lowered to the most, if the notes held pay it; the amount step says
the smallest once it is known. The core refuses it as a typed `OutsideRange`
carrying the widest range the providers asked pay out. A payout's lock is
quoted to expire where the wallet's contracts at the hub still protect its
refund; where no lock the provider's coin fits can be, the core refuses as a
typed `ContractEndsSoon`, and the app says "Your contract at HUB ends too soon
for this. Renew it first." with a Renew button, in place of the review. A
payout that fails otherwise says one sentence and Try again; the core's reason
is shown in Advanced mode only.

When a provider cannot quote a payment, or the amount is out of range,
Send can offer a direct onchain transfer if the wallet has coins. It keeps
the address and shows the fee and difference from the requested amount.
One whole coin goes to that address minus the fee, with no change. Never
use a different amount for a recipient that requires exact payment.

A coin sent whole that is in no block yet, and a deposit's refund on its
way ("refund ... on its way"), offer "Speed up" in their details
(`ui/SpeedUp.kt`). A sheet first shows "Fee now", "New fee" and "Arrives",
read at the fee the chain estimates then; the button makes it again at
exactly that fee. Waiting costs nothing, so nothing presses. A sent coin's
line is a new one afterwards (its id is the new txid), so the details close.

Payouts and moves on Bitcoin claim their coins by the taproot key path when
the provider (or hub) names the `cosign` feature: the app and the provider
sign the claim together (for a payout, the app telling it the preimage
directly), so the
claim shows on Bitcoin as a single signature, none of the swap's script,
hash or preimage. Should that fail, the claim is by the script, as before.

A Lightning Address (`name@domain`) or an LNURL-pay code (`lnurl1…`, with
or without `lightning:`) is paid as an invoice its payee's service makes: the
app asks the service what it takes (over HTTPS, or HTTP to an onion service,
over Tor when on), asks for the amount chosen within it, and pays the
invoice only if it asks exactly that amount, on the wallet's network, and
commits to what the service showed. Only paying: no LNURL withdrawals,
comments or success messages.

Lightning invoices are paid the cheapest way found (swap providers in the
order the market ranks them, see `docs/wallet-cli.md`): through a swap
provider announced on the hubs' relays that pays invoices from its own node
(`licash-swaps run --lnd URL --lnd-macaroon FILE`) for a lock of notes at a
hub holding enough. The confirm screen names the provider and says how long
the sats wait should it decline or fail the payment: they return only once
the lock expires, about a day or more.
The app records the provider with the lock and asks it again on each round
until the payment settles, so one interrupted before the provider heard of
it is still made. In advanced mode, "All providers" lists every way to pay
it, to choose another. Before locking, the app asks the chosen provider
whether it would pay the invoice; one declining is skipped for the next
ranked, and kept last by the market for a minute, doubling each time it
declines again, up to an hour. An invoice of a provider's own node
that it pays in notes waits about half a day at most, not a day or more.
Receiving, the app prefers a provider that pays its own invoices to the
wallet's hub in notes, if it costs at most 1% of the amount and 100 sat more
than the cheapest.

A code naming no hub the app trusts, but saying where to reach the payee's,
is paid there in notes once the owner agrees: the hub proves it is the one the
code names, a swap brings notes there from a hub of the app's, and the payment
shows its fees for review first. What the swap brought past the payment stays
at that hub, shown apart behind the balance, as not in it, where adding the
hub counts it. A swap is tried from each hub of the app's holding enough,
the most first, through providers announced on its hubs' relays or the
payee hub's. Its fee may be above what a swap usually costs (1% and 100
sat), then marked "High fee" on the review. Should none be found, it says
so ("no one can move it there right now") rather than that the balance is
too small.
A swap of notes is of point locks only: the app asks only a provider and hubs
that name `point-locks`, and none else is tried. It claims the provider's lock
protected where a contract of graph 21 or later of its is at that hub, and on
trust, as a hash lock, where it has none.

Payout deadlines are checked for every pending payout, independently of
the ordinary progress display limit. A payment to a payment code is done
once its hub releases it, kept there for the payee, who collects it at the
hub and tells the payer so through it. Its fee includes what the hub asks
to keep it (2 sat in all by default, its regular fee counted). One not collected within an hour,
or that its hub does not keep, is sent to the payee's mailbox by the app
in the background: the periodic job runs while any is on its way. The
wallet file records where each stands; a `deliveries.json` left by an
earlier version is no longer read.

A payment to a code naming no mailbox (a separate code, say) is also
handed over by the payer: "Share file" shares it as a `.licash` file (the
payment's JSON, plain text, of type `application/vnd.licash.payment+json`),
"Share as text" as text, and a QR code shows it if short enough. A sent
payment's details offer "Hand over again" once done. The payee's app opens
the file, from a file manager or a chat (it offers to open any file, as
Android knows no type for a `.licash` name and a chat such as Signal opens
one with no type nor name, and takes one shared to it), and takes the
payment as one pasted, at the wallet's own code or at the separate code it
pays, whose line it then is. No app is the default for such a file:
Android lets none claim a file name's extension, and "Always" for an
unknown type would open every such file in the app. Receive's "Open a
payment file", in the Other tab, opens one with the system's file picker,
for where no app offers to open it (a file dropped on an emulator lands
in Downloads, opening nothing). It tells what
a file holds, not its name: a backup (also `.licash`, a tar archive) is
never restored by opening it, and anything else is "Not a Licash file". A payment the wallet holds already, collected at its hub before, say, is
"Already received", nothing gone wrong.

Paying a code, a note may be typed for the payee, and "Share my address"
(off by default) tells them who paid, proved to them alone: both sealed
for the payee, the hub and relays reading neither. A hub that would not
keep a note with a payment refuses it, nothing paid, and the app offers
to send it without the note. The history shows a payment's note, and its
details who paid: a contact, or a code to save as one. A payment made to a
contact's wallet, or by one whose shared code is a contact's, says "To" or
"From" that contact on its line.

A contract is told as one story in the history: the coin that paid for it keeps
its line (its details say "Spent on a contract"), and "Contract" is what it cost (its price
less the reserve, which stays hers), its details saying the reserve ("Reserve,
stays yours", read from its stored terms) and the part of the coin that went
into her balance ("Into your balance"), listed from the start of its opening ("Being set up" while it is
opened, Home showing its steps instead, then confirming until its funding
is in a block; failed with why if given up before its funding was signed,
nothing taken, or if its funding can never confirm). The rest of the coin, issued back
as notes once its funding confirmed, is no line of its own: the contract's
details say it. Then "Contract closed", what it paid back to the
wallet's Bitcoin (closed early with the hub, or forced closed), from the
contract at its hub, rather than a coin received.

Receive, showing the Licash code, says which identity it is of, in a chip above it, and lets the user pick another: the
main one (the wallet's own code), or an anonymous identity, a separate
code made there under a name only the user sees, the sheet staying open
with the seconds counted while its hubs are asked. A separate code has keys of its own, derived from the seed by its
number, and names no mailbox, so no one can tell it belongs to the wallet
or to another of its codes: two pseudonyms posted online share nothing.
What it is paid is collected with the wallet's payments, from the inbox
of its hub (which keeps a payment there for the time it tells, four years by default; after that the payer
still holds it and must hand it over), and paid on to the wallet's own
code after a delay of between 1 and 30 minutes, a different one for each
payment, less the hub's fee: an amount below that fee waits for more. The
history shows each payment at the code, named "To" it, its fee
that of moving it to the balance. A Lightning invoice needs no identity
for privacy: it is always asked through the wallet's own, whichever
identity the Licash tab shows, and the swap provider is asked to pay a
one-time address, never the wallet's reusable one. There is one address
per request, derived from the seed and a number the wallet stores, so a
wallet restored from the seed derives them again and finds what they were
paid; one restored from an older backup may take a number again and so
reuse an address (no funds at risk, only the link it lets the provider
draw). A Lightning Address or a donation link stays tied to its reusable
code.
"Share my address" may share a separate
code instead ("Share as"). Each code is kept in a wallet file of its own
beside the wallet's (`wallet.sqlite.codes/`), deleted with it, outside
the state bundle and the automatic backup: a wallet restored from either
makes the files again, and one restored from the seed shows no separate
codes until made again, numbered as before. Over Tor, each payment taken
and each payment on runs on a circuit and connection of its own (see
below), but a hub can still link a code to the wallet by the amount paid
on and its timing, more easily when payments are few.

### Tap to send (experimental)

Off unless turned on in Settings, Advanced, "Tap phones to send". The
sender's phone, showing a waiting bearer note (just made, or opened from
Bearer notes) and in sight, presents it over NFC as a read-only NFC Forum Type 4
tag (host card emulation, the NDEF application `D2760000850101`, the
phone unlocked): one NDEF URI record, the note's full text as it is, never a small code. It does so
for 5 minutes at most and until the note is read once, nothing otherwise;
opening the note again presents it again. Once read, it says so and asks
the hubs every 5 seconds, for a minute at most, whether it was taken.

The taker's phone, on Send's scanner with the setting on, reads it and
shows it as a bearer note scanned: what it gives, then taken on a tap.
Any reader of NDEF tags reads it too, a browser with Web NFC included
(see [web.md](web.md#bearer-notes)). Nothing goes through a hub's inbox or
a Nostr mailbox, and there is no Bluetooth: making and taking the note
are as for any bearer note, both phones online.

The note is money in the clear: whoever reads it, or listens to the tap
from close by, can take it, as whoever sees its QR code can. A tap that
fails loses nothing: the note waits, to show again or take back. The
"Tap phones to pay" of earlier versions (the payee presenting its code,
the payment handed over by Bluetooth) is gone, and its setting is not
carried over.

### Bearer notes

A bearer note is money in text: whoever holds the text can take it, with
no account or address on the other side, and it has no cap and never
expires. It is a secondary way to send, for when the other person has no
code to scan. It is in Send's first step, in its "Bearer note" mode (the other is "To someone"): "Send as a bearer note" makes
one (an amount, the most the hub charges, and a plain warning first),
and "Bearer notes" lists the ones made or taken, newest first, each with
its amount, where it stands (Waiting, Claimed by someone, Taken back,
Received, Making, Taking, Failed and why) and how long ago it was made.
A line of the history for a bearer note opens the same list.

A note is taken by pasting or scanning it in Send's first step. A wallet
holding nothing has no Send on Home, so Receive's Other tab has "Take a bearer note"
beside "Open a payment file": it opens that step, with Receive behind it.

The note is shown as a QR code, Copy and Share. One too big for a still
code is an animated QR code (a loop of frames, each shown 200 ms, in the
UR format): keep it in view until the reader finishes. Send's scanner
reads those frames in any order and says how far it is ("Reading animated
code, 40%"); pasting the text or opening a shared link works as well.
Taking one shows what it gives less the hub's fee, and asks first if its
hub is one you don't use yet (taking adds it).

The risk is the point: until someone takes it, the money is in limbo, and
anyone who sees the code or text can take it. While it waits, you can take
it back from its entry in the list ("Take back", confirmed); if someone
took it first, the app says so. Nothing is taken back by itself, however
old the note is. The app asks the hubs whether a waiting note was taken
when the list opens or is refreshed, and in a round at most once an hour,
so its line in the history turns done once someone has taken it.

A waiting note can also be handed over as a small code, in place of an
animated one: "Small code", under the note's code (just made, or opened
from Bearer notes), leaves the note on the Nostr relays its hub names for
mailboxes, encrypted, and shows a short static QR code (one relay makes
about 85 characters), its text with Copy and Share, the relays and until
when they keep it; "Back to the full note" returns to the note's own code.
The code holds the secret of a one-off key, made from the note's seed, and
the relays (at most two); the relays hold a gift wrap to that key, sealed
by a throwaway key, never the note or the code, as they hold mail. Every
press leaves the note again, for the same code. The note's own code, text
and tap still work and stay the default: a small code never replaces them,
and a bearer note never depends on a relay.

Relays learn the network addresses of the sender and of the one who
fetches (unless through Tor), when, and that something was left for a key;
the hub learns nothing it did not. The code is as good as the money while
the note waits: show it as you would the note. There is no fee. Relays
keep the note at least 12 days (it expires after 14 days, NIP-40, and its
time may be up to 2 days early), and it carries the same 12-bit proof of work as
for mail; nothing is deleted early. After that the code finds nothing, but
the note still waits, to show again or take back.

A small code scanned in Send's first step, or pasted, asks nothing of any
relay: it says which relays it names, and "Fetch note" asks them, which
tells them this device's address. The note fetched is checked against the
code (it must be the note whose seed made it), then shown and taken as any
bearer note scanned. A relay is named only if a hub could name it
(`wss://` of a public host, or an onion service; any on regtest).

### Connected apps

Settings, "Connected apps", keeps accounts at NWC bridges
([docs/bridge.md](bridge.md)), for apps to pay and be paid through Nostr
Wallet Connect. While there is none, "Get a Lightning account" has the
wallet choose a bridge itself, after saying what a bridge is (custodial:
what it holds rests on its operator's word): the one it has an account at
already, found first after a restore; else the best of the open bridges
announced on the relays the hubs name and the default ones, at a hub you
use when it can, else the lowest fee. It keeps the one chosen and opens
its page; those reached over plain HTTP across a network are left out
([docs/bridge.md](bridge.md#how-a-wallet-chooses-a-bridge)). "Use a
specific bridge" adds one by its URL instead, with the pairing code its
operator printed if it is its owner's only; one of plain HTTP across a
network only with "Allow plain HTTP" turned on. Each bridge's page shows the
balance in sat, tops it up from the hub holding the most or withdraws to
it (the withdrawal shows the balance and the maximum, "Withdraw all" takes
exactly that maximum, leaving nothing, and an amount above it says "At most"
and is not sent; what is too little even for that is dust, donated from Empty
wallet), and sets the top-up rules (below so much, up to so much, at most so
much a day, the most fee), which each sync applies after moving notes,
a failure logged without failing the sync. An app connected gets a
`nostr+walletconnect://` URI, as a QR code on a screen that cannot be
captured, shown once (its "Copy" marks it sensitive, says other apps can
read the clipboard, and clears it a minute later if it still holds it),
with what it may do (pay, receive), the most one
payment may be and a budget per period; it can be revoked. A bridge with
a public URL gives the account a Lightning Address, which Receive shows
in its Other tab: one named at random (two words and two digits,
`amber-falcon-27`) as the bridge is added, if the account has none yet,
renamed or cleared by a tap. One the account already has is kept, and
bridges added before are left as they are. Its "Zap key" row sets the
Nostr key (an npub, or 64 hex digits) the address takes zaps for, or
clears it: without one, the address takes plain payments only (see
[docs/bridge.md](bridge.md#lightning-addresses-and-zaps)). A key refused
leaves the one set as it was. The desktop app and the web wallet have the
same row. Custodial: the bridge holds what the account does.

Should the bridge's hub stop cooperating, "Freeze and export its notes"
freezes an owner bridge for good and imports its notes; those an open
bridge's operator exported to the app's key there are pasted under "Notes
imported". The export holds the refunds of the bridge's payments stuck on
the hub too, claimable once their locks expired on Bitcoin. They
are never in the balance nor spent: a recovery contract at their hub
claims them only within the cap the app's own notes, locks and funding
leave. They can be discarded, unless a recovery not yet over claims
some, for the operator to unfreeze the bridge; those a finished one
claimed stay, the bridge's no longer.

### Recovery device

Settings, "Recovery device", hands the phone's notes at a hub to a
wallet of the owner's on a laptop or a server that holds a contract there
(`licash-wallet device`, [docs/wallet-cli.md](wallet-cli.md)), so the
phone needs no contract of its own: should the hub stop cooperating, the
recovery device's contract claims them on Bitcoin. The device shows a
pairing code (`device pair --qr`), scanned or pasted here; "Freeze and
export" freezes the hub chosen and makes an export of its notes, and the
refunds of payments stuck there, written to a text file in the app's
cache and shared to the device (never as text: an export of many notes
runs to megabytes, more than Android hands between apps or to the
clipboard), which imports it (`device import FILE`). Frozen, the phone pays and refreshes
nothing at that hub, nor do its own recoveries claim those notes;
it still receives there, and "Export again" hands over what arrived
since, by hand: the device's import only adds notes, so the hub stays
frozen however often it is exported. "Unfreeze" is for once the device
discarded them (`device discard`, refused while a recovery of its that is
not over claims some; once over, it forgets the rest and keeps what it
claimed, which the hub then refuses the phone, one payment failing
before the phone drops them): a note claimed by both wallets is void
for both. A backup from before the
export knows of no freeze; the next backup after it does.

### Tor

Over the app's own Tor client, every operation you start (a payment, an
invoice, adding a hub, a payout, moving notes) runs on Tor circuits and
connections of its own, shared with no other operation's, so a hub or exit
cannot link two operations by their circuit. Background polling shares
one circuit per host, as the inbox's feed is public, and asks for what
the wallet was paid each on a circuit of its own, only when there is
something to take; checking whether a payee collected a payment also uses
a circuit per payment. So that this costs no wait, the app keeps a spare
circuit (with its connection open) to each hub it uses, taken by the next
operation and replaced in the background, and has Tor build a few more
exit circuits ahead. A new circuit to an onion service under load costs a
proof of work. With Tor off, or through an external SOCKS proxy, requests
are not split this way.

Swap providers are looked up on the hubs' relays at start and refreshed in
the background, and while the app is open their terms are asked every few
minutes and kept for 10 minutes, so a quote (moving notes, paying an
invoice or on Bitcoin, receiving) asks no provider: it is made from the
kept terms, in the order the market ranks them. Paying asks the chosen provider again,
alongside the hub, and is refused if its fee and the hub's together rose
above what was agreed (one of them alone may be more, the other less);
should it fail before any notes are locked, the next provider costing no
more is tried. An invoice is offered through providers whatever they ask:
one above what a swap usually costs (1% and 100 sat) is marked "High fee",
the owner's to pay or not. Moves the wallet makes by itself keep that cap.

### Testing against the command line

A counterpart on the command line:

```sh
export LICASH_WALLET_NETWORK=signet LICASH_WALLET_CHAIN=URL
licash-wallet init && licash-wallet hub add HUB_URL
licash-wallet receive             # for the app to scan and pay in notes
licash-wallet receive --onchain   # for the app to pay on Bitcoin
licash-wallet notes collect             # the payments it sent
licash-wallet pay 'CODE' 1000     # pay the code the app shows
licash-wallet onchain scan        # coins paid on Bitcoin
```

## Protection

What this section says of a contract's reserve (paid with its price, back
at its close, paying a forced close's fees) is of contracts of graph 17 and
before, which the app refuses. A contract of graph 18, the earliest hubs quote, has none: the price
is the hub's alone, and a forced close is paid from her own coins on Bitcoin.

A hub's page sets up protection, a recovery contract, at the hubs that open
them (`licash-hub run --contracts`: under the mock authority on regtest,
where such a contract protects nothing, and of genuine programs on signet and Mutinynet).
A contract locks the hub's collateral on Bitcoin behind the notes there, up
to its cap, until its last block to recover in, then closes by itself, its
collateral back to the hub. Its price is paid from one
coin of the wallet's on Bitcoin, spent whole: it pays the hub's
fee, and all the rest of it is the owner's part of the contract, issued back
to her as notes at that hub once its funding is 3 blocks deep (or claimed by a
recovery should the hub never issue it), the hub charging its interest on its
own part only. No change comes back from the coin. The sheet is laid out
the same whatever pays it: a coin on Bitcoin, the smallest a contract takes
whole at first, or, with none and opened from a hub's page, a coin bought
with the balance there. It shows first what the hub would hold protected
once it opens (its cover bar, then in words), then what it is for, which
sizes it (Pay, Both or Receive: the smallest contract that takes the coin, or twice
what is put in and held at the hub, or as much as the coin pays for, the hub
funding the rest at its interest; a choice kept by an older app as Yours or Pay is Pay; the
choice kept once tapped). Then a line each: "Covers up to" (of her part alone,
the hub funding only what makes it a cap: the least, 131,071 sat, or under
512 sat more; a hub may bound the cap by the coin paying, as it announces),
"Lasts", "Cost" and what pays it ("Paid with" the coin onchain, or "From
your balance" the coin bought), then a flow picture (`ContractFlowPicture`,
`ui/ContractFlow.kt`) of where that coin goes: on the left "You send" (the
coin) and "The hub adds" (the hub's part); on the right "To spend now" (her
part), "Back when it ends" (the reserve), "Hub fee" (the opening fee and the
interest), "Network fee" (what is left over, below dust, when any) and "Room to
receive" (fed by the hub's part). Bars are as tall as their amounts on one
scale, none under a minimum, curves run from sources to destinations; each
amount is tagged `flow-spend`, `flow-reserve`, `flow-fee`, `flow-network` and
`flow-room`; one line of what it asks of her, opening the app before the
day it ends to renew; then one button. Under More, a slider
chooses how long it lasts (at first half a year, within the hub's range),
with how long it then protects and the day it ends beside it, a slider asks
any "Protected amount" from her part's to the largest the hub allows for the
coin, in steps of 1,000 sat, its value beside it, chips choose the coin
paying it when several do, the smallest at first, and how long her money
takes back onchain should the hub go silent (in sight above More instead
once past two weeks, with its warning). Why no coin pays any, each short of
the price or beyond what the hub's largest contract takes, is said instead.
With no coin, the coin bought is of what is not protected at the hub, less a
hundredth and 5,000 sat for its fees: its price paid from it and the rest the
owner's part, the cover sized from it as for a coin. Its button, "Protect
for" the cost, quotes it through a swap provider (fees on top, shown before
paying, the coin larger if a provider pays out none that small: the least an
announced one pays out, its minimum risen with fees). Should none pay it out,
the sheet stays open and says why, offering a smaller coin by using less of
the balance, or else to receive onchain. Under More, "Use less of your
balance" keeps the same cover of a coin of its price and a 1,000 sat part,
the hub funding nearly all of it, at more interest; and "Cash out ... to
yourself instead" sends the same coin by hand. Paid as quoted: the
coin quoted must still open the contract quoted, else it is quoted again.
Once the coin arrives, Protect opens on it. The same sheet (`Choosing`) opens from
Home, a coin's sheet, Send, Move and a hub's page, with the same flow picture and
buttons; the hub's page adds paying with notes and cashing out first. A quote
with no range (hubs no longer send fixed terms, so none does) opens nothing and
says "This hub does not let the terms of a contract be chosen". Paying with notes
asks a swap provider, then a second sheet (`PaidSheet`) shows the coin bought, its
swap fee and provider before "Pay". Priced live as the
hub prices it: its cost (the hub's opening fee, flat, and its yearly interest, two rows
of the bar) apart from her reserve, "stays yours". On a hub's page the
button reads "Protect" only when something is not protected that a contract could
cover (at least the hub's smallest contract), else "New contract" (a coin bought
then protects that amount again). "Cash out" is grayed under 512 sat (the least
payout), with a line saying so; the card for notes not protected has "Cash out part" and
"Not now" only, the one "Protect" being the page's own button;
while nothing is in the balance there yet, what its contracts opening will
put in is shown grayed, "After it opens". Its button says "Protect for" the cost, or "Add for"
it when offered for a coin on Bitcoin (titled "Add to balance, protected":
the coin is safe already on Bitcoin, what it gains is being spendable in
Licash). Behind Bitcoin, it is asked all the same: opening waits to catch up first ("Catching up with
Bitcoin first", with a Cancel while nothing is asked of the hub), then
goes on by itself. Adding a coin without protection waits the same way. A hub's "Fees and limits" lists its opening fee ("Flat, the same for any size"), interest, reserve,
"Protected amount", length and "If it goes silent" ("Onchain within ...") a short row each;
a rate under 0.01% is said in ppm there (and in the hub's interest), where a percent could not be read. When the hub's swap providers advertise ways to move money, a "Moving money" group there (and in a found hub's sheet) has an "In" and an "Out" row: the most one moves, its cheapest fee at a reference amount and how many providers offer it, or "None now"; advanced mode adds a row for each rail (Licash, onchain, over Lightning). The found hubs come ranked by the core, kept in that order, each saying "Out up to ..." or "No way out now" under its name. Opening uploads about 250 MB (the garbled instances the hub keeps, 25 MB each) and takes a few minutes, then a confirmation on Bitcoin,
in the background, one at a time, the step it is at shown; several
contracts at a hub, and at several hubs, add up. Each says what it covers
now of the hub's notes once unfolded: what its recovery would claim of them
now, the notes at a hub shared out among its contracts so that together
they recover the most, those ending first served first. Notes still
arriving count as not protected until they settle. The hub's page says how
much of what it holds they protect; what they cover counts as protected,
on Home and behind the balance, where bitcoin held ("Onchain", safe
already) is said apart from what contracts protect, and notes not
protected, with bitcoin held, link to protecting them with it;
what a contract is worth for now (nothing, under the mock authority) is said
wherever one shows. The fees a hub charges as a contract opens there are
the most the app pays it from then on: a hub that raised them since is not
paid, and its notes not refreshed, until the owner approves the new fees,
asked when a payment there is refused for it (old beside new, then paid)
and on the hub's page in Settings. A contract may be closed early with its
hub, never without what it covers: Close says what the hub pays, the notes
held there up to its cap, in one transaction on Bitcoin,
and how much stays at the hub, as the wallet works it out before anything is spent. The close never retires a note worth more than what is left of the cap: first, when that pays more or hides where the notes came from, the app pays them to itself as one note of exactly what the close pays and the change, for the hub's spend fee (10 sat and 1% of it at most), which the sheet shows; the change stays at the hub, unlinked to the close ([value notes](value-notes.md#what-it-assumes)). Should what closing pays drop before the close is signed, it stops and shows the new amount for the owner to close again. Cash out is a separate
action on the hub page and uses a swap provider. Closing with the hub
requires no swap provider. The hub is asked whether anything spent those notes, then
retires them as it signs the fold; they leave the balance as the close is
signed, and the row says it is closing until the fold is in a block. Should
the hub not fold, the app files the same claim on Bitcoin by itself a little
before its request's last block: a forced close on the notes already
claimed. A contract that locks owed to the app depend on, or one too near
its end, is forced closed instead; so is one whose hub does not take a claim
with its fold yet. "Hub not responding?" in a live contract opens the
force close review without Advanced mode. The claim is public and the
wallet must stay online for deadlines. The notes it covers are claimed on Bitcoin
(a note worth more than its cap for the cap, its excess lost) and paid back
there once the hub's window to answer passed. On a test network, the
force close sheet in advanced mode also offers to try a dispute, each off
until turned on, as `contract force-close` does on the command line
([the wallet CLI reference](wallet-cli.md)): "Ask the hub to dispute" (a hub
built for tests of disputes answers that the claim is owed nothing, and
loses to the app's contest), "Overclaim" (notes already spent claimed too,
and left spent) and "Contest anyway" (the hub's answer contested even where
borne out). A hub that answers instead
says what the claim is owed, and must prove it on Bitcoin by a deadline the
row shows: the app checks the hub's proof, challenges one that does not
verify, and is paid what the outcome says. Its publication's
fees come from the contract's reserve, more only once she allows it (see
below); without a reserve the app starts no forced close until her coins
cover it, and a close the hub failed to fold waits in Folding for them. A coin for a challenge's fee, when the wallet
holds none to set aside, is cashed out of notes at the richest hub to the
wallet's own silent payment address through a swap provider. Before she
forces a close, the sheet checks its fees against the rates the explorer
chosen in Settings recommends now (`/api/v1/fees/recommended`, asked over
Tor when it is on): it warns when her reserve pays the claim, or her
largest coin a challenge (from graph 18, her own coins pay the claim, at the
rate of the chain's last blocks), below the least rate relayed (insufficient) or
below the rate to confirm within the hour (tight), says when the rates
could not be checked, and tells of the coin a challenge needs if she holds
none, promising a cash-out for it only from notes at other hubs. It warns,
never refuses. A contract forced closed past giving up reads as ended at
once, whatever its fate on Bitcoin says, and no new contract is offered at
its hub until its recovery is over. The phone proves nothing, and no
root key of the wallet is revealed: the claim's notes are tied to no key
that owns the contract. The contracts are kept beside the wallet's file, made
only once one is asked for.

Coverage uses the actual whole-note recovery selection, not nominal caps:
only settled, unreserved notes of the opening's keyset, at most `MAX_ITEMS` (64) or its
lower signed note limit. Notes are allocated once, earliest deadline first.
Genuine current-image contracts count; unreadable or unsupported openings count as zero. Balance details show the
total number of held notes.

Unfold a signed contract for its locked value, payout-pool and reserve
diagram (what each part is, behind an (i)), and a link to the contract
address in the configured explorer. The claim cap is a limit inside the
payout pool, not extra collateral, shown apart only when it is less than
the pool. Once the contract ended, the diagram moves under Technical
details and says what was locked ("Was locked onchain"), not what is.
Technical details reveal the signed note limit, keyset,
graph version, program identities and the vault's address. Earlier opening
stages show progress rather than guessed signed details.

An unfolded vault shows its id ("Contract id", shortened in the middle) in every
mode, and a tap copies the whole id; the funding transaction (advanced mode),
keyset, hub program and address copy the same way, each saying "Copied"
under its label for a moment.

A forced close unfolds as a timeline of the steps the core lists
(`Recovery.steps`), in every mode: each step in its words, with the block it
is in once done or the block it is expected by while not, and its transaction,
shortened in the middle, copied whole on a tap and linked to the block
explorer when one is set. The path is the core's: the app does not reorder
steps or infer branches, and a lost bitcoin is drawn as a failure. The web UI
says the same words. A core that lists no steps keeps the transactions as rows
in advanced mode.
Answered recoveries show what the hub says is owed separately from the
original claim. Once done, the returned amount ("Back onchain") is the actual
sweep output, said to be the claim with the reserve after Bitcoin fees, not
the original claimed amount. A payout that is the payback transaction itself
(a timeout) is listed once.

Before its request is signed, Cancel closing asks for confirmation and
releases the notes reserved by that attempt. It does not close the contract
or recover Bitcoin; another attempt is possible while the contract permits
it. Once signed, even an unconfirmed request cannot be canceled.

While a contract runs or a forced close is under way, the wallet holds
back, best effort, its smallest coin on Bitcoin of 100,000 sat at least for
a forced close's fees, as a Lightning node keeps a coin for its channels'
closes: it is not offered for a new contract nor added to the balance on
its own, and the Money screen shows it as kept for fees. Nothing records
it: a forced close may spend it, and so may she, by choosing it.

A forced close's claim pays its fee from the contract's reserve, never more
on its own. Of a contract with none, the Closing row and the close notices
say that only her notes come back and that her coins pay the close. Should fees on Bitcoin outrun it, the row says so, a
notification asks her to act, and Allow a higher fee lets her set a total
fee for the claim, the rest from her coins on Bitcoin: it must be in a
block within its window, or the notes it claimed are lost.
A protection ending soon without her consent to exit also tells of the
payments owed to her that only forcing it closed recovers.

That window is the contract's, in blocks: before the forced close's request is in a block, the request's deadline; after, the publication window counted from the request's block (six blocks by default, about an hour on Bitcoin and about three minutes on Mutinynet). The recovery's `publish_by` (`publishBy` on Android) is the last block the claim is safe in, and is null where it does not apply or where an older record lacks the contract's terms. The fee sheet says the time left from the chain's tip, and says that it is not known when there is no tip or no `publish_by`. The notification names a time of day instead of a span, which would go stale, and says the same when it is not known. Once the window has passed, both say that the hub can take back what it claimed and the close fails if it does, but that the claim can still win by getting in a block first. The recovery keeps showing its actual stage and steps, and the waiting request and claim steps show the block they are by, as other steps do.

Advanced settings has a holder-owned recovery planning margin (14 estimated
days by default). An unfolded contract reads the signed terms to show when
its request should confirm. The margin alone authorizes nothing.
A late hub answer remains possible until the holder's timeout wins on
chain, so the margin requires online monitoring and prompt confirmation.

Below it, Exits asks for the holder's consent, given once a contract
protects her notes, with a Bitcoin address, this wallet's own until she types
another. With it, as a contract nears
its end (three days before its request should confirm) and no other
contract at its hub protects her notes there, the app pays those notes out
to that address through the first provider the market ranks within 1% and 1,000 sat,
then closes the contract early. Not paid out a day before, the contract is
forced closed. Without consent, including on upgraded installs and after
a restore (consent is not carried in a backup bundle), nothing is done:
a high-priority notification asks her to act, and Home's step, before any
other, asks for the consent there. Home's step also says a contract that ends
sooner than the margin allows, a forced close that failed, was answered by
its hub or needs a higher fee, so that nothing depends on notifications being
allowed. A notice that could not be shown (notifications or their channel
off) is not counted as told, and is shown once it can be. Revoking stops new steps;
those under way are finished. The consent keeps the exit margin given with
it; saving a new margin gives it again. While any contract protects notes
the periodic job looks every 15 minutes or so, and a disputed forced close
notifies her to keep the app online until its challenge window passes.
A lock of her notes at a hub where a contract protects them expires early
enough for that forced close to claim its refund should the hub never
settle it; a payment needing a later expiry (near the contract's end) is
refused there until a contract lasting longer protects her notes.
A lock paying her whose hub never issues it once told its preimage is
activated on Bitcoin with a coin of her wallet as its expiry nears, if a
contract of hers there can still claim it; that contract is then not
closed early but forced closed, its claim taking the lock's pay branch.
So the preimage of a provider's lock is revealed only where such a contract
claims it, with 15 blocks left at least and its checkpoint found of the
chain the app sees; where her contracts there cannot claim it, the lock
waits and its coin returns to her on Bitcoin.

## Asking to open

Settings, "Ask to open Licash", off unless turned on (`Prefs.appLock`), asks
for the phone's screen lock (its PIN, pattern, password or what the phone
takes for them) as the app starts and when it comes back after a minute out
of sight. Turning it on or off asks for it too. It covers the app with a
screen of its own (`LockActivity`), so that what was being done stays as it
was, and the recent apps show no picture of it (Android 13 on). It guards
what is on the screen: payments, contracts, notifications and backups go on
under it, and a link opened waits under it. The app has no PIN of its own to
forget. On a phone without a screen lock it can't be turned on, and one
removed later opens the app unasked.

## Backup and restore

- **Recovery words**: 12 words (none of a wallet made when they were 24: it opens and spends, and Home says to move to a new one, `wordless`), shown after a warning and the phone's
  screen lock (none asked on a phone without one), kept out of
  screenshots, with a button copying them past a second warning (who can
  read a copy, and paper or a copy kept offline as safest), marked
  sensitive (no clipboard preview), which then says why and how to clear
  the clipboard: other apps can read it, and copying any other text
  replaces them there. The button then rests as "Copied" (the warning is not
  asked again), and the clipboard is cleared a minute later if it still holds
  the copy. The copy is the recovery words and, on a line after them,
  `birthday BLOCK` (plain digits): pasted into the restore's words field (on Android
  and the web), that line fills the birthday and is not a word;
  words alone restore as before. The seed comes from their BIP39
  entropy ([spec/16-codes.md](spec/16-codes.md#the-words); not a BIP39 PBKDF seed, so other wallets do not read them). They
  bring back the keys and the coins on Bitcoin; notes held at hubs and
  contracts only with a backup too: the phone's own, the folder's, the one
  the hubs keep, or the backup file. They are shown with the wallet's birthday, under the words ("Write down the words and the birthday"),
  the first block its payments are looked for from (learned on its first
  scan if not known when it was made); restoring with it scans from there,
  without it from block 1. A restored wallet watches its fallback addresses
  from the first, and 20 past the last one paid, so coins its copy received
  there (a payout to itself, say) are found.
- **Backup file**: everything the wallet holds as of when it is saved (the
  wallet's database, which holds its contracts too, the birthday, the
  instances a contract's recovery needs, contacts), in a checksummed,
  unencrypted tar (format 2: a backup of an earlier format, which kept the
  contracts in a database of their own, is refused) the user saves through the
  system file picker, after the phone's screen lock as for the words. Tor state, proofs made on the phone and the light
  client's blocks are left out. Payments after it are not in it. Restore a
  backup on one phone only: two live copies can reuse one-time recovery
  keys and lose money. A restored contract therefore waits for its Force
  close confirmation before signing a new recovery request, and for the
  user's word on its Close ("Close and receive" fails with the hold, which
  the sheet says in plain words and offers "Backup is the only copy: close",
  asked again with the confirmation; a stale copy asks a fold of notes it does
  not know of, and the hub retires those received since). The phone's
  light client cannot see requests pending at another node: continue only
  when no other copy closed or started closing it, or resume from that copy or a newer
  backup.
- **Automatic backup to a folder**: off until the user chooses a folder (through the
  system folder picker), meant for one a sync app such as Syncthing or
  Nextcloud carries off the phone. From then on, each change worth a backup
  (anything but the progress of looking through Bitcoin) is written once
  the wallet rests for 30 seconds, 5 minutes after the change at the
  latest, at once when the app leaves the screen, once a day if nothing
  changed, and as soon as the folder no longer holds the last one. A
  failed backup is tried again 5 minutes later. The backups are in `Licash-<id>/` in that folder, `id`
  of the seed and network, telling nothing of the wallet; every file is
  written once under a new name and never changed, so a sync app never
  sees half a file nor two versions of one:
  - `s-<generation>-<writer>.lcb`: a snapshot of everything the backup file
    holds, gzipped, but the contract states of 64 KiB or more (each
    megabytes that do not compress), which it names. The newest three of
    the phone are kept.
  - `b-<name>.lcb`: one such state, named by a keyed hash of its bytes,
    written once however many snapshots name it.

  Each file is sealed with XChaCha20-Poly1305 under a key of the seed and
  network, its header (generation and writer included) authenticated: a
  file cut short, renamed or of another wallet is refused whole. A
  snapshot of a wallet without contracts is tens to hundreds of KB. The
  phone records what it wrote in `autobackup.json` beside the wallet,
  before writing, and deletes only its own files no snapshot it has seen
  names, of this phone or another: it reads each other phone's snapshot in
  the folder once, and while one cannot be read (cut short, still syncing,
  of a newer app) it deletes no contract state, the folder growing by each
  state written meanwhile; deleting that snapshot ends it. Contract work
  under way delays a backup until it is done. A folder listing more than
  4,096 entries is not backed up into, and nothing in it is deleted, until
  it lists fewer.
- **Phone's own backup**, on by default (Settings, Backup, Automatic backup, "Phone's own backup"; `Prefs.systemBackup`), whether or not a folder is chosen. Each automatic backup round (the triggers above) also writes the same sealed files, by the same core code with a record of its own (`autobackup-system.json`, `prepare_system_backup` and `system_backup_published`), into `files/system-backup/Licash-<id>/`, which the manifest (`allowBackup`, `backup_rules.xml` for Android 11 and older, `data_extraction_rules.xml` for 12 and newer, cloud backup and device transfer alike) names as all Android's Auto Backup carries: Google's cloud backup, the ROM's (Seedvault), or a phone-to-phone transfer. Nothing else of the app is carried, and the files are readable only with the recovery words. Android runs the backup about once a day and cannot be forced; it restores the directory when the app is installed, before it first runs. The directory holds this install's files alone: a run deletes any other snapshot or blob there (a restored phone's older files), after writing its own. Files are written to a temporary name and renamed. Android skips an app's whole backup over 25 MB, so a run that would take the directory past 24 MiB writes nothing, the last one is kept, and the backup page says so (`Ui.systemBackupProblem`). Turning it off deletes `files/system-backup/` and stops writing it; the first backup page has its switch too. The folder backup above is unaffected and independent of it.
- **Hub backups**, on by default (Settings, Backup, Automatic backup, "Hub backups"; the core's `hub_backups` and `set_hub_backups`, so the setting lives in the wallet's file, not in `Prefs`). The wallet writes a sealed checkpoint of its notes, hubs and keysets, and a record of each of its funded contracts that is not over (the signed transaction graph with the hub's signatures, which the words cannot rebuild, its status, and its recovery once past giving up; `licash_contracts::holder::backup`) (readable only with the recovery words, under ids that link nothing) to each trusted hub that keeps backups, and reads one back each day to check the hub still holds it. Each write costs about 2 sats beyond the spend's fee per 32 KiB object at the default terms, kept for 90 days, so about 2 sats a day for each hub; a hub frozen or asking more than the wallet accepts is passed over. `Engine.hubBackupRound` calls the core's `hub_backup_round`, which first hands the wallet its contracts' records at the chain's tip (skipped when the backups are off or the wallet has no contract, and a failure is logged and the round goes on with the records as they were; the first export in a process loads each contract in full, so it takes a while), in the periodic loop once synced, at most every 30 minutes, off the main thread, logging failures: each hub has its own random time of day, so most calls do nothing, and a round writes and checks at one hub at most (the others wait for a later round, an urgent change of a contract's record excepted), so that two hubs never see the wallet at once. The first backup page has the switch, and the automatic backup sheet shows it with, per hub, when it was last saved and whether the last check passed or why it failed (`Ui.hubBackupStatus`, read with the rest of the wallet in `refresh`). The line also says when a later write was not saved after an earlier one was, and when a contract's record was not saved. Turning it off stops writes and checks; what was written stays at the hubs until they forget it. The restore from hubs is described under Restore below; "Look for hub backups again" in the same sheet runs it again on a wallet that exists. The folder and phone's own backups are unaffected and independent of it.
- **Restore**, from the first screen: from the recovery words, which first look in `files/system-backup/Licash-<id>/` for the wallet's backup (`findSystemBackup`, the core's `find_backup`) and, if one restores, offer it (its date shown, with the same one-phone warning) or "Restore keys only"; none there, the words restore the keys as below. Restoring from it (`restoreSystem`) leaves its files: the restored install's first system backup writes its own and deletes them, so the phone's backup is never empty meanwhile. From a backup folder (with the
- **Restore from hubs.** The order of a restore from the recovery words: the phone's own backup first (above), then a backup folder if the user chooses one (its own entry on the first screen), else the keys alone, which `restorePhrase` makes with the core's `from_phrase`. After a keys-only restore (also the "Restore keys only" button under a phone's own backup) `Engine.lookForHubBackups` asks the core's `restore_from_hubs` (`licash-wallet`'s `Wallet::restore_from_hubs`) over the wallet's hubs plus `recommendedHubs` for the network, not waiting on it: the newest whole checkpoint of all those hubs keep is merged in (its hubs added, its notes taken and checked against their hubs, the mailboxes looked through from where it was, and its contract records imported: `HubRestore` gains `contracts` and `recoveries` (how many were kept) and `contract_problems` (records refused or whose body no hub gave); a contract brought back is held, as a restored copy is, until she confirms at its close that the backup is the only copy in use, unless its recovery came too). Hubs found on Nostr are not asked: the app finds none by itself at that point, so a hub added by hand (Hubs) is asked by a later look. With no hub to ask, nothing is shown. Otherwise a sheet (`HubRestoreSheet`, `Ui.hubRestore`) says "Looking for a backup at your hubs" with Skip, then what was found (the hub, when it was made, notes taken, the balance) or that none was, "N contracts brought back" and, when any is held, one line that they are held until she confirms this is the only copy in use, the hubs of the checkpoint not reached, the problems (those of the contracts with the others), and Look again. Skipping hides the sheet and the result; the merge goes on. The same look runs from the automatic backup sheet ("Look for hub backups again"), and being a merge that only adds, it can be run any number of times: a hub unreachable at first is taken by a later one. A restore from a folder or the phone's own backup brings the notes with it and does not look at hubs.
  recovery words, the newest snapshot that restores whole, its date shown,
  and told when newer ones there do not, as when still syncing, or when
  several phones backed up there; automatic
  backups go on to that folder), from a backup file (its network is
  the wallet's) or from the recovery words (of the network chosen). It never
  lands over existing wallet state; a backup this build cannot carry on
  ("needs a newer version of the app") or one missing a file a recovery
  needs is refused before anything is installed. A backup folder listing
  more than 4,096 files, or whose files would leave less than 256 MiB free
  on the phone, is not looked through.
- **Reset chain state**, in advanced mode, after a confirmation: the wallet
  looks for payments again from its first block and the light client's
  blocks are fetched afresh. Notes, contracts, recoveries and payments under
  way are untouched. Nothing runs on its own: existing wallets see no change
  until a backup, restore or reset is asked for.

## Upgrading from before value notes

A wallet of a build before value notes (wallet schema 7) does not open. The
app then reads what its file holds (`upgradeSummary`) and shows what is
kept (its coins on Bitcoin and cold storage, and its transactions not yet
confirmed, sent again) and what is given up (its notes, contracts not
ended, and payouts, deposits and payments under way), with "Keep the
coins, give up the notes". Only that button, never a start of the app,
gives the notes up: `giveUpNotes` sets the wallet as it was aside in
`wallet.sqlite.before-value-notes/` (with its backup record, for a build
before to read), makes it a wallet of this build, and the app opens it.
Whatever is worth something or under way is given up only after a second
confirmation.

The wallet opened this way has no hub. It still looks in the chain for
the coins of its addresses (the fallback addresses and the coins it holds),
with no hub asked, so coins sent to its Onchain address are found and
counted as they were, and the sync steps that need a hub (learning what
hubs serve, the mailbox, offering a contract, bridge top-ups, bearer
notes and the contracts) are skipped. Silent payments are looked for only
once a hub serving their tweaks is added: Receive's Onchain tab says so,
and the sync's last step reads "Up to date, silent payments not looked
for" until then. A problem left from the failed opening is cleared once
the wallet opens.

## Upgrading from note format v5

A wallet of the release before note format v6 (wallet schema 6) counts its
notes in whole sats, which this version does not read: hubs of v6 count in
millisatoshis and issue notes of under a sat too. As from v4 (below), it
is refused when the app starts and its file left as it is: before
updating, spend or pay out its notes, and let its contracts close, with
the release before, then clear the app's data and create a new wallet.
Hubs of v6 are new hubs.

## Upgrading from note format v4

A wallet of the release before note format v5 (wallet schema 5) holds notes
whose messages carry a nonce, which this version does not read. As from v3
(below), it is refused when the app starts and its file left as it is:
before updating, spend or pay out its notes, and let its contracts close,
with the release before, then clear the app's data and create a new
wallet. Hubs of v5 are new hubs.

## Upgrading from note format v3

A wallet of the release before note format v4 (wallet schema 4) holds notes
and grants this version does not read. As from v2 (below), it is refused
when the app starts and its file left as it is: before updating, spend or
pay out its notes, and let its contracts close, with the release before,
then clear the app's data and create a new wallet. Hubs of v4 are new
hubs.

## Upgrading from note format v2

A wallet of the release before note format v3 (wallet schema 3) holds notes
whose issuance proofs this version does not verify. It is refused when the
app starts ("a wallet of an earlier version"), said on the first screen
in place of creating or restoring a wallet (with clearing the app's
storage as the way to start over), and its file is left as it is; a backup of one is refused on
restore. Before updating, spend or pay out its notes, and let its contracts
close, with the release before. Its APK installs over this one with the
wallet's files kept (the version code does not change), so keep a copy.
Then clear the app's data and create a new wallet: hubs of v3 are new hubs.

## Build

Needs a JDK 17 or later, the Android SDK (platform 37.1) with the NDK at
`ANDROID_NDK_HOME`, Rust with the `aarch64-linux-android` and
`x86_64-linux-android` targets, Go and gomobile.

```sh
./native.sh                 # the core, its Kotlin bindings and the chain AAR
./gradlew assembleDebug     # app/build/outputs/apk/debug/app-debug.apk
adb install -r app/build/outputs/apk/debug/app-debug.apk
```

## Releases

Once every CI job passes on main, CI publishes the app signed, as
`licash-main.apk` with its `SHA256SUMS`, on the `main-build` prerelease,
replaced on each push ([releases.md](releases.md)). Its version code is
its commit's time in minutes, so each installs over the one before and
over every build before it, and none installs over a later one: a
build of the app reads every wallet the builds since value notes wrote. The
`android` job builds the release APK unsigned;
only `publish-app` signs it, with the key in two repository secrets: the
debug key the app has been signed with so far, from the machine that built
it, so that the published app installs as an update over those builds (its
certificate's SHA-256 is `0bfd0c83...d474c1e2`, as `apksigner verify
--print-certs` shows):

```sh
base64 -w0 ~/.android/debug.keystore | gh secret set ANDROID_KEYSTORE
gh secret set ANDROID_KEYSTORE_PASSWORD --body android
```

Android updates an app only with an APK signed by the same key: keep that
keystore backed up, since without it every user must uninstall (and restore
the wallet from its backup). Its password is the debug default, so whoever
has the file can sign updates. `publish-app` refuses an APK signed with
another certificate (`ANDROID_CERTIFICATE` in `.github/workflows/ci.yml`).

### Zapstore

Zapstore lists the same APK, published by hand under the developer's claim, as [`zapstore.yaml`](../zapstore.yaml) says. No Nostr key is kept in CI. A listing pins its APK by hash, and `main-build` replaces its file at each push, so a listing pointing at it fails its downloads from the next push on. Each build is published instead from a copy uploaded to Zapstore's Blossom server (`cdn.zapstore.dev`), which serves it at its hash. `scripts/zapstore` fetches the APK `main-build` holds now to `tmp/zapstore`, checks it against its `SHA256SUMS`, and runs zsp (`go install github.com/zapstore/zsp/v2/cmd/zsp@latest`) on it from the repository's root, which uploads it. It signs with the developer's nsec, typed at its prompt and not echoed, or with `SIGN_WITH` (an `nsec1` or a `bunker://` URL) if set. To publish the build on `main-build` (Zapstore refuses one whose version code is not above the one published):

```sh
scripts/zapstore publish
```

`scripts/zapstore check` says what Zapstore holds and what to do next. The claim is a proof signed with the keystore above that names the developer's Nostr key. It is made once, and renewed every two years, by the wizard, `scripts/zapstore` alone.

## Logs and tests

Settings, About, Export logs shares the app's log and the light client's as
one file; Storage shows what the app keeps on the phone: the wallet, the Bitcoin
light client (each network's in advanced mode), Tor's state, logs, caches and
the app itself. The end-to-end tests drive the app on the emulator or phone adb
picks, among the regtest ecosystem of `apps/e2e`, each from a fresh app: paid
and paying (`the_app_is_paid_and_pays_on_bitcoin_and_in_licash`), its hub down
and other hubs and bridges (`the_app_outlasts_its_hub_and_pays_at_other_hubs_and_bridges`),
and protected and restored (`the_app_protects_its_notes_and_comes_back_from_its_backup`),
and its savings in cold storage and its notes with a recovery device
(`the_app_withdraws_to_cold_storage_and_hands_its_notes_to_a_recovery_device`).
CI runs each on a runner of its own; locally, one by name, or all four one
after another:

```sh
LICASH_E2E_APP=$PWD/app/build/outputs/apk/debug/app-debug.apk ../../e2e/run.sh the_app_
```

An app for the emulator alone builds in half the time: `ABIS=x86_64
./native.sh`.

It types as on a hardware keyboard: give the emulator one (`hw.keyboard =
yes` in its AVD's `config.ini`), as CI does, so that no on-screen keyboard
covers the buttons it taps.
