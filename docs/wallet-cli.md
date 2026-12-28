# Wallet CLI reference

`licash-wallet` keeps a wallet (`crates/licash-wallet`) in one file and
pays through the hubs it trusts. `licash-wallet --help` lists the commands.

```sh
licash-wallet init
licash-wallet hub add https://hub.example
licash-wallet receive payment.json        # or - for stdin
licash-wallet pay <address> 1000 > payment.json
licash-wallet pay <code, invoice, Lightning Address or bitcoin: address> [amount]
licash-wallet resume                      # after a payment ended pending
```

A hub is added at an `https://` URL, or `http://` of an onion service or
this machine: plain HTTP across a network, where anyone on the way could answer as the hub and be
trusted in its stead, is refused but on regtest, or at a URL the wallet
already knows a hub at.

A hub is added with one keyset only, and the wallet keeps that keyset as
the hub's for good: a hub that showed one wallet a keyset of its own could
tell its notes apart from everyone else's. Before adding one, `hub add`
asks the swap providers announced on the relays the hubs name which keysets
they keep of it, and says how many confirm the hub's (`keysets_confirmed`
with `--json`). It refuses the hub if one relays another list the hub
signed, or if a provider that served the wallet before names another; a
provider never heard from proves nothing on its own word. A hub found to
show two lists, by a provider or by itself, is kept as disputed: it is
added, paid at and given contracts no more, and the notes held there stay
spendable.

`pay TARGET [AMOUNT]` reads TARGET as the Android app reads what it scans,
and pays it the way it asks: a payment code in notes (below), a Lightning
invoice, Lightning Address or LNURL-pay code through a swap provider
(below), an address on Bitcoin or a `bitcoin:` code by a payout through a
swap provider (below, with `--chain`), and a Licash address (hex) by a
payment printed to hand over, at `--from` or the hub holding the most. A
provider is the one at `--via`, else of those announced on Nostr (on
`--relay`, else the relays the hubs name) the one the market ranks first
(see Choosing among swap providers); for an invoice or
an address on Bitcoin, the next is tried when one fails before locking
anything. A payment whose
fees are within `--max-fee` is made at once: by default 1% and 100 sat, or
1% and 2,000 sat paying out on Bitcoin. One costing more is asked about on
a terminal (`Go ahead? [y/N]`), and refused otherwise, naming the
`--max-fee` that pays it. `--ask` (or `LICASH_WALLET_ASK=true`) shows each
payment, with what it costs, and asks first; `swap`, `onchain send` (with
the miners' fee), `onchain bump` (with the fee now and after) and `onchain
move` (with the notes the coin gets) take it too.

A wallet trusts hubs of one network, `bitcoin` unless `init --network`
names `regtest`, `signet` or `mutinynet`.

`hub remove URL` stops trusting the hub and collecting payments there,
without deleting its history. Move funds and finish pending payments and
contracts first. `hub add URL` trusts it again. Without a trusted hub,
`receive` produces no Licash payment code. The raw hex identity printed by
`init` and `receive --address` can still be paid by handing over a payment
file. Taking it with `receive FILE --trust` adds the payer's hub.

A build or deployment may recommend hubs to start with: `init` reads
`LICASH_RECOMMENDED_HUBS`, JSON of the same format as the apps' (hubs by
network, each with a `url` and a `name`):

```sh
LICASH_RECOMMENDED_HUBS='{"mutinynet":[{"url":"https://hub.example.org","name":"example.org"}]}' \
  licash-wallet init --network mutinynet
```

None is trusted if it is unset or empty, or names none for the wallet's
network; no hub is assumed. A value that is not valid, for any network, makes
`init` fail before it creates anything. Only `init` reads it: a wallet that
exists is not touched, and `hub add` is the way to trust more. The hubs of
the wallet's network are then added as `hub add` adds one, with the same
check of their keysets by swap providers. One that cannot be added (down,
refused) does not fail `init`: the wallet is created and the hub is said not
added, with why and the `hub add URL` that tries again; with `--json`,
`recommended_hubs` lists each with `added`, `error` and, if added, `fees`
and `keysets_confirmed`.

Amounts in notes are in sat, to the millisatoshi: commands take and show
up to three decimals (`pay <address> 0.5`), and `--json` gives them as
numbers of sat, with decimals when not whole. Amounts on Bitcoin
(deposits, payouts, contracts' caps and prices) are whole sats.

`receive` shows what a payer needs: with no argument the wallet's payment
code, with an AMOUNT a code asking for it, `--lightning` an invoice,
`--deposit` an address on Bitcoin paying notes, `--onchain` the code to pay
on Bitcoin and `--address` the Licash address. Given a FILE instead (`-`
for stdin), it takes the payment handed over in it. What the wallet reads
from a file or stdin (`receive`, `tx-lock accept @file`, `bridge import`,
`device import`) is at most 128 MiB, a trailing line ending apart: more is
refused before any of it is decoded, never cut short. `receive` takes `--qr`
to also draw what it prints as a QR code, black on white, for a payer's
phone to scan off the screen. It is drawn only when stdout is a terminal
and without `--json`: a script reading stdout gets the same text as without
`--qr`. A code with `--qr` is printed in upper case too, which the QR code
holds in fewer modules.

## Hub backups

The wallet writes backups to the hubs it trusts that keep them, on by default. What it writes is a checkpoint of what a restore from the seed needs: its spendable notes with their keysets, each hub's URLs, address and inbox cursor, its counters and its extra codes' labels, not its history or what is under way. It is sealed under keys derived from the seed into objects of 32 KiB each (at most 16), so a hub holds noise it cannot read or tie to the wallet. Each object is paid for by a spend that pays the hub its price, 2 sat by default, beyond the spend's own fee, and kept for the hub's term, 90 days by default. A wallet holding less than 1,000 prices at a hub, or a hub asking more than 5 sat an object, is passed over.

Once a contract of the wallet is funded and not over, its record is backed up too (the signed transaction graph with the hub's signatures, its status and its recovery once past giving up: see Contract backup records below), so that the words and the hubs bring it back. `watch` and `backup hub now` hand the wallet its contracts' records, as of the highest tip its hubs said, before each round: skipped when the wallet has no contract (its contracts store is not made for it) or the backups are off, and a failure is a warning and the round goes on with the records as they were (the first export in a process loads each contract in full, so it takes a while). `watch` writes: once a day at a time of the day of the hub's own (random, from the seed), when the checkpoint changed (its own backup payments and its places in the hubs' inboxes, which anyone's payment there moves, not counting), or when the newest write expires within 30 days. It also reads one object back at a hub once a day and writes again where it is missing or altered. A round of `watch` writes and reads at one hub at most, the first where a write was attempted (or, if none, the first that is asked), and the others wait for a later round, so that two hubs never see the wallet at once; an urgent change of a contract's record is written at every hub that lacks it, all the same. A one-shot command writes nothing by itself, and `backup hub now` does a round and an audit at once at every hub without waiting for the hub's time of the day: it writes where a write is due, audits where an audit is due, and leaves alone a hub written to today whose checkpoint did not change. `backup hub status` tells each hub's terms, its last write, until when it is kept, the objects written, its last audit and the last reason it was passed over or refused. `backup hub off` writes and audits nothing more (what hubs hold stays until they forget it) and `backup hub on` turns it back on. All of them take `--json`.

`backup words` shows the 24 recovery words of the wallet's seed (sensitive: whoever has them can restore the wallet and spend what it holds at its hubs). They are the phone's words: the same words make the same seed. To restore, `init --restore` makes a wallet of words read from stdin (not shown when typed on a terminal, never an argument, which would stay in the shell's history), then asks hubs for the backups they keep of it: those named with `--hub URL` (repeat it), else the recommended ones (`LICASH_RECOMMENDED_HUBS`, as for `init`), and with `--discover` those announced on Nostr too. The newest whole backup of all is taken: its hubs trusted again, its notes kept and checked against their hubs (notes spent since are dropped, change and payments since taken). It tells when the backup was made and where it was read, the hubs and notes taken, the balance, the hubs it could not reach and what else went wrong. It then imports the contract records the hubs keep (contracts first, then their recoveries) and tells `contracts` (contracts imported), `recoveries` (recoveries imported) and `contract_problems` (records refused, with the reason, or whose body no hub holds; also in text as `problem:` lines), in `--json` beside the other fields (under `restored` for `init --restore`): a contract brought back is held until `--confirm-unused` at its close, unless its recovery came with it, and with no record found no contracts store is made. A wallet restored this way looks for its coins on Bitcoin from the first block its hubs serve tweaks of, and does not carry its history of payments, swaps or bearer notes, nor a contract that was not funded or was over when last backed up. `backup hub restore` asks again on an existing wallet, with the same `--hub` and `--discover`, and the hubs it already trusts: it merges, changing nothing the wallet holds, so run it again for a hub that was unreachable.

### Contract backup records

A funded contract is backed up as a record of its own (`licash_contracts::holder::backup`), of two parts so that the large one is written once. The body is the holder's compact snapshot (about 140 KB at test parameters, about 0.2 MB in production: the signed graph and the hub's signatures, which the seed cannot rebuild) and the contract's row as it was opened (hub, deposit, price, cap and heights). The status is under 4 KiB, 90 bytes in practice, and changes: what she funded and when her wallet received its notes, her fold's txid, her fee ceilings, and a flag that her recovery is past giving up. The ceilings change only as she approves a hub's fees, never at a sync. The record's key is a tagged hash of the contract's id, so a record does not name its contract. A record is urgent while its status holds a fold, that flag, or funded notes not yet received.

Her recovery, once past giving up, is a record of its own, keyed by a tagged hash of the contract's id too, urgent, with no status and a body of any size (tens of KB of her claim's filing, so that a restored wallet that recovers again files the same claim). It is kept as its row stands but for what advances without a decision: the cursor of her scans of the chain, which every step moves up (a restored wallet scans from the height of the transaction it follows), and the next block that an assertion not yet checked waits for. Watching a request or a timeout from block to block therefore changes no record, and a step does: her publication made again to pay more, a response, her contest, her payout. A recovery still revocable is not kept.

A contract short of Funded, given up, with its F dead, past its close, or with its recovery done or lost is no record: its objects expire. Her consent to exit and the payouts of an exit are not kept, and nor is a statement's input: this build writes none.

Importing records into a wallet restored from the seed handles contracts first, whatever the order they come in, and answers for each record. A contract is kept only if the wallet holds none of that id (one held is never overwritten, and importing again changes nothing). It is refused for another seed, below Funded, with a key that is not its contract's, or with a row that disagrees with the signed terms. It is kept with its fate open, found again from the chain, and held as any restored copy is until `--confirm-unused`. A recovery record is kept only for a contract the wallet holds that has no recovery, and lifts that hold, as its request is pinned; a contract whose recovery record is missing or refused stays held. The funded notes the status says were received are never claimed again by her recovery, and do not stop a close as not received. The notes a recovery claimed must come back with the wallet's own backup, as spent by that contract: her recovery claims those, not others.

## Bearer notes

A bearer note is money written as text: `licash-wallet bearer make 1000`
pays 1,000 sat to a throwaway address at a hub and prints only the text of
the note on stdout (`licash:...`); what it is, its fee and its ID go to
stderr. Hand the text over by any channel, or pipe it:

```sh
licash-wallet bearer make 1000 | some-messenger     # my money app outputs a money string
some-messenger-receive | licash-wallet receive -    # theirs takes it
licash-wallet receive licash:...                    # or the text as the argument
```

`receive` takes a bearer note given as the argument, in a FILE or on stdin
(`-`), or the parts of its animated QR code, one a line. It pays the
wallet's own code at the note's hub, less that hub's fee for sweeping it.
A note of a hub the wallet has not added is refused, unless `--trust`.

Whoever holds the text can take the money, and the first to do so has it:
hand it over as you would cash, and do not paste it anywhere public. Until
someone takes it, the maker can take it back with `bearer recover ID`. A
note never expires and is never taken back by itself, and has no cap but
what the text holds (at most 40 notes: a rounder amount is refused). It
sits in limbo, counted in no balance. `bearer list` shows the notes made
and taken, newest first, with their state in words (`waiting`, `claimed by
someone`, `taken back`, `received`, `taking`, `making`, `failed`), the hub
and their age; `--check` first asks the hubs whether the notes made were
taken. `bearer show ID` prints a waiting note's text again. An ID may be
given by its first characters. `bearer recover` of a note someone took
fails (exit 1): the money is theirs. `resume` finishes a note whose making
or taking was interrupted.

`bearer drop ID` is another way to hand a waiting note over, in place of an
animated QR code: it leaves the note, encrypted, on the Nostr relays its hub
names for mailboxes (at most two it can write into a code: `wss://` of a
public host, or an onion service) and prints on stdout alone a short code
(`licash:licashdrop1...`, `tlicashdrop` on other networks), which is a small
static QR code (`--qr` draws it on a terminal). The code holds the secret of
a one-off key, made from the note's seed, and the relays; they hold a gift
wrap to that key, sealed by a throwaway key, never the note or the code, as
they hold mail. Each call leaves the note again, for the same code, and the
note stays waiting: its text, QR code and NFC tag still work and stay the
default. `receive` takes a drop code as it takes the note (argument, FILE or
stdin), asks the relays it names for the note, checks it against the code,
and takes it as any bearer note, with the same `--trust` and output. It
fails with a message if the relays hold nothing for the code.
Relays learn the network addresses of both sides (unless through Tor), when,
and that something was left for a key; the hub learns nothing it did not.
The code is as good as the money while the note waits. There is no fee.
Relays keep the note at least 12 days (it expires after 14 days, NIP-40, and
its time may be up to 2 days early) and it carries the same 12-bit proof of work as
for mail; after that the code finds nothing, but the note still waits, to
show again with `bearer show` or take back. `bearer drop --json` gives
`{"id", "code", "relays", "expires_at"}` (`expires_at` in seconds since
1970, the least time the relays keep it) and prints no QR code.

A note that fits is a single QR code; a longer one is shown as an animated
QR code, its parts shown in turn, as Cashu does. `--qr` draws it on a
terminal (animated in place until Enter or Ctrl-C, then the text is
printed), and `--frames` prints the parts one a line, in place of the text,
for other tools; `receive -` reads them back. `--json` gives an object
(`id`, `text`, `hub`, `amount`, `fee`, `state`, and `frames` with
`--frames`); `bearer list --json` gives `{"bearers": [...]}` and never the
text.

A payment is JSON that only its payee can open: hand it over by any
channel. `pay` and `resume` exit with 75 when a payment is recorded but its
hub has not answered; `resume` finishes it. Back up the wallet file: its
seed alone does not restore its notes. After restoring an old copy, `notes check`
drops the notes its hub proves spent since (it shows the spend, which the
wallet verifies: a hub's word alone drops nothing) and takes the change
those spends paid the wallet. Only the notes' own holder can ask.

A note is of any amount, and the hub it is spent at never learns what it
was worth (see [value-notes.md](value-notes.md)): a payment makes one note
for its payee and one of change, for the hub's flat fee. A wallet keeps
what it is paid as it is, so a backup taken before a payment does not know
the change, and `notes check` takes it from the hub as above.

A lock's change is held with it until the lock settles. When the change is
worth more than a payment to itself costs, the wallet first splits off what
the lock spends, if both fees fit the command's fee ceiling, and its quote
counts that split.

A hub knows the amount of a note issued in public (a provider's lock, a mint,
a funded note) or named in a close that did not complete. The
wallet pays such notes to itself, grouped by hub and keyset, so that it holds
notes the hub knows nothing of: after it receives or claims one, on
`resume`, and when `notes refresh` asks. Each spend pays at most 2 sat
and at most 10% of the value of its inputs. More expensive batches wait
for a lower fee or more notes, so the hub still knows their amounts.
`notes refresh --max-fee <sat>` replaces both limits for that invocation,
per spend (there may be several), without lifting a contract's fee ceilings.
Notes worth no more than the fee stay as they are. `history` lists the spend as
a payment to the wallet's own address, `refreshed notes` with its fee
(`"refresh": true` with `--json`) and, for a price paid to a hub (a backup
or a setup check), `hub's price` with its fee (`"hub_price": true`, no
refresh). `receive`, `lock claim`, `swap`,
`bearer` and `resume` tell how many notes they refreshed (`"refreshed"` with
`--json`, none if the hub did not answer: the next try refreshes them). A
failed refresh never fails the command.
A wallet file of this build's layout is read, an earlier version of a
component stepped forward at its first open; one of a later version is
refused and left as it is ([releases.md](releases.md#compatibility)).

A wallet of a build before value notes (wallet schema 7) is refused and
left as it is, never upgraded by opening it. `upgrade` lists what it holds:
what it keeps (its seed, address and network, its coins on Bitcoin, the
transactions it made of them, where it looked for payments, and its cold
storage) and what it gives up (its notes, its contracts and what is under
way: payouts, deposits and locks owed). `upgrade --give-up-notes` makes it a
wallet of this build, and `--yes` is needed if anything is listed as given
up that is under way or worth something: a note, a contract not ended, a payout, a
funded deposit, a lock owed or a transaction not in a block. A contract is
ended as the build before takes it: given up, F dead, closed early, past its
close, or its recovery done or lost; a lock is owed until claimed or expired.
Spend or pay out the notes, and let the contracts close, with that build
first to keep their worth: notes of less than a sat cannot be paid out, and
are given up. The file as it was, and the files beside it that went with it
(those of its bearer notes, extra codes and contracts), are moved to
`wallet.sqlite.before-value-notes/<UTC time>/` next to it, where a build
before value notes reads the copy, `--wallet` naming the file there. A
wallet of an earlier schema is refused, and `init` makes a new one.

`receive` prints a payment code (a BIP321 URI, `--qr` for a QR code) naming the
wallet, the hubs it is paid at and its Nostr mailbox, if they name relays.
`pay <code> [amount]` pays it at a hub it names that the wallet trusts and
holds enough at (else after a swap there, within `--max-fee`), and is done once the hub releases the payment: the hub
keeps it for the payee, who collects it there and tells the payer so
through the hub, signed with a secret only the two share. A payment not
collected within an hour is sent to the payee's mailbox on Nostr by
`payment deliver`, by `watch`, or after `notes collect` and `resume`; one the hub
does not keep is sent there at once. Its gift wrap carries a 12-bit proof of
work (NIP-13), which relays may require of mail to price junk. A hub keeps a payment only if its
spend pays the hub at least what its info asks (`keeping`, 2 sat in all by
default, its regular fee counted): the wallet pays that as part of the
fee, within `--max-fee` as any fee, and `pay --no-keep` leaves it out for
micropayments, which are then mailed at once or handed over. A payment
kept for a code naming no mailbox is said kept at the hub (`payment show
ID` writes it out to hand over). A code naming no mailbox has a payment
not kept printed to hand over as well, as has one no relay took: a payment
of many notes can be larger than the 64 KB relays commonly take, which
the warning then says. `notes collect` receives
what the hubs keep for the wallet and what was sent to its mailbox (page
after page of 500 messages on each relay, newest first, back 16 days, 64
pages at most, 64 MB from all of them together, each 512 KB at most: a
relay holding more than a look reads through is warned of, since anyone
can send to a mailbox and newer junk can hide an older payment there;
`--collect-min SAT` leaves payments paying less uncollected, neither kept
nor acknowledged, so a flood of tiny ones costs nothing to keep: their
payers mail them after the hour, then hand them over, and `receive` takes
one handed over whatever it pays); `watch` keeps receiving and delivering, every `--every` seconds (60), until
stopped. Other commands that open an existing wallet start a one-shot
collection as they exit, with one collection pass per wallet at a time.
The next command can see any receipts it collected and reports collection
failures on stderr, only those of a pass that reached hubs the way the
command does (directly, `--tor` or the same `--proxy`); one saved by an
earlier version is told as from an earlier check. Use `--no-collect` or
`LICASH_WALLET_NO_COLLECT=true` to skip the background check. Run `notes collect`
to wait for collection to finish now. Keep `watch` running, or schedule
`payment deliver`, to send fallback mail while the wallet is otherwise idle.
Restart an existing `watch` process after upgrading so it shares the
collection lock with the new CLI.
`pay` does not mail older receipts:
a slow relay must not delay a new payment kept at its hub. What its hub knows is
still refreshed before exit. Payments kept at the hub appear on Nostr only
if they missed the hour. `pay --note TEXT` tells the payee TEXT (its words
one space apart, at most 200 bytes), and `--share-code` the wallet's own
code, proved to the payee alone (a proof they could have forged
themselves, so it convinces no one else): both sealed for the payee, of one
size whatever they say, so neither the hub nor a relay reads them. Every
payment to a code at a hub naming the `note` feature in its info carries
one, empty if nothing is said; a note is asked only of such a hub, its info
fetched again first if it named none (so the first note after a hub's
upgrade may stand out), and another refuses the payment, nothing paid.
A code with a reference (`licash:<code>?ref=<reference>`, see `receive`)
is paid with the reference as its note, so `pay` refuses a `--note` saying
otherwise, and `--no-keep`, before paying anything. The code's memo, if it
has one, is shown with its reference before paying, and in `--json` as
`memo` and `reference`; it is not sent.
`history` shows sends and collected receipts together, newest first, in
local time. Scripts can use `--json history` for sends and `--json history --kind
received` for receipts, both with Unix timestamps. `history --kind` lists
one kind alone, in more detail: `sent`, `received`, `invoices`, `deposits`,
`swaps`, `payouts` or `locks`. `notes collect` shows what it collects.
`code new LABEL` makes an extra code, numbered from 1, of keys of its own
derived from the seed, naming no mailbox: no one can tell it is the
wallet's, or another extra code's. `code list` lists them, what each received
and its fees; `receive --extra N` shows one, and `pay --share-extra N` shares
it instead of the wallet's own. `notes collect` and `watch` (any
inbox collect) take what each was paid at its hubs first, from a wallet
file of its own (`WALLET.codes/N.sqlite`), and pay it on to the wallet's
own code after a delay of between 1 and 30 minutes of each payment's own
(at once on regtest), less the hub's fee (an amount below the fee waits):
shown as
received at the extra code, the payment on as moved in. A hub keeps a
payment in its inbox for the time it tells (four years by default), after
which its payer must hand it over.
A wallet restored from its seed has no extra codes until made again, in
the same order. A code made is looked for in its hubs' inboxes from their
start, so what was paid to it before is found.
Where the wallet holds
too little, it swaps what it lacks there first, from each other hub
holding enough (the most first), through a provider announced on its hubs'
or the payee hub's relays, only if given `--max-fee` (all fees,
swap included): without it, it says what the payment would cost. A code
naming no hub the wallet trusts is paid so at a hub it says where to reach,
visited only if it proves it is the hub the code names: what the swap brings
past the payment stays there, apart from the hubs added, until `hub add`:
`balance` shows it after the total, outside it and its `--json` rows.

Normal output stays short: `balance` shows the available amount and any
pending or uncounted funds; `balance --details` adds the full per-hub
breakdown. Coins found on Bitcoin and free to send or move show on a line
of their own, `on Bitcoin`, outside the total and its `--json` rows until
`onchain move` makes them notes: as the last scan found them, since
`balance` reads no chain. Reserves in contracts show on a line of their
own too, `in reserve`, outside the total and its `--json` rows: hers, not
to spend until each contract ends. A contract's reserve counts from its
funding buried until it is over, judged at the highest tip its hubs last
said, as read from its stored terms (one this build cannot read is not
counted). `pay` reports where the payment went (kept at the hub, or sent
to the mailbox) and the fee bound (sat and a percentage of the payment),
not whether the recipient has collected it yet; `payment deliver` says how many
payments are still on their way.
`pay --details` adds the payment ID and hub URL. Payments that must be
handed over still go unchanged to stdout or `--out`, with instructions on
stderr. Progress appears on an interactive terminal only. Diagnostic logs
are off unless requested with `--log text`, `--log json`, or `RUST_LOG`;
delivery failures and actionable warnings remain visible without logging.
To see where a slow `pay` spends its time, run it with
`RUST_LOG=warn,licash_wallet=debug,licash_transport=debug,licash_tor=debug`
and `--log json` (which keeps timestamps): each step (spans `plan`, `send`,
`deliver`) is told as it ends with its `time.busy` and
`time.idle`, each request by method, path (never its query), bytes each way,
status and `ms`, over `--tor` each stream opened with its `circuit_ms` and
each spare lane taken, and once released, the time its change took to open
and to be written (`released change kept`). `tor_hsclient=debug` adds an
onion service's descriptor, introduction and rendezvous steps.

A lock pays its payee on a secret's preimage until it expires, then returns
to the payer: the payee runs `lock secret` and hands over the hash, the payer
runs `lock new <address> <amount> <hash>`, and the payee runs `lock claim <id>
<preimage>`. `resume` follows the payer's locks to their end. A claim reveals
the preimage to the hub only once the wallet recorded what proves the lock
on Bitcoin, its payer's signatures and the checkpoint it names, both served
with the lock's state (`/v1/lock/{id}`): a hub leaving either out is
retried, and learns nothing.

A transaction lock pays several payees (a CoinJoin's makers) atomically with
the transaction. The payer runs `tx-lock new <tx-hex> <address>=<amount>...`
(`--start`, `--expiry`, `--depth`, by default the least the hub asks of a
transaction lock) at a hub naming
`tx-locks`, and gets one handover per payee in the order given (hex, or
files with `--out DIR`). A payee runs `tx-lock accept <handover|@file> --txid
--amount --depth --expiry`: refused unless it pays exactly that, for that
transaction, buried at least that deep and expiring by that block, and a
contract of the wallet's of graph 20 or later protects it. Once the
transaction is buried in the lock's window the hub pays each payee; once a
conflict of it is, it refunds the payer; with neither by the expiry at depth
it pays. `tx-lock show` lists the locks of both roles, `tx-lock decide <id>`
asks the hub for its decision, and `resume` does it for all. Should the hub
withhold, a forced close of a contract of graph 20 or later claims the lock
on Bitcoin: the payee's Pay with the transaction included in the window, or by
default once the chain reaches the expiry at depth; the payer's Refund with a
transaction spending an input of the CoinJoin. The wallet reads the blocks of
the window from its chain source at that time.

A receipt is the payee's signature of what a payment bought, which the payer holds only once the payee accepted that payment: until then the lock pays no one, and it returns to the payer at its expiry. `receipt` has two flows, and everything shared is hex.

By invoice (the payee starts): the payee runs `receipt invoice <amount>` (`--description` a 32-byte hex digest of what is sold, `--hub`, `--expiry`) and hands the printed invoice to the payer, who runs `receipt pay <invoice|@file>` (a lock to a point only the payee's acceptance reveals, once per invoice). The payee runs `receipt accept <lock id> --invoice <invoice>`: refused unless the lock pays that exact amount, by that deadline, at that hub's keyset. The invoice signs the order only and names no lock, so its signature proves the payee accepted that order, not which payment it was.

By order (the payer starts): the payer runs `receipt send <address> <amount>` (same options) to a static address and gets the lock's id and the order. The payee cannot learn either from the lock, which carries neither the order nor its meaning, so the payer must hand it both, and the payee runs `receipt accept <lock id> --order <order>`: its wallet signs that order for that exact lock, so the signature is that payment's receipt and the same order paid twice has two signatures, one for each lock. An `--order` of terms the lock does not match is refused.

Accepting discloses the signature to the hub and so to the payer, and for an order a wallet with no contract at the hub holds nothing that enforces payment: it trusts the hub for the whole amount until the lock settles, and the hub may keep the signature without paying. A lock of an order shows `"preimage": null` in `history --kind locks` (its secret is a digest of the signature, which `receipt export` prints instead), while an invoice's shows its scalar, the second half of its signature.

After `resume` follows the lock to paid, the payer runs `receipt export <lock id>` for the signature in hex. `receipt verify <signature> --invoice <invoice>`, or `--order <order> --lock <lock id>`, checks it offline with no wallet at all. It shows the payee accepted, and for an order that it did so as that lock; the lock id is opaque, so only the hub's record of the lock shows who funded it.

### Exchange receipts with the apps

Run `receipt invoice <amount> --text "Order 1042"` to print a shareable `licash-receipt:` invoice. The description can contain up to 160 UTF-8 bytes. `--memo` is an alias for `--text`. Omit `--text` to use the original hex format and description digest. Add `--one-time` (with `--text` only) to make the invoice to a fresh one-time owner that links to neither your address nor your other invoices, at most 8 open per hub.

`receipt invoices` lists the invoices this wallet issued, newest first, with their state (`open`, `paid` or `expired`), amount, description and time left; `--json` also gives the `licash-receipt:` text of each shareable one to show again.

The payer runs `pay '<invoice>'` or `receipt pay @file`. Use a fresh invoice per order. A wallet refuses a second attempt, but another wallet can still lock funds against that invoice. The signature acknowledges the order without identifying a particular payment.

For a signature tied to one payment, use `pay <code> [amount] --require-receipt --text "Order 1042"` or `receipt send <code> <amount> --text "Order 1042"`. Use the recipient's main Licash code without a reference. The wallet respects the amount and hubs specified by the code. Both flows check the fee, locked amount and expiry before sending. Use `--ask` for confirmation and `--max-fee` to set the fee limit.

The payee runs `receipt list` to collect encrypted offers, checks the amount and description, then runs `receipt accept <lock-id> --discovered`. If delivery fails, the payer can share the printed offer directly and the payee can use `receipt accept --offer @file`. `receipt list --offline` reads only local records. An offer marked `stale` needs a fresh check. Delivery alone does not establish settlement.

Wherever the CLI reads a `licash-receipt:` invoice or offer (`pay`, `receipt pay`, `receipt accept --offer`) or a `licash-proof:` proof (`receipt verify`), it also reads the compact forms: `licashreceipt1...` or `licashproof1...`, or the testnet `tlicashreceipt1...` or `tlicashproof1...`, in lower or upper case, with or without a leading `licash:`. The text is passed on unchanged, and outputs stay as they are.

The payer runs `receipt export <lock-id> --proof` to print a `licash-proof:` receipt. Anyone can run `receipt verify @file` offline without opening a wallet. Compare the recipient identifier with the expected one. The proof identifies the order for an invoice or the lock for a static code. Neither identifies who funded it.

Hubs pay and make no Lightning invoices: swap providers do, from their own
nodes. `receive <amount> --lightning` has a provider taking payments for
wallets (`licash-swaps run --receive`) make an invoice paying the wallet:
it asks the amount and the provider's fee exactly, and once paid the
provider locks its notes to the wallet at its hub, which `resume` claims.
The provider is the one at `--via`, else of those announced on Nostr (on
`--relay`, else the relays the hubs name) for a hub trusted (`--hub`, else
any) the one asking least, as the app chooses. Nothing is trusted to the provider, but it sees the amount, the
memo and which payments go to the wallet. `--memo TEXT` has the invoice say
TEXT to its payer (its words one space apart, at most 100 characters); the
provider and its node read it too. `history --kind invoices` lists it.
`pay <bolt11>` has a provider that pays Lightning invoices pay it from its
own node, for a lock of notes at a hub (`--from`, else any holding enough)
to the provider, its fee and the hub's on the lock on top (at most
`--max-fee`, 1% and 100 sat by default). It waits `--wait` seconds (60) for
the payment to end, then exits with 75 if it is still under way.
The lock expires soon after the provider's routes end: a payment that fails
or the provider declines leaves it to be refunded then. The wallet records
the provider with the lock, and `resume` asks the provider again until the
payment settles or fails, so a payment interrupted before the provider
heard of it is still made. Running it again for the same invoice follows
the same lock.
`pay <address> <amount>` pays a Lightning Address or an LNURL-pay code
instead: the invoice its service makes for the
amount, checked to ask exactly it, on the wallet's network, for what the
service showed. The wallet follows at most 5 redirects, of this and any
request, each over HTTPS or to an onion service, and never to this
machine or a private network.
A wallet that asked a hub's Lightning gateway for an invoice or a payment
before hubs dropped the gateway follows it no more (hubs run none): a
payment's lock is refunded once expired if it was never paid.

`receive <amount> --deposit` gets notes at a hub for coins paid on
Bitcoin, through a swap provider taking deposits (hubs take none of their
own), the one at `--via` or else the announced one whose coin pays least
(the next asked if one refuses): it prints a BIP21 URI paying the provider's address, its fee and its
claim's miners on top. The provider looks for no payment: `resume --chain
<url>` finds it once it has the provider's confirmations and tells the
provider, which then locks its own notes to the wallet at the hub, and the
wallet claims them. The lock's preimage is revealed only with 6 blocks
left, at the higher of its hub's height and the chain's as the wallet knows
it. A deposit never received is taken back after its timeout with `onchain --chain
<url> refund <hash> --to <address>`. Its preimage and refund key are drawn
at random, not from the seed: pay it only from this wallet's file, and
resume within the blocks after. Once its notes are received, a wallet whose
provider (or hub) names the `cosign` feature signs the provider's claim of
the coin by its taproot key path with it, so the claim shows on Bitcoin as
a single signature, none of the deposit's script or hash; should that
fail, the provider claims by the script, as before.

`receive` prints `licash:<code>`, naming the wallet's mailbox and at most three
of its hubs: by default those whose contracts have the most room to protect
more than is held there, then those holding the least. `receive --ref REF`
adds `ref=REF` to it (1 to 64 characters of a-z, 0-9, `-`, `.` and `_`, in
lower case): a payer sends it as the note of its payment, which the payee
reads in `history`. `receive --memo TEXT` adds `memo=TEXT` (at most 100
characters, percent-encoded, a space as `+`): what the payer is shown before
paying. The full form is `licash:<code>[?amount=<sat>][&ref=<reference>][&memo=<memo>]`.
Neither is for `--onchain`, `--address` or `--deposit`, and `--ref` is not for
`--lightning`. `receive
--onchain` prints instead `bitcoin:<address>?sp=<address>`, the wallet's silent payment
address and a fallback address any wallet pays. `onchain --chain <url> scan` finds what
they pay with the tweaks of every hub trusted serving them, asked at once,
those of a block any of them serves (fetching only the blocks whose
filters match from a node with `-blockfilterindex`): one lagging or not
answering within 10 s of another that served every block asked for is
passed over. In blocks no
hub trusted serves tweaks of, it finds what the fallback addresses are
paid only, looking in them again for silent payments once a hub serves
their tweaks; with no such hub, the first scan needs `--from <height>`,
unless the wallet was made with `init --chain <url>` (or
`LICASH_WALLET_CHAIN`). Such a wallet looks from that chain's tip, its
seed new: its first scan reads no older block (one from a Mutinynet hub's
first tweaks took 40 minutes). Should the chain not answer, or be of
another network than `--network`, `init` warns and the wallet looks from
the hubs' first tweaks, as one made without it.
A scan says what it found in the blocks it looked in, then the coins held
free (`holding`), those found by an earlier scan or by another command
looking for coins first included.
`onchain coins`
lists the coins, `onchain send <to> <amount>` pays an address, a silent
payment address or a code on Bitcoin, and `onchain move --via <provider>`
deposits a coin through a swap provider taking deposits, for its notes at
`--hub` (by default the first trusted). With `--chain`, each of these looks for
coins first up to the chain's height, as `scan` does. Coins are never joined: a send spends
one coin alone (`--coin TXID:VOUT`, by default the largest, `--all` all of
it), and a move deposits one coin whole, leaving no change (`--coin`, by
default the largest), refused if the provider takes less than all of it;
`resume --chain` then finds the payment and claims the notes, as for
`receive --deposit`.

`onchain --chain <url> bump <txid> [--fee-rate N] [--ask]` speeds up one of
the wallet's spends in no block yet (refused if it is in a block, or not the
wallet's): a transaction of the same coins taking its place at `--fee-rate`
(by default the chain's 6-block estimate), at least 1 sat/vB of its size more
in fees than it pays now. The rise comes from its change, which must stay
above dust; a send of one whole coin with no change pays its payee less
instead. With `--ask` it shows the fee now and the new one (and what the
payee gets then) and asks first; a fee shown is the fee paid. It prints the
new id (`--json`: `txid`, `replaced`, `fee`). Run `bump` again to speed up
the new one.

`onchain --chain <url> refund <hash> --to <address>` run again while the
earlier refund is in no block replaces it, as a bump: the same coin, paying
where the first paid (`--to` is not used, and a different one is said on
stderr), at `--fee-rate` or the least rate that takes its place, 1 sat/vB
more than its own at least; the earlier is kept, and a block may hold either.
It needs a `--chain` that still lists the coin an earlier refund in its
mempool spends, as Bitcoin Core does; an Esplora does not, and the refund is
refused as nothing unspent pays the address. A refund of a different payment
to the same deposit address replaces the stored refund as before.

A broadcast error can follow successful relay. The signed transaction and
its inputs stay reserved, and `onchain scan` rebroadcasts that same spend.
Do not make a replacement payment merely because the response was lost.
Existing pending spends need no conversion; transactions abandoned by an
older version cannot be reconstructed automatically.

`swap <amount> --to <hub> --provider <url>` swaps notes at another hub for
`amount` at `<hub>` through a swap provider, with a point lock at each hub
(a swap of notes is of point locks only, so it is refused before anything is
locked unless the provider and both hubs name `point-locks`; Lightning and
on-chain routes stay on hashes): nothing is revealed until the provider's
lock pays the wallet, and a swap
that fails leaves the wallet's lock to return once expired. `resume` takes
a pending swap on. Without `--provider`, the wallet takes one announced on
Nostr (on `--relay`, else the relays its hubs name) that swaps the amount
within `--max-fee` and `--max-margin`: the first the market ranks (see
Choosing among swap providers below), else the first ranked beyond
`--max-fee`, asked about on a terminal. By default the margin follows the
hub swapped to: what its depth, reaction and window force on a provider
other than the hub, and 72 blocks more for the provider's own time, a
week (1,008 blocks) at most. That is 225 blocks at a hub of the usual
terms (a window of 144, depth 3 and reaction 6), where a provider needs
200 by default, or 206 under contracts. `--max-margin N` holds to N blocks
whatever the hub. A
swap is refused before anything is locked unless the source hub admits a
lock that outlasts the provider's by that margin. The provider's lock is
claimed only with more than 3 blocks left at the highest of the heights
both hubs say and the wallet's own: with `--chain` (or
`LICASH_WALLET_CHAIN`), its tip, else the last block it scanned. So a
provider and its hub saying the chain is behind cannot have an expired
lock's preimage revealed unless the source hub says so too, or the wallet
knows the tip itself. The provider's point lock is claimed as a contract of the wallet's at
that hub protects it (graph 21 or later), and on trust in the hub where it
has none, as a hash lock is.

Without `--from`, a swap, a Lightning invoice paid with `--via` and a payout
(`pay` to an address on Bitcoin) no single hub covers is paid from several:
when the notes at no one hub pay the amount and the fees, and the provider
names `parts`, the wallet locks at the fewest hubs that do together, those
holding most first, and the provider claims every lock or none. A hub
named with `--from` is the only one used, and a payment one hub covers is
paid from it as before. The output lists each lock by hub and amount (a
`parts` array with `--json`), and a failed payment has every lock released
at once. An invoice paid from several hubs needs `--via`: the providers
announced are found for one hub, which holds more than the invoice, and its
fees are known only once the locks are made, so `--max-fee` bounds them
all, the provider's, each hub's on its lock and on a note split for it
(asked about on a terminal, as for one hub). A payment that comes to more
is refused before any lock is made.

Choosing among swap providers (`Wallet::rank_offers` in the wallet library,
for swaps, payouts, invoices paid, payments received over Lightning and
deposits alike) is an open market: none is added or trusted beforehand.
The wallet keeps, in its file, how each provider served it (operations
done, operations the provider failed after the wallet locked to it, and
refusals before any lock) and draws each time from what that says, weighing
a failure as 1% of the amount: the cheapest once failures are counted wins
most of the time, a worse record or a dearer offer less often. A provider
never proven in any kind of service is tried now and then (one at a time,
never for more than 50,000 sat, never dearer than the best proven one) and
only while none has an operation still open. What the wallet chose for
a scope (a hub, a pair of hubs) it keeps while the provider's terms do not
rise and it does not fail. A provider that fails waits, last, 10 minutes,
doubling each time it fails again in a row up to a week; one that refuses
before any lock waits a minute, doubling up to an hour. Nothing a hub did,
no lock given up and no fee that rose counts against a provider. A wallet
file from before keeps no record: the first one is made from its swaps and
payouts as they were. Every consumer takes the market's order as it is
(no provider is listed first for having been used, nor preferred by name);
`--via` and `--provider` name one outright. Donation addresses are the one
exception: their provider is pinned, with no operation to record.

`pay <address> <amount> --chain <url>` pays
`amount` to an address on Bitcoin, a silent payment address, or a
`bitcoin:` code naming either (its silent payment address first), from
notes at a hub, through a provider
paying out on chain: the wallet locks the amount and the fees to the
provider, which locks a coin under the lock's hash, and the wallet claims
that coin, paying the address exactly `amount`, once it finds it confirmed
on its own chain source. Nothing is revealed before; a payout that fails
leaves the lock to return once expired. The chain source is trusted for
that confirmation, and its claim reveals the lock's preimage: use your
own node or one you trust, never one the provider runs or names, or the
provider could show a coin that is not on Bitcoin and take the lock.
`--max-fee` bounds everything on top of the amount (the claim's fee, the
provider's and the hub's), `--fee-rate` the claim's rate. Without `--via`,
the wallet takes one announced on Nostr (on `--relay`, else the relays its
hubs name) that pays the amount out within `--max-fee`: the first the
market ranks, the next tried should one fail before its lock is made.
Should none pay the amount out, the error names what they pay out now ("providers
pay out 5,000 to 200,000 sat now"), to pick an amount within it.
`resume --chain <url>` takes the payouts under way on and broadcasts their
claims: run it until the payout is done (`history --kind payouts` lists
them). Of a provider naming the `cosign`
feature, the wallet tells it the preimage directly and the two sign the
claim together by the coin's taproot key path before anything is
broadcast: on Bitcoin a single signature, none of the lock's script, hash
or preimage (the claim by the script otherwise). A claim still in no block fewer
than 12 blocks before the provider may take its coin back is made again at
twice its fee, by the script, doubling every 3 blocks (16 times at most), the
address paid that much less: the preimage is out by then, and the provider's
refund would lose the whole amount. Asking before it pays, the wallet names
the least the address gets should that happen, when less than the amount
(dust at the least).

Payout history shows what the confirmed claim paid and reports a reduction
from the quote when more went to miners. With `--json`, `amount` and
`budget` remain the original quote. `settlement` gives the confirmed
`txid`, the `amount` delivered, the wallet's `claim_fee` and the full
`miner_fee` in sat (the provider may have funded more than quoted).
It is `null` when not known. Older completed payouts show the quote as
such unless a normal confirmation recheck sees the claim. Upgrading
does not rescan old payouts.

`cold set <key> --threshold <sat>` withdraws to cold storage, an external
wallet named by the extended public key of its account: a `zpub` (`vpub`
off mainnet) for native segwit addresses, or an `xpub` (`tpub`) with
`--script wpkh` or `--script tr` (taproot, BIP86). Each withdrawal pays an
address of the key's receiving chain (`0/i`) never paid before nor found
holding a coin. `cold --chain <url> run` looks in the blocks from
`--birthday` (by default the chain's height when set) for what its
addresses hold, follows the payouts, and once the notes exceed the
threshold pays all but `--keep` out from the hub holding the most (hubs
frozen by `device export` neither counted nor paid out from), never less
than the threshold over `--keep` (waiting while no hub holds that), through
the provider announced asking least within `--max-fee-percent` of it (1% by
default), one withdrawal at a time: run it now and then, as with `cron`.
`--privacy` makes withdrawals harder to link to the payments that caused
them: once the notes exceed the threshold, `cold run` draws a wait and an
amount, kept until a payout to the next address is recorded, and
withdraws that amount once the wait is over. By default it waits 1 to 24
hours and draws three quarters to 39/40 of the threshold over `--keep`
(less where the fee limit would not fit under it; none, all but
`--keep`, if `--keep` is more than half the threshold), and skips the
wait, withdrawing all but `--keep` (the amount drawn if no hub holds
that), once more than twice the threshold is held
beyond what the wallet's contracts can recover. `--delay MIN-MAX` sets
the wait in hours (`--delay 0`, none), `--amount LOW-HIGH` the amount in
sat (`--amount all`, all but `--keep`), and `--ceiling SAT` the
unprotected notes past which the wait is skipped; each implies
`--privacy`. The highest amount and its fees must fit under the threshold
over `--keep`. Notes falling back to the threshold drop the plan.
`cold show` prints the balance found and the next address (looked for first
with `--chain`), `cold clear` stops withdrawing. To bring funds back, pay an
address of `receive --onchain` from the cold wallet: the coin is found by
`onchain scan` and moved to notes or a contract from there.

`contract open <hub> --chain <url>` opens a recovery contract at a hub the
wallet trusts that opens them: its collateral protects
the wallet's notes there, up to its cap, until the contract's deadline. The
wallet spends one coin on Bitcoin whole, the smallest that a contract of the
hub takes (`--coin TXID:VOUT` names another): the coin pays the hub's price
(the hub's fee: hubs quote graph 18 or later, which has no reserve of
yours) and all the rest of it funds your part of the
contract, issued back to the wallet as notes at the hub once the contract's
funding is 3 blocks deep (`contract list --chain` collects them), the hub's
interest charged on its own part only (and its rate for yours, often none).
No change comes back from the coin, so what the contract takes of it is all
of it but less than dust: a coin short of the price, or beyond what the hub's
largest contract takes, opens none, and says so. Until the notes come the
contract can't be closed early, and should the hub never issue them, forcing
it closed claims them. It uploads about 250 MB to the hub, the garbled
instances the hub keeps (25 MB each; 656 MB of 66 MB each on BLS12-381, experimental and under mock proofs alone), and keeps none of them: it derives
them again when needed. The contracts are in the wallet file (a snapshot of
it, such as `sqlite3 wallet.sqlite ".backup FILE"`, holds the wallet and its
contracts as one); `contracts/` next to it holds what a forced close under way uses. `--blocks` sets the blocks to its close (by default half a year, within the hub's range), `--max-price` the most to pay besides your part (by default no more
than sane fees make it). At a hub that lets wallets choose (its info names a
range), the contract is by default of your part alone, all of the coin but
the price: its cap that part, or the least the hub offers (131,071 sat) if
smaller, or up to 511 sat more, so its payout pays exactly the cap (the hub
funds that much). `--inbound <sat>` asks the hub for that much more on top of
your part, room to receive in, at its interest; `--cap` with `--blocks` sets
the least the contract protects, any number of sat within the hub's range
(rounded up by under 512 sat to one its payout pays exactly). Either way it
is priced as the range gives.
`contract terms <hub> [--cap <sat>] [--blocks <n>] [--funded <sat>]` shows
what a contract costs before opening it (by default of the least cap over half a year, within the hub's range), itemized: the hub's opening fee, its
yearly interest on its part and on yours, your reserve (always 0 sat, as hubs quote graph 18 or later) and your part for the `--funded` you name, with the caps
(`min_cap` and `max_cap` with `--json`) and durations the hub allows; `contract open` prints the same, of the
contract that opened. While it opens, on an interactive terminal and
without `--json`, a line on stderr says how it goes each second: the
wallet preparing a step, then, once its upload starts, the megabytes sent
of about how many, the speed in kbps and about how long the rest takes.
Several contracts, at one hub or several, each take
their own coin. No contract opens at a hub charging more than is sane (over
10 sat or 1% on a payment, lock or refund, or over 1 sat for each note made),
nor, without `--max-price`, one whose fee and interest are more than half
the coin paying it, unless
`--any-fees` asks all the same.

With no coin on Bitcoin, `contract open <hub> --with-notes --chain <url>` pays
for one with notes instead, in two steps. First a payout: a swap provider
(`--provider <url>`, or by default one announced on the relays the wallet's
hubs name or `--relay` names, as `pay` finds one for an address on Bitcoin) pays the wallet's own
fallback address a coin worth the contract's price and 1,000 sat of it yours
(the hub funds the rest), more of it yours if that is less than the least
coin the provider pays out now (its `--payout-min`, risen with fees; of
those announced, the lowest), for notes locked to it at `--from` (by default the
hub holding the most; another hub's notes do, the provider swapping them), the
claim's, provider's and lock's fees
at most `--max-fee` (by default 1% and 2,000), the claim budgeted at
`--fee-rate`. Then, once the claim is buried and the wallet found the coin
(looking for it in the blocks since it last looked), the contract opens on it
as on any coin, as `contract list --chain` carries it on (the command does both at
once if it can). Each step is the usual one, trusting nobody new: should the
opening fail three times, or a claim bumped to a higher fee leave a coin that
no longer fits the contract (about all of your part spent on fees), the coin
stays yours to open with or spend. Notes on Lightning pay for it once received
at a hub (`receive`). A wallet file without paid openings is unchanged by
them: their table is made with the first one.

`contract open <hub> --setup <dir>` opens under a Groth16 setup of your own in place of SP1's public one, for the hub's fee for it (its info's `own_setup_fee`). `<dir>` is what `licash-setup make` wrote ([sp1.md](sp1.md#a-setup-of-her-own)). First `contract setup upload <hub> <dir>` pays that fee from your notes at the hub for one check of the setup and uploads it, and `contract setup status <hub> <dir>` says how far the check got. `upload` first checks the sizes of the parts in `<dir>` it is about to send (Phase 1's whenever it is there) and pays and sends nothing if one is of no setup on the curve asked for. `status` does not look at the parts, and a part deleted after its upload is no error. Both `setup` commands take `--suite bn254|bls12-381`, BN254 without it. `--suite bls12-381` is for a setup on BLS12-381 (`licash-setup-bls12-381 make`, [sp1.md](sp1.md#a-setup-of-ones-own-on-bls12-381)) at a hub that says it takes them (`own_setup_bls12_381` in its info); any other hub is paid nothing. No contract opens under such a setup yet, but in the experiment below: the fee, the same as on BN254, buys its check and test alone, and `contract open --setup` takes a BN254 setup only.

`--contracts-experimental-bls12-381` (or `LICASH_WALLET_CONTRACTS_EXPERIMENTAL_BLS12_381=true`) is an experiment on regtest alone, not for production: with it the wallet takes the genuine programs in place of the mock ones, and `contract open <hub> --setup <dir>` opens a contract on BLS12-381 under your own setup of that curve, at a hub started with the same option ([hub.md](hub.md#her-own-setup-on-bls12-381)). It opens no other contract meanwhile, none without `--setup` and none paid for with notes (`--with-notes`), and a wallet of another network refuses to run with it. Use a wallet of its own: a contract opened under the mock programs is not carried on with it, nor one of the experiment without it. Such a contract of the other mode is left as it is: the wallet says so once a run, with its id and the mode it needs, and keeps its backup record; a restore refuses it, naming that mode, and a wallet of that mode takes it. While the wallet runs in the wrong mode, Bitcoin's deadlines keep running but nothing is done for that contract: no forced close, no step of its recovery or of a dispute in progress (her request, her challenge of a false assertion, her timeout), and no lock only it could claim is taken. A window that passes meanwhile is missed, which can lose what the contract holds: run a wallet of its mode before then.

A contract of graph 18 or later has no reserve of yours, so its default pays
the hub alone and names no deposit. A wallet no longer follows a hub's
deposits, nor recovers a reserve close: hubs take none, and contracts before
graph 18 are refused.

Knowing the chain's height of itself (`resume --chain`, or a scan), the
wallet reveals the preimage of a deposit's lock, or of a protected invoice's,
only where a contract of yours at the hub could claim the lock on Bitcoin
should the hub keep the notes, with 15 blocks left at least, its checkpoint
checked against `--chain`; where contracts of yours there could not, the
deposit waits and its coin returns to you. Where no contract of yours
protects notes at the hub, the notes are trusted to it like any there.

The fees a hub charges as a contract opens there are the most the wallet
agreed to pay it, kept with the contract in the wallet file. A hub may
raise its fees whenever it likes: while it charges more than agreed (at
several live contracts, the least of each fee), payments and locks there
are refused, its notes are not refreshed, and `hub list` says so. `hub fees
<hub>` asks the hub again and shows what it charges beside what was agreed;
`hub fees <hub> --yes` agrees to what was last shown, each fee raised to
it and none lowered. Contracts opened before fees were kept with them hold
their hub to nothing, as does a hub with no live contract. `contract list` lists them; with `--chain`, it carries on those under
way, sees where each one's funding stands, and says what each live one
would claim of the wallet's notes now (`claims`, also in `--json`): the
notes at a hub are shared out among the contracts there so that together
they recover the most, the one ending first served first. On regtest, contracts are
under a mock proof authority: such a contract protects nothing. On signet
and Mutinynet they are under the genuine programs, a trial: `contract force-close`
below recovers from them (docs/hub.md says what they still lack). No other network for now. A contract's length is
told in the days of its network's blocks (144 a day, Mutinynet's 2,880).

`contract close <id> --chain <url>` closes a live contract early with its hub,
cooperatively, and claims what the wallet's notes at the hub come to, the
contract's cap at most, paid in the same transaction. Unlike `contract force-close` (below), it never claims a note worth more than what is left of the cap, whose excess would be lost. First, when that claims more, or the notes are not already one it made so, the wallet pays its notes at the hub to itself: one note of exactly the claim and the change, which stays at the hub unlinked to the close, for the hub's spend fee (10 sat and 1% of the claim at most, else the notes are claimed as they are; see [value notes](value-notes.md#what-it-assumes)). A payment of its notes to itself still under way there is finished first, or the close is refused until it is. Before that payment the wallet asks the hub about the notes it spends and drops those the hub proves spent (by another copy of the wallet, say), as it does for a claim (below).
Then the wallet asks the hub, which says whether anything spent
those notes, then signs a claim of them and the hub's fold together
(MuSig2). The hub retires the notes and signs: the fold pays the wallet the
claim and its reserve (none from graph 18) on Bitcoin and the rest to the hub, less the fee,
which the hub pays from its share. Of a contract with no reserve, a claim
below the dust limit (330 sat) cannot be paid: the fold leaves it out, and
those notes stay the wallet's at the hub. A hub that finds a note spent refuses
it before anything leaves the wallet, which then asks the hub for its
evidence: the owner-signed spend, or the claim the note's hold key signed
elsewhere. The wallet checks that itself, drops the notes it proves spent,
takes the change those spends paid it, and makes its claim again without
them. A note the hub calls spent without proof stays in the claim: `contract close`
stops, and `contract force-close` claims it. One that took the claim and does not fold
leaves it to `contract recoveries`, which files the same claim on Bitcoin by itself
a little before its last block, as a forced close would (`contract force-close`
does it at once). The claim takes settled notes only: a contract that locks
owed to the wallet depend on must be forced closed, and so must one too
near its end for that. A wallet holding no notes at the hub gets its
reserve back (none from graph 18) and no more. The contract protects nothing from then on
(`contract list` shows it `closed early`); `contract recoveries` shows the close as
`folding` until the fold is in a block, then `done`. It prints the fold's txid, what the claim pays and what stays the wallet's at the hub (with `--json`, `fold`, `claimed` in sat and `kept_msat`). Hubs that do not yet
take a claim with their fold refuse `contract close`: `contract force-close` stays.
A backup installed by an app holds `contract close` as it holds a forced close, until
the owner confirms no other copy closed that contract (`--confirm-unused`): a stale
copy asks a fold of notes it does not know of, and the hub retires those received since.

`contract force-close <id> --chain <url>` forces a live contract closed when its hub
stopped answering (`<id>` is the contract's id, or its start): its share
of the wallet's notes at that hub (as `contract list --chain` shows it) leaves
its balance and is claimed on Bitcoin for their value, the contract's cap
at most. A backup installed by an app refuses until its confirmation
says no other copy started recovering that contract (one confirmation lifts both holds). A copied
CLI wallet file has no way to tell it is a copy: before signing, it checks
the node or Esplora for a pending request, but cannot find one that left
that source. `--confirm-unused` clears an app-installed hold only after the
owner checked. Otherwise continue from the original copy or a newer backup:
signing a different claim can lose the entire payout. A note worth
more than the cap left is claimed for the cap when
nothing else recovers as much: its excess is lost. Until its request may be in the next block (a day
after the contract's funding on signet), `contract give-up <id>` gives
them back; from then on it is irrevocable. From graph 18 a contract has no
reserve of yours and its fees are paid from your coins on Bitcoin alone:
`contract force-close` refuses to start one while they are too few for them
and a challenge's coin, and says what it needs (nothing is started), and where
the hub fails to fold a close in time, `contract recoveries` shows it
`folding` and says that coins of yours must reach the wallet before the block
the close must start by, or the contract's default pays the hub all; the
close starts once they have. The wallet pays its fees from
its coins on Bitcoin at `--fee-rate` sat/vB (by default the chain's
estimate), but the publication of its claim, of a contract with a reserve, only from that
reserve: never more than it holds, whatever the rate, starting at a
quarter of it and paying more as its window runs out while no block
holds it. Should all of it fall short, `contract recoveries` says so, and
`contract allow-fee <id> <sats>` lets it pay that much in all, the rest
from one coin of the wallet's, never two together; if none holds enough,
`contract recoveries --chain` pays a coin out of notes (at the richest hub, if it
holds that much, raised to the least coin an announced provider pays out,
up to four times what it needs or 100,000 sat, the rest coming back as
change) to the
wallet's own silent payment address through a swap provider announced on
its hubs' relays, the request waiting for it until six blocks before its
deadline. Only as an exception, no payout made in time, are the wallet's
coins joined to pay. The same pays out a coin for a challenge's fee when
the wallet holds none to set aside. `contract recoveries --chain <url>` carries
every forced close on as far as the chain lets it, following payouts and
looking for the wallet's coins first, and shows the block its next step
waits for: run
it until it is `done`, when the claimed notes' value and the wallet's
reserve are back in it on Bitcoin (with the hub's reserve too on a
contract opened before graph id 8, or once the hub answered and failed to
prove its answer). A hub that answers the request instead
(`answered`) says what the claim is owed and shows its evidence: the
wallet checks it, and if it bears the answer out leaves it alone, paid
what it says by the answer's own terminal. Whatever pays the claim on
Bitcoin pays it in whole units of the contract's smallest output (512 sat
on current hubs): the part below goes to the hub, up to 511 sat, as an
answer of 35,322 sat pays 34,816. Otherwise, or if the evidence
cannot be had in time, the wallet contests it (`contesting`, `contested`),
and the hub must prove its answer on Bitcoin before the block `contract recoveries`
shows, or the wallet's timeout pays the whole claim. `contract recoveries` shows
what the hub said was owed and, once `done`, what the wallet received
(`corrected` and `received` with `--json`): its sweep's output, after
the sweep's fee, besides the wallet's reserve, which is paid to it
directly. Should the hub post the payout, the fee coin the publication
kept for the wallet's own (up to half its reserve) is swept with it; the
330 sat anchors of the wallet's contest or challenge stay unspent, a
cost of contesting. The wallet proves nothing: it checks the hub's proof once
asserted (`asserted`), challenges one that does not verify (`challenging`,
`challenged`), and carries the payout on to `done` (`succeeding`, `paid`,
`sweeping`), collecting what the outcome pays it and its reserve. An output
of the payout worth less than the fee its own input adds at the current rate
(each spends with a one-time signature, a few hundred vB) is not swept: if
none is worth it, the recovery waits, its `error` saying so, for a lower
rate; one left after the rest is swept stays on chain. From the
publication of its claim until the hub's proof verifies, the wallet sets a
coin of its own aside for a challenge's fee (for twice a challenge's fee
at the rate, about 42,000 vB, less the 20,000 sat the challenge pays of
the contract's funds, and never more than the challenge can win: the claim
and the hub's reserve): `contract force-close` warns first if it holds none
besides the others. A challenge is posted with a fee child spending its
anchor and that coin, at the chain's estimate for the blocks left before
the hub's payout becomes valid, made again at a higher rate while it is in
no block, and paying at most what the challenge wins.

Once it is done, `contract force-close` says by which block the request must
confirm and how many blocks are left (in `--json`: `request_deadline`,
`request_blocks_left`, `safe_margin_ends`, `past_safe_margin`). Past the
margin the wallet plans a forced close within (the hub's window to answer and a
timeout's slack, plus the consented exit margin, none without consent), it
warns that the request may not confirm in time. A warning only: the request's
deadline alone refuses a forced close.

Under each recovery `contract recoveries` lists its steps along the path it
takes, in order: `[x]` done, `[>]` what it waits on now, `[ ]` to come, each
with its block (`in block`, or `by block` for the one it is expected by) and
its transaction id in full, to copy. The contract id is in full too (any
command that takes an id still takes its first characters). With `--json`
the steps are the recovery's `steps` array (`kind` and `mark` in snake case,
`txid`, `height`, `by` and `amount`, null where not known):

```
<64 hex of the contract id>  answered  claims 12000 sat in 3 notes
  [x] Claimed       12000 sat out of your balance
  [x] Request       in block 812345  <txid>
  [x] Claim filed   in block 812346  <txid>
  [>] Hub's answer  says 9000 sat is owed  in block 812350  <txid>
  [ ] Back onchain
```

To try a dispute on a test network (refused on Bitcoin's, and only as a
forced close starts), `contract force-close` takes three switches:

- `--dispute` asks the hub, before any note is taken, to dispute the claim
  though it is owed whole, signed with the contract's claim key. Only a hub
  whose `/v1/info` names the feature `forced-disputes` takes it
  ([docs/hub.md](hub.md), "Disputes on request"); any other refuses it, and
  the close is given up with nothing spent. The hub answers that the claim
  is owed nothing, the wallet contests, and its timeout pays the whole
  claim and the hub's reserve. Keep running `contract recoveries --chain`
  until it is `done`: an answer left uncontested pays nothing.
- `--overclaim` claims, besides the wallet's notes, notes it already spent
  in payments its hub finished, as many as the cap leaves room for. They
  stay spent whatever comes of the claim. The hub answers with their
  spends, the wallet finds the answer borne out, and the claim is paid
  what the wallet's own notes recover. Refused if it spent none.
- `--contest-anyway` contests the hub's answer even where its evidence
  bears it out, for the hub to prove it: the claim is paid what the proof
  shows.

For example, on signet:

```sh
licash-wallet contract force-close 3f2a --chain $CHAIN --overclaim --contest-anyway
licash-wallet contract recoveries --chain $CHAIN   # until done
```

`discover` lists the hubs announced on Nostr, at the URLs that answer as
the hub that announced them; with `--swaps`, the swap providers; with
`--bridges`, the NWC bridges open to anyone, those at hubs the wallet
trusts first. It asks the relays `--relay wss://relay.example` names, else
those the wallet's hubs name, else well-known public relays (none on
regtest), reached directly unless through `--tor` or `--proxy`, which add
their onion services.

Hubs are listed best first, and each says how many swap providers
announced on the same relays advertise a way in and a way out of it for
`--amount SAT` (default 100,000), up to what and from what fee: `in 3
providers up to 500,000 sat from 120 sat (0.12%)  out 1 provider up to
200,000 sat from free`, or `no way out now`. The order goes by more than a
hub says of itself: room for a contract, a way in and out, the cost of a
round trip and the providers moving value out. What providers advertise is
a hint, not a promise, and their fees and the miners' are not the hub's. In
`--json` each hub has `ways` (`null` if the providers could not be asked);
with `--swaps` each hub a provider lists has `takes` where it says how much
of that hub's notes it takes now.

`bridge` keeps accounts at NWC bridges ([docs/bridge.md](bridge.md)), for
apps to pay and be paid through Nostr Wallet Connect. `bridge add URL`
registers the wallet's account there, with `--pairing CODE` at a bridge
for its owner only; added again after a restore, it finds the same
account. `bridge adopt [--relay URL]` has the wallet choose one instead
and keep it, never moving it: the bridge it keeps, else one of the open
bridges `discover --bridges` finds that already holds its account (as
after a restore), else one at a trusted hub with the lowest fee
([how](bridge.md#how-a-wallet-chooses-a-bridge)). A bridge's URL is of HTTPS, an onion service or this machine:
plain HTTP across a network, where anyone on the way could answer in the
bridge's stead and take a top-up, takes `--allow-http`. `bridge top-up AMOUNT --bridge URL` pays the account from the hub
holding the most, `bridge withdraw AMOUNT` pays it back, and `bridge rules
--below B --up-to U --daily D [--max-fee F]` tops it up by `bridge run` or
`watch` once it holds less than B sat, up to U, at most D a day, in sat,
counting top-ups still paying. `bridge connect NAME --pay --receive
[--max-payment] [--budget --period] [--qr]` shows an app's
`nostr+walletconnect://` URI once; `bridge revoke KEY` ends it. `bridge
address NAME` gives the account a Lightning Address at a bridge with a
public URL, and `bridge zap-key NPUB` (or `--clear`) names the one Nostr
key whose zaps it takes: without it, none. `bridge show` lists the balance, the apps and the latest
payments, and the wallet's key there. Custodial: the bridge holds what the
account does.

Should the bridge's hub stop cooperating, `bridge export --yes` freezes an
owner bridge for good and imports its notes; for an open bridge, its
operator exports them to the wallet's key with `licash-bridge export`, and
`bridge import FILE` imports them. The export holds the refunds of the
bridge's payments stuck on the hub too, claimed once their locks expired
at depth on Bitcoin. Imported notes and refunds are never in the balance
nor spent: a recovery contract at their hub claims them only within the
cap its own notes, locks and funding leave, leaving them out if they would
make the claim unsound. `bridge imported` lists them, and `bridge discard
SOURCE` forgets them, for the operator to unfreeze the bridge: refused
while a recovery that is not over (done or lost) claims some. Those a
finished recovery claimed stay, listed as claimed: no longer the bridge's,
their hub refuses them there.

A wallet without contracts of its own (on a phone, say) can be protected
by another of its owner's that has them (on a laptop or a server), its
recovery device (as the Android app calls it). `device pair [--qr]` on
that one shows a pairing code, a new one each time
and kept nowhere: its key for it derives from the seed, so a restore
imports all the same. `device export HUB --to CODE --out FILE --yes` on
the first freezes HUB there and writes its notes at HUB, and the refunds
of its payments stuck there, sealed to that code; `device import FILE`
imports them on the other, as a bridge's are. Frozen, the wallet pays,
locks and refreshes nothing at HUB, nor do its own
recoveries claim those notes; it still receives there, and the same
export again, to the same code, hands over what arrived since. `device
exported` lists the hubs frozen. To undo it, `device discard SOURCE` on
the wallet that imported (as `device imported` lists it), then `device
unfreeze HUB --yes` on the one that exported: a note claimed by both
wallets is void for both, and one spent at its hub is lost to the other's
claim. A build before this one, or a copy of the wallet's file from
before the export, knows of no freeze: back up again after exporting.

With `--tor`, the wallet reaches hubs, swap providers and Nostr relays,
onion services included, through a Tor client of its own (Arti), which
keeps its state in `tor/` next to the wallet file. Each payment it takes
from an inbox, each payment on from an extra code, each check of whether a
payee collected a payment and each refreshing at a hub runs on circuits and
connections of its own; the rest shares one circuit per host. `--proxy
socks5h://127.0.0.1:9050` goes through a Tor daemon instead, without
that split. A hub that is an onion service needs `--tor` or such a
proxy: without one it is refused with an error, never looked up through
the system's DNS.
