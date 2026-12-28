# Hub service reference

`licash-hub` serves a hub (`crates/licash-hub`) over the HTTP API of
`crates/licash-api`. `licash-hub --help` lists the commands, flags and
environment variables.

```sh
licash-hub --data ./hub init
licash-hub --data ./hub run --listen 0.0.0.0:8338 --chain esplora+https://esplora.example/api \
  --notify tgram://BOT_TOKEN/CHAT_ID
licash-hub --data ./hub status
licash-hub --data ./hub events --follow
licash-hub --data ./hub dashboard
```

<a id="what-the-hub-charges"></a>
A hub charges for what it does unless told otherwise. A payment, and each
branch of a lock, pays `base + a fee for each note made for others than the
hub`, flat: the same whatever it moves, as the hub cannot read the amounts
of the notes it spends. It is a public number in the spend (its `fee`), the
hub counts it as its income in a table, and no note is paid to it. By
default it is 1 sat and 0.1 sat a note, to the millisatoshi.
`--spend-fee-base` sets the first on a payment, `--lock-fee-base` and
`--refund-fee-base` in a lock's pay and refund branches, `--output-fee-msat`
the fee on a note, in thousandths of a sat, for all three. A base is in
sat, of up to three decimals (`--spend-fee-base 0.25`); 0 on each keeps the
hub free (`run` logs what it charges as it starts). The fees of the swap
providers keep their base and parts per million.

A hub takes a dust donation below its fee: a spend, not a lock, whose single
output pays the hub's own address 0 msat, all its value its fee, which is
more than 0 (a spend with none is no donation). A wallet so gives the
hub a remainder too small to pay out (it offers at most 10 sat, a cap no hub
checks), and the hub counts it as income. It names `dust-donations` in the
`features` of `/v1/info`.

A branch makes at most 64 notes, and it is the fee on each that prices them,
flat: each costs its own range proof, so work grows with their number alone.
A hub takes more than 16 only while every contract it has not ended is of
graph 20 or later (`licash::recovery::WIDE_FROM`) and it quotes one: a
contract of a graph before reads no spend of more, and the hub could not cite
one against a claim of its notes. Before then it refuses a branch of more
(`invalid`), and `/v1/info` tells the most it takes as `max_outputs` (absent
is 16). A spend or lock short of its fee, or of more notes than that, is
refused before its witness is verified.

A lock may wait for a Bitcoin transaction `X` instead of a preimage, under
the same gate: `POST /v1/lock` with `transaction`, `X` without witnesses,
which must hash to the terms' txid, fit the contracts' transaction limit and
not be a coinbase; the terms' `start` is at or past the block the hub has
scanned, and their depth at least `--tx-lock-min-depth` (6). The hub records
`X` and any other transaction that spends one of its inputs, in blocks
strictly between `start` and `expiry`, deleting them if a reorganization
takes their block. `POST /v1/lock/{id}/decide` issues the Pay once `X` is
buried at the lock's depth, the Refund once such a conflict is, and the Pay
once neither is by expiry and depth (`licash::recovery::tx_lock_owes`); until
then it is `unexpired`. The ledger keeps these in the `tx_locks` component,
which a hub of before is given, empty, when it first opens its file.

A lock may also be paid by a scalar `t` of a point `T` (`LockTerms::Point`,
a certificate of its own, `LICASH-SRC` tag 5) instead of a preimage: its
activation on Bitcoin is the same and reveals 32 bytes, which are `t`. The hub
admits one only while every contract it has not ended is of graph 21 or later
(`licash::recovery::POINT_LOCKS_FROM`) and it quotes one, and names
`point-locks` among the `features` of its info only then; before, `POST
/v1/lock` of one is `unavailable`, and a lock it admitted is served whatever
is read later. Everything else of a lock is as a hash lock's: `settle` takes
`t` in `preimage` (a hash's preimage, or any other scalar, is `preimage`
refused), `refund` and early releases are unchanged, an activation of `t` is
found by its point, alerted if the lock was refunded, and cited as the
scalar against a claim of its Refund, and `GET /v1/lock/{id}` says `kind`
`point` with `t` as `preimage` once known. The hub mints and locks its own
notes under hashes, never under a point. Its ledger
(version 8) gives `locks` and `activations` a nullable `point`: a ledger of
version 7 gets them empty at its first start, and reads the point of the
activations it scanned before when it admits its first point lock.

A signature lock (`LockTerms::Signature`, certificate `LICASH-SRC` tag 6) pays on a BIP340 signature over its proposal ID and an order commitment. A hub with `--contracts` quotes graph 22 (`licash::recovery::SIGNATURE_LOCKS_FROM`) by default, advertises `signature-locks` and admits these locks, whatever the graphs of its live contracts. Without contracts `POST /v1/lock` returns `unavailable` for this kind. Existing contracts keep the programs they opened under, and an opening already under way at graph 21 finishes at graph 21. Graph 23 (`licash::recovery::PARTIAL_OWN_FROM`), which adds no lock kind, is quoted by default where the program reads it, and an opening already under way at graph 22 finishes at graph 22. Graph 24 (`licash::recovery::SIGNED_INPUTS_FROM`), which adds none either, is quoted by default in its place where the program reads it, and an opening already under way at graph 23 finishes at graph 23. A holder of a graph 21 contract can claim no signature lock funds on Bitcoin. Its program also can't read a signature lock the holder paid, so such a holder can claim again the notes spent into one, which costs the hub up to that contract's cap. This is accepted while Licash runs on test networks.

`POST /v1/lock/accept` takes the signature. `GET /v1/lock/{id}` reports `kind` as `signature` and returns the signature as `acceptance` once known. An activation on Bitcoin (`LICASH-ACT\x02`) reveals all 64 bytes. The hub keeps the signatures of a block first, checks them against the unpaid locks while its ledger serves, and counts the block as scanned once its activations are recorded: a block of many signatures delays the scan, not the requests. A hub citing the signature against a refund claim must disclose it in two consecutive slots.

On upgrade the hub creates empty `signature_locks` and `notices` components. The first keeps signature settlements and scanned activations. The second serves encrypted notices for point and signature locks through `POST` and `GET /v1/lock/notices`. The public feed exposes the lock ID and timing. It contains no recipient field. A notice of a settled or expired lock is refused, and each notice kept deletes up to 64 notices of locks settled or expired at depth, oldest first. Sequence numbers are never reused: each start of the hub but its first raises them above the clock, in microseconds, so that a hub restored from an older copy numbers no notice at or below one a wallet has read. Keep the clock of a restored hub right.

A note is of any amount from a millisatoshi, as one note; its amount is
known to its owner and hidden from the hub, except where it is issued in
public (a swap provider's lock, a mint). Only on Bitcoin are
amounts whole sats: a contract's cap and price, payouts, and a
claim, which pays the notes it names to the sat below. A wallet pays the
notes the hub knows the amount of to itself (`refresh`) to hide them.

`POST /v1/settle` carries no signature: whoever holds a hash lock's preimage
may ask it. The pay outputs were fixed when the lock was made, so the
issuances it returns pay only the lock's payee, and asking again returns the
same ones.

A lock is refunded once it expired at depth unactivated, or at once if the
owners of all its pay outputs give them up: each signs her notes' identities
over a release (`licash::release`), and whoever holds them all asks
`POST /v1/refund/released` with the lock's id and the releases, answered
with the refund's issuances as `/v1/refund` is. A hub that answers it names
`refund-released` among the `features` of its info. It refuses a lock of its
own notes, one that pays the hub (its payment decides it), releases that do
not give up each pay output once or that its statement does not read as
voiding the notes they name, a lock paid, and a release of a note a claim on
Bitcoin holds, which may be paid there; it asks nothing of the lock's
time or activation. A lock refunded on a release is never paid, and its
fee is the refund branch's. The hub keeps the releases (the tables
`releases` and `released` of the ledger, version 7: a ledger of version 6
gets them empty at its first start) and cites them against any claim of the
notes they gave up, as it cites an owner-signed spend. A lock refunded so
and activated in time raises no alert, as its pay is given up.

A lock request the hub refused, and never admitted, is voided by
`POST /v1/lock/void` (the feature `lock-void`), with the body of
`POST /v1/lock`: the hub issues its refund branch, which its owners signed
with the rest, at once, retires its inputs by the request, and counts the
refund fee. It checks the refund branch's fee floor, the witness and that it can
cite the spend, and nothing of the lock's checkpoint, timing, sync, or the
pay branch's fee. A lock it admitted is `admitted`, and a voided request is
never admitted after: `settled`. The hub keeps the request in the `voided`
component, which a hub of before is given, empty, when it first opens its file,
and cites it against any claim of the notes it retired.

The wallet gives up what a lock pays it with `Wallet::release_incoming`,
which records the release (table `lock_releases` of the wallet, version 9: a
wallet of version 8 gets it empty at its first open) before returning it, and
then never claims that lock with a preimage nor files it in a recovery. It
refuses a lock settled or claimed already, and one with an output of the
identity of a note it ever held, which the release would void. The payer
asks `Wallet::refund_released` with the releases of the others, adds its
own for the change it keeps in the pay branch, and keeps the refund as any
refund of the lock is; it asks only a hub naming `refund-released`.

Fees may change at any restart, but a wallet holding a recovery contract
agreed to those charged as it opened, and no more: it stops paying a hub
that charges more, in any fee, until its owner approves the new fees by
hand. With `--contracts`, the hub keeps what it charged with each opening
(in `<data>/hub.sqlite`) and `run` warns, as it starts, of how many
contracts it signed opened for less than it charges now. Nothing else is
done with it.

`status` shows income, released payments and open locks. `status --details`
adds the internal note and event counts; `status --json` keeps the full
machine-readable statistics. Normal text logs omit timestamps and Rust
targets. Configuration is diagnostic detail (`RUST_LOG=debug`); warnings
remain visible. `--log json` retains structured logging.
`RUST_LOG=info,tower_http::trace=debug` tells each request's method, path,
status and `latency` as the hub measured it, from its headers read to its
answer, its body's arrival included: compared with a wallet's own timing of
it, what was the network's. Adding `licash_hub=debug,licash_hub_service=debug`
tells how long each request waited for a worker thread and ran there
(`queued_us`, `ran_us`; the rest of its `latency` is its body arriving over
the network), each offer and release by stage, in microseconds, with
counts of inputs and outputs alone, and each use of the ledger (`ledger
written`, `ledger read`) with where it was asked from, its wait for the one
connection all share, its run, its commit and its wait for another's
commit (`waited_us`, `ran_us`, `committed_us`, `settled_us`), and the
writes of the batch it committed, if it did (`batch`).

`dashboard` opens on activity, fees, notes outstanding and contracts.
Activity counts transfers, paid locks, refunds and double spends. A private
amount is unknown, not zero. Revenue keeps ledger fees separate from prices
agreed when signing contracts, which may never be collected. Ledger compares
public issuance with fees and payouts. Contracts shows caps, collateral,
opening stages and time to expiry. Signed, unexpired contracts are an
estimate: signing does not prove that the funding confirmed. Adding caps
cannot tell how much of the private balances they protect. Health includes
the service at `--url`, its chain scan, alerts and the payout watch.

It reads the files in `<data>` only, beside the running hub or
without it, and never writes or migrates them. History comes from the
records themselves, over a range of 24 hours to all of it (30 days at
first, or `--range`) against the range before; what no record dates, such
as the collateral, is as it stands now. Arrows or digits turn the pages,
`[` and `]` the range. Tab chooses a list, up and down select a record,
Enter opens its snapshot and Esc returns. `--json` retains the previous
page layout for scripts: its volume totals include only visible amounts.
Transaction fees include their share of the processed input, while contract
prices are relative to their cap. A read failure keeps the last good data
and the help/quit keys; `?` shows the error detail.

`--network` (`bitcoin` by default, or `regtest`, `signet`, `mutinynet`) is
the chain `--chain` must follow: the hub scans no other. The signets are for
testing only: header checks cannot tell their blocks from forged ones.
Mutinynet's blocks come every 30 seconds, 20 times as quick as signet's.
The hub counts every window, depth and margin in blocks all the same, as on
signet, so that they last a twentieth of the time there: for its tests to
meet reorganizations with. What is told in time is told in its blocks':
the dashboard (give it `--network`, or `LICASH_HUB_NETWORK`), and a
contract's interest by the year, which counts the year of its blocks
(1,051,200 on Mutinynet, 52,560 elsewhere).

The hub takes the chain `--chain` serves as the best chain, and checks only
that each block extends the last one it scanned (a reorganization is
rewound). It does not check that the source is up to date: a node that is
stalled, or on a minority chain, shows the hub a stale tip, and the hub
times its locks and refunds by it. Keeping the node synced to
the network, and well connected, is the operator's job: name a node you
run, and watch its tip against others.

`<data>/seed` makes every key of the hub: those its notes are issued
under, its own address and its Nostr key. Keep a copy
offline. Whoever else reads it makes notes the hub takes for its own, and
spends them at the hub, or at swap providers that pay them out, and claims
its contracts' collateral. It is not all there is to guard. Worth funds to
whoever reads them too: `hub.sqlite` (the ledger, and the openings and the
pinned responses the hub signs its contracts with), the login of the
Bitcoin Core wallet that funds contracts (it spends that wallet)
and `tor/state` (the onion address). `init` makes `<data>` its user's alone: keep it so, on
an encrypted disk, and keep on this host only what the hub needs there:

- A Core wallet of its own for contracts (`--contracts-wallet`), funded
  with what the hub may lock, and what contracts return paid to a wallet
  whose keys are offline (`--contracts-payout-wallet`, below).
- A Core login that does only what the hub does (below).

Back up `<data>` continuously, to another host. `hub.sqlite` holds the
ledger, the inbox, the openings of
contracts and the responses pinned, in one SQLite database, so that one
consistent copy of it (`sqlite3 hub.sqlite ".backup FILE"` or
`VACUUM INTO 'FILE'` while the hub runs, or its files copied with the hub
stopped) holds all of them as of one moment. It is not all of `<data>`:

- `seed`, once.
- `hub.sqlite`, copied as above, never as a bare file while the hub runs
  (it is in WAL mode).
- `opening-instances/`: the garbled instances each contract kept, the
  largest part of `<data>`. Without them the hub still responds and
  asserts, but answers no challenge of its assertion, and a challenge
  costs the holder only its fees, so every holder who claims more than
  she is owed is paid all she claims, with the hub's reserve. The hub
  alerts at start for each contract whose instances are missing.
- `header-chain/` and `sp1-proofs/`: the header chain's receipts and the
  proofs of disputes under way. Without them the chain is proven again
  from its start ([The header chain](#the-header-chain)).
- `payouts.json`, `notify.json` and `tor/state`.
- `backups.sqlite`, the backups the hub keeps for wallets, copied as `hub.sqlite` is, if at all: Litestream below replicates only `hub.sqlite`, and a hub or standby restored without it keeps no wallet's backup, which each wallet finds at its next check and pays to write again.

Never back up, sync or restore `contracts-instance`: it names the copy of
the hub that took its contracts over ([Taking over](#taking-over)), and
a copy holding another's would lead beside it. Nor `ledger-generation`:
it binds `hub.sqlite` to the data directory that serves wallets from it
(below), and a copy holding it would serve beside it.

Copy the database first, then the files: an instance or a receipt is
written before the database names it, and none is removed, so files
copied after the database cover all it names. Outside `<data>`, back up
the Bitcoin Core wallet that funds contracts (`backupwallet`; its keys are
not made from `seed`, and it holds the fee coins the hub's answers need).

What a copy loses grows with its age, so take it as often as the hub
changes, not daily. Litestream (0.5.18, tested in regtest under payments
and disputes, to a file replica) ships each database's WAL to its replica
every second; its other replica types (S3 and the like) are in its own
documentation:

```yaml
dbs:
  - path: /DATA/hub.sqlite
    replica:
      type: file
      path: /REPLICA/hub
```

Sync the other files of `<data>` beside it, every few seconds (as with
`rsync`), leaving out the databases, their `-wal`, `-shm` and `.lock`
files, Litestream's `.hub.sqlite-litestream`, `contracts-instance` and
`ledger-generation`: a file synced later
than the database that names it is missing from a restore, which the
hub's alert at start tells of. Restore with `litestream restore -o
<data>/hub.sqlite file:///REPLICA/hub` first, then the files. Keep Litestream
running whenever the hub is: it takes over the checkpoints, and commits
made while it was stopped may be missing from the replica (upstream issue
1540). Whatever it had not shipped when the machine is lost, a second's
writes, is lost with it, as with any copy.

Each paragraph below says what an older copy loses;
for contracts, the worst is an opening signed after the copy. A copy older
than an answer of a one-time key is answered again from the hub's
witnesses ([Contract witnesses](#contract-witnesses)), not decided anew. The hub's
keys for each opening come from a secret drawn for it alone and kept only
in `hub.sqlite`, not from `seed`: a hub restored without it neither answers
its holder's request (her timeout pays her all she claims, with the hub's
reserve) nor posts its default at the close. Spends made after the copy
are lost too: the notes they spent are taken again, and claims of them are
paid in full.

Restoring on another host, while contracts may be in dispute:

1. Fence the old host's ledger and wallet: stop it, and revoke its Core
   login (and an LND login an earlier release used). Two copies answering one claim are kept to the same
   answer by the witnesses ([Contract witnesses](#contract-witnesses)),
   and a copy superseded opens no contract ([Taking over](#taking-over)),
   but two copies serving wallets fork the ledger, and two spending one
   wallet race for its coins. Never start the hub from a snapshot of a
   live VM, nor keep one serving wallets beside it.
2. Restore the newest copy into `<data>`, with the same Core wallet.
3. On other hardware, delete `sp1-proofs/bench.json`: it is the old
   device's speed, matched by kind (`cuda` or `cpu`) alone, and the hub
   admits and proves by it (below).
4. Take the contracts over, `licash-hub contracts-takeover` with the
   witness flags of `run`, then start the hub with `--respond-only`. It
   plays the disputes that began while it was down, however long ago, as
   far as their windows allow, and serves nothing but `/health`. Read its
   alerts: missing instances, its header chain and its prover. Go on to step 5 before the earliest of their
   locks expires.
5. Only once the copy is known to be the newest (an older ledger takes
   spent notes again) and no other copy serves wallets, stop it, promote
   it with `licash-hub ledger-promote` (the seed's, with the hub stopped),
   start it as a whole (without `--respond-only`), and open its public
   route.

The hub's first start serving wallets binds `hub.sqlite` to its data
directory: a random generation, kept in the ledger and in
`<data>/ledger-generation`. A ledger restored or copied into another data
directory finds its generation without that file there, and `run` holds
it to responding only (as `--respond-only`, contracts or not), with an
alert, until `ledger-promote` gives it a new one. It holds a copy, not
the directory it was copied from: that one serves its own ledger still
wherever it starts, which is why step 1 fences it. A crash of the first
start between the two writes holds the ledger too; promote it.

Restoring in place, on the same host, leave `<data>/ledger-generation`
as it is: a copy taken before the hub's first start under this release
has no generation, and is held until promoted, but a later copy has the
one the file names, and serves. Nothing tells that copy from the ledger
it replaced: start it only once it is known to be the newest, as step 5
says.

A contract's response window (12 blocks at least on signet, 144 on
Mutinynet, 72 minutes there) is how long the hub may be down
while a holder exits, from her request to its response confirming: a
restore must fit within it. So must it fit within the window to answer a
challenge of a proof the hub asserted (12 blocks on signet, 144 on
Mutinynet), which its holder may publish at any block of the challenge
window: unanswered, it pays the claim all it asks and the hub's reserve.

The ledger's writes are committed together: those asked while one runs
join its batch, and the last of them commits it with one fsync (or the one
ending at 64 writes, or 10 ms past the first's end); those asked while it
commits make the next. Each is answered once its batch is durable, as a
read that saw one is; one failing undoes itself alone. A batch that fails
to commit, or whose transaction SQLite ends under it (as on a full disk),
halts the hub, as answers may have been read from it: free the space and
restart it.

Never replace `<data>/hub.sqlite` while the hub runs: the hub halts, and
`/health` answers 503, until it is restarted. There is no migration: a
database or file of an earlier layout (`deposits.sqlite`, `lightning.sqlite`,
`inbox.sqlite`, `openings.sqlite` or `responses.sqlite` in `<data>`, a
`hub.sqlite` of an earlier schema) is refused by name, never read nor
replaced, and a hub is made anew.

A spend's offer (its grant) its payer never released within a day is
deleted, so that offers never made into spends cost no row for good; a
wallet releasing it later offers the spend again. They are looked for
hourly among the grants not yet released alone, indexed apart: a hub's
ledger of an earlier release gains that index the first time it is opened,
in a fraction of a second for hundreds of thousands of grants. One note is offered in at
most 8 spends per run of the hub, released or not, and in as many again whose
offer each note's hold key signed (`holds` in `POST /v1/offer`): its
owner's, which a payer who knows the note, having made it, can't sign, so
can't use up. An offer that its notes' hold keys did not sign never consults whether a
note is spent, since a payer could poll it to learn when her payee spends
the note: it is answered as if no note were spent (a grant, or `Fee`,
`Reissued` or `Offered` by the same rules as for an unspent note, its offers
counted the same), and what is refused is its release, which needs the notes'
owners' signatures: `Spent` if one is spent by another proposal. A grant of
it left unreleased is deleted after a day. Only a held offer, verified
first, is refused `Spent` at its offer.

An offer or a release asked again, once its proofs are verified, is answered
from the ledger by a read: no grant is derived again and nothing is
committed.

The hub reads no file but its own: it keeps no record of a provider's
swaps, and runs beside a swap provider (`licash-swaps`, see
[swaps](swaps.md)) on its own data, which it never opens. The `--lnd`,
`--ln-*`, `--swaps*` and `--deposit-*` flags and `--allow-unbacked-locks` are
gone: remove them from the hub's command.

The hub watches for value made with its seed outside its ledger. It cannot
tell a note from its own, nor read its amount, but it counts what it knows
in public: the value it issued (its own locks paid: mints and contracts'
funded notes), the fees it counted, what its locks paying it alone moved to a
payment outside the ledger, and what it paid out on Bitcoin, which the
hub's claims and cooperative closes tell it (`Hub::record_payout`). Spends
move value between hidden amounts and keep it, so once more left the ledger
than it ever issued, some was made outside it: the `excess`, in `status` and
on the dashboard. It looks every 30 seconds. On more excess than it knows
of, it alerts the operator, and the watch stays paused, telling of nothing
more, until resumed. The hub pays nothing out itself: warn the providers
paying its notes out. The dashboard's health shows it. Treat the seed as
stolen: look at the alert and the ledger, then `licash-hub resume-payouts`
resumes the watch, beside the running hub (within 30 seconds) or without it,
taking what the ledger shows then as known. This tells late, only once such
value exceeds all the hub's outstanding value, and is no reason to keep the
seed less safe. What it knows is in `<data>/payouts.json` (`baseline`, the
excess known in millisatoshis, and `paused` with the reason). A hub that
never ran the watch has none: it takes what its ledger shows at its first
look as known, alerts if that is any, and pauses nothing. A file that does
not read pauses, and is left as it is.

Only a hub that knows of no such excess is told of forged value alone. A
`hub.sqlite` restored from an older copy shows the same as a theft: what it
issued since that copy comes back to it, never issued as far as it
remembers. And once some is known, the excess rises as holders spend the
hub's own notes, so a resumed hub pauses again, and is resumed again, until
the most there ever was is known. From then on it tells only of more.

With `--tweaks` (and `--chain`), the hub indexes the silent payment
(BIP352) tweaks of the chain's blocks from `--tweaks-from` (by default, the
tip at the first start) in `<data>/tweaks.sqlite`, and serves them to light
wallets at `/v1/chain/tweaks`. Deleting the file only loses the index.
It holds at most 4 tweak answers at once, from their reading until sent
(or 2 minutes), and answers the rest unavailable: put a cache in front of
it, which serves settled ranges without asking.
A block the index fails on is tried again after a wait that doubles each
time, up to 5 minutes; stuck at one block for 30 minutes, the hub alerts
its operator (`--notify`). An Esplora that tells part of a transaction's
spends in a block's pages, as mempool's backend does past its 13th
input, is asked for that transaction alone.

The hub keeps the payments it releases for their payees when their payers
ask and the spend pays it at least `--keep-min-fee` in all (2 sat by
default, its regular fee counted, told as `keeping` in `/v1/info`), for
`--keep-days` (1461, four years, by default; told as `kept_for_secs` in
`keeping`, at least 1), in `hub.sqlite`: a payment kept longer is
forgotten, and its payer then mails it or hands it over. That prices the inbox against a flood of tiny
payments without the hub's learning what any pays; a spend paying less is
released all the same, not kept, and its payer mails it or hands it over.
`0` keeps every payment asked. Payees collect them at
`/v1/inbox` and tell their payers they have them, through the hub, without
Nostr. Anyone sees the inbox's feed, which tells how many payments were
kept, not whom they pay or how much. Losing the inbox's rows only loses the
payments kept: their payers send them to the payees' mailboxes on Nostr
once no acknowledgment comes.
A payment kept may carry a note its payer sealed for its payee: always
528 bytes, whatever it says or if it says nothing, so the hub reads nothing
of it; the hub names the `note` feature in `/v1/info` and refuses a note
of any other size. Payers ask a hub not naming it to keep none.

The hub advertises `inbox-batches` for [compact public reads](spec/15-delivery.md#shared-inbox-batches). A cache can serve closed batches for up to an hour. Respect `no-store` on the head and open batches. Older wallets keep using `/v1/inbox`.

Opening a previous release's inbox upgrades its schema to version 2 by adding a nullable column. Old receipts remain readable in place until their usual expiry. New receipts reuse the ledger's signed spend and unlock when the bytes match, storing the sealed note separately. Keep the inbox and ledger together when backing up `hub.sqlite`. Older binaries refuse the upgraded inbox.

The hub also keeps backups for wallets, on by default: sealed objects of exactly 32 KiB each, which wallets write and read at `/v1/backups/{id}` (the id is 32 bytes in lowercase hex, which the wallet makes up). `POST /v1/backups/{id}` takes a JSON `{"payment": {"spend": <Release>}, "object": <hex>}` and answers `{"kept_until": <unix seconds>}`; `GET /v1/backups/{id}` answers `{"object": <hex>, "kept_until": <unix seconds>}` to anyone who asks, with no authentication, since only the wallet that sealed an object can open it. A write is a POST, not a PUT, because wallets' transports only get and post JSON. It is paid by ecash: the spend, released by the hub as it releases any spend, pays the hub `--backup-price` (2 sat by default) in its public fee beyond what the spend itself owes, the rule of a contract setup's payment, and keeps the object for `--backup-days` (90 by default, at least 1) from its write. A write of the same object under a fresh spend renews it. `payment` is tagged (`spend`) so that a provider of backups apart from hubs can take another way to pay without changing ids, objects or reads. `/v1/info` tells the terms as `backups` (`price_msat`, `kept_for_secs`), not part of the hub's identity, and only while it keeps backups: `--no-backups` (`LICASH_HUB_NO_BACKUPS`) turns it off, and the paths are then not served.

The refusals are problems like the others: 400 `invalid` for an object of another size, 402 `unpaid` for a spend paying less than the price (nothing is released), 409 `taken` for an id that holds another object or a spend that paid for another object (nothing is released), 507 `full` for a new id when the hub keeps `--backup-max-gb` (10 by default, 32 KiB each) already, and 404 `unknown_object` for a read of an id that holds nothing now. The same spend and object written again, as when the answer was lost, is answered the same with the object's current `kept_until`. The release of the spend is idempotent, so a wallet may release it itself first. A spend pays for one of the hub's services only: one that paid for a setup's check is refused as a backup's payment (409 `taken`, nothing released) and the reverse, and a spend that paid for the same service is answered again. The hub records which in `hub.sqlite`, in the write that releases the spend, so a spend a wallet released itself is taken once by either. A spend released before this version has no record, so the first service to take it after the upgrade has it. On upgrade the hub creates an empty `paid_for` component, with no step of the ledger's version. An older binary opening it ignores the table and does not enforce the rule.

A wallet opened with its seed (stored with it, or deriving the keys from it in memory) writes a checkpoint of what it needs to restore (its spendable notes with their keysets, each hub's URLs, address and inbox cursor, its counters and its extra codes' labels, not its history or what is under way) to every hub it trusts that keeps backups, at most once a day each, when it changed (its own payments for backups and the inbox cursors, which anyone's payment there moves, not counting) or when the newest write expires within 30 days. It cuts the checkpoint into at most 16 objects and seals each (XChaCha20-Poly1305, keys derived from the seed and the network, the object's id as associated data), so every object is 32 KiB of noise to the hub. The id of an object is a hash of an id key derived from the seed, the hub's identity (not its URL), the day, a slot and the part, so no id is written twice and a hub cannot tie an object to another or to the wallet. Each hub gets its own random time of the day, each part is paid for by its own spend, and the wallet skips a hub that asks more than 5 sat an object or where it holds less than 1000 prices. Once a day, at another random time, it reads one object back at each hub and compares it with what it wrote, and writes again where one is missing or altered. To restore from the seed alone, given URLs of hubs, a wallet reads from each hub that keeps backups the newest day holding an object that opens under its keys (probing ids from today back as far as the hub keeps them, a handful of reads a day), takes the newest whole checkpoint of all hubs, adds its hubs, keeps its notes, then asks the hubs about the notes (dropping those proved spent and recovering their change) and looks through the inboxes from the carried cursors; it may be run again, merging, for a hub that was unreachable. The app layer may also hand the wallet opaque records (a contract's state, say), each a large body written once as objects of its own at every hub and listed in the checkpoint with a small status and the places the body is kept, which a restore returns, with the notes a contract's recovery claimed. The format and policy are in `crates/licash-wallet/src/checkpoint.rs`.

The hub keeps the objects in `<data>/backups.sqlite`, apart from `hub.sqlite`: it holds bulk data and losing it loses only the backups, which wallets then write again. It has two tables that are not joined: the objects (id, body, expiry) and the spends that paid, so that none pays twice. Nothing records which spend paid for which object, so the store links no payment to an object. The hub still sees when and from where each request arrives. The spends recorded are kept for good, 32 bytes each, because a forgotten one could be replayed to pay again. Expired objects are forgotten at the next write. For the disk: 32 KiB per object means 90 days of 1,000 writes a day take about 3 GB, and `--backup-max-gb` bounds the objects whatever is written.

The hub takes no deposits on Bitcoin and runs no Lightning gateway: it
converts nothing. Coins become notes, and notes pay and receive over
Lightning, through swap providers ([swaps](swaps.md)), which ask the hub
for locks of their own notes. It quotes the slim graph (18 and later), which
has no reserve of the holder's and no default close deposit; contracts of an
earlier graph are not opened at it, and a wallet refuses them.

On the clear web the hub (like the bridge, a swap provider and the
observatory) speaks HTTP/1.1 to at most 1,024 connections at once,
closing any more as they arrive, and closes a connection whose request
headers take more than 30 seconds to arrive, or that stays idle that long
between requests. Its onion service takes at most 128 streams (16 per
circuit), each given 120 seconds for its headers.

The hub serves at most 256 requests at once (`/health` aside); any past
them receive 503 at once rather than wait
in a queue. A request is served once its body has arrived, so that an
upload slow over Tor holds none of those places: up to 1,024 bodies may be
arriving at once, no more than 1 GiB of them in all (256 of the largest,
4 MiB). A request whose body is still arriving 60 seconds after its head
is refused, so stalled uploads keep no place for longer. A swap provider
serving on its own bounds its requests alike. Contract requests
are outside those 256, under budgets and times of their own.

Wallets running in a web page reach the hub from another origin, so its
API (and a swap provider's) answers any origin (`Access-Control-Allow-Origin:
*`), refusals included, and answers a browser's preflight of a JSON POST
itself, before the limits above, for a day. Nothing is allowed with
credentials, and no method or header beyond GET, POST and `Content-Type`:
the API trusts nothing ambient (no cookie, no `Authorization`, no
address), so a page asks only what any program can. Uploads of a
contract's setup parts, which carry headers of their own, stay out of a
page's reach. A reverse proxy in front of the hub must pass these headers
on and add none of its own.

Contract HTTP requests have separate admission budgets for new openings,
progress and instance downloads; excess requests receive 503 before body
buffering or node RPC. One source (an onion circuit, an address, or a trusted
proxy's client) has at most 8 contract requests in flight at once; more
receive 503 at once. Instance uploads are taken 6 at once for all openings
and 3 at once for one opening (a holder uploads 3 at a time); one more
receives 503 at once, none waits for a place. An upload that sends no byte
for 60 seconds is cut and frees its places, and one takes at most 30 minutes
in all.
Admission lasts through response delivery, with a five-minute deadline for
request handling. An opening's first request takes at most 1 MiB, and
each next message (her commitment and openings, about 2.3 MB each at 78
instances, 3.5 MB on BLS12-381) at most 16 MiB. Requests about a contract opened (folds, evidence,
proofs) take bodies of at most 256 KiB, which must arrive within 30
seconds. Each such route reads up to 32 bodies at once, and answers two
requests at a time only once their bodies have arrived, so clients
stalling their bodies hold no place to be answered in. An instance upload
is read, and takes a place, only once its opening is known to
await instances: of an opening unknown or past them, it is refused unread.
A holder turned away as unavailable asks again after a
jittered wait that doubles from about 2 seconds to 30, for up to 3 minutes:
in place for an opening under way (an instance upload cut short too, which
a 25 MB body (66 MB on BLS12-381) learns of as its connection closed rather than as the 503,
and a 503 whose body that close broke off still counts as the 503;
not one whose answer alone was lost, which the opening's resumption sends
again only if the hub did not answer it),
and from a new quote at an opening's start, at most twice. Onion services accept at most 128 streams (16 per circuit) and allow two
minutes to receive HTTP headers, without limiting a valid response's duration.

With `--nostr-relay URL --announce-url URL` (and `--chain`), the hub
announces itself on Nostr relays for wallets to discover, under a key
derived from its seed that `/v1/info` names. Outside regtest, an announced
URL is `https://`, or `http://` of an onion service: the hub refuses to
start with a plain `http://` one of a public host, and refuses to announce
any other on its network; wallets and observatories skip it too, and an
announced URL of a host that is not public (a loopback, private or
link-local address, `localhost`, or a local-only name). `/v1/info` also
names the
relays of its wallets' mailboxes, where payers send them payments and
wallets leave bearer drops (a bearer note, encrypted, for a small QR code):
those of `--nostr-relay` unless `--mailbox-relay` names others. Wallets read the
first 8 of them only and, outside regtest, reach those among them that are
`wss://` of a public host, or onion services. Reaching a hub, a provider or
a relay directly (not through Tor or a proxy), a wallet resolves a public
name once and connects only to its public addresses, so a name cannot lead
it to its own machine or network once resolved; an IP address, or a local
name such as `localhost`, is reached as given. The same address check
applies to HTTP destinations and redirects the wallet resolves for a
`socks4` or `socks5` proxy. With `socks5h`, the proxy resolves the name
and must enforce that policy itself.

`/v1/info` tells the version of the Licash protocol the hub speaks
(`protocol`, `licash_api::PROTOCOL`, 1 now), for any implementation to
name: raised with any change to the API's JSON bodies, the notes they
carry, the messages opening a contract, or the contracts' transactions and
programs, that a side speaking the version before cannot take. A change
both take (a field one may leave out, a feature named in `features`)
leaves it. Byte-exact tests of what an opening's first exchange carries
(the quote's answer, her opening, her Open and the hub's Terms) fail on a
change to their encoding, to be made with a raised version. It tells the
software too (`software`): its name and major version only, `licash-hub`
and `0`, say. With `--tell-revision` (`LICASH_HUB_TELL_REVISION`), also
the revision it was built of (`LICASH_REVISION` at build time, as CI
builds the images), off by default: a revision would tell anyone which
hubs a flaw disclosed in it is in (and an observatory recording each
change of a hub's info would keep a public timeline of its deploys).
Neither is part of the hub's identity.
A wallet opens no contract at a hub telling another protocol than its
own, saying both, before it sends or pays anything; it pays and receives
there all the same, and a refusal by a hub that last said another names
both. A hub telling
none, older than these, is not known to differ: a wallet opens a contract
there as before, and a refusal of its first message says the hub may be
older.

With `--contracts` (and `--chain` naming a Bitcoin Core node's JSON-RPC,
with a wallet), the hub opens recovery contracts with its wallets: each
locks collateral of the node's wallet behind the wallet's notes at the hub,
up to a cap, until the contract's close. `--contracts-wallet URL` names
another node's wallet instead, by its JSON-RPC as `--chain` takes it
(`http://host:port/wallet/NAME?cookie=PATH`), on the same network: the hub
may then follow the chain through an Esplora API. The hub hands each fee
coin its wallet funds to that chain itself, and again each round the coin
waits for a block, since a disclosure or fee child spending it is refused
where its funding never arrived; the operator is told if the chain does not
take one. A wallet of its own,
funded with what the hub may lock, bounds the collateral at stake.
`/v1/info` names, under `contracts`, the range of terms wallets choose
among (`range`), and the openings take `/v1/contracts`. A wallet asks a
quote of the terms it chose, a cap and blocks
(`/v1/contracts/quote?cap=SAT&blocks=N`, both required: the hub quotes no
terms of its own). Its cap is any number of sat from `--contracts-min-cap`
(131,071 by default and at least) to `--contracts-max-cap` (33,554,431 by
default; 2,147,483,647 at most, the operator's largest within them) whose
payout pays it exactly, and it lasts from its network's fewest blocks to
`--contracts-max-blocks` (a year of Bitcoin's blocks, 52,560, by default).
Its price is the hub's opening fee (`--contracts-fee`, 10,000 sat by default, for the
reserve the hub locks in every contract, of 100,000 sat on regtest and
signet and 60,000 on Bitcoin's network and Mutinynet), and
`--contracts-rate` millionths a year (of its network's blocks, 52,560 or
Mutinynet's 1,051,200; 50,000, 5% a year, by default) of the part of the cap the hub lends: its own bitcoin locked is
what it charges for, not its reserve or fee.

Graphs up to 17 also took a reserve of the holder's (25,000 sat, returned as it
closed), which hubs no longer quote. From graph 18 the holder has none: her forced close is paid from her
own coins on Bitcoin, and her wallet starts one only while it holds enough
(`contract force-close` in [wallet-cli.md](wallet-cli.md)).

A holder funds her part of the cap (`&funded=SAT`): her coin is spent whole
in F, paying the price and, as that part, all the rest of it but less than
dust (no change comes back), at `--contracts-rate-funded` millionths of it a
year (none by default). Once F is 3 blocks deep (and as deep as the hub's
funding depth) the hub issues her one note of that value at
`/v1/contracts/openings/{id}/funded`, through a lock of its own settled at
once. She asks with a preimage of her own and, for each funded output of
the contract's terms, its masked amount and the proof that it opens at the
amount the terms name, under the context of the lock's hash (the context
of any own lock): the hub verifies each, so a proof of another context, or
of another commitment than the terms', issues nothing (400). Never issued, the wallet's claim names them, and a recovery pays
them. The hub lends the rest of the cap, as its operator lets it:
`--contracts-lend` sat of one contract at most and `--contracts-lend-total`
sat of all its live contracts together (signed or under way, not ended or
given up), both 0 by default of the binary. `deploy/hub/hub.env.example`
sets them for a new setup to 2,097,152 sat and 100,000,000 sat, so a hub
set up from it lends from its own funds, as far as its contracts' wallet
holds them (fund that wallet onchain); a running hub changes only when its
operator sets them. A hub left at 0 lends nothing but the few
sat (511 at most) that round a holder's part up to a cap, and a hub's own
liquidity at stake is its reserve in each contract alone: what it can lose
of one is that reserve and what it lent. What it lends is also no more than
the contracts' wallet holds past the hub's reserve and 50,000 sat for fees
(its confirmed balance, asked each minute with `getbalances`). A quote or an
opening asking more is refused as unavailable (HTTP 503), checked again
under the funding lock as F is funded. A login limited by `-rpcwhitelist`
needs `getbalances` among its calls, or the hub lends as if its wallet held
enough. The app and `licash-wallet` open by default a contract of the
deposit alone, less its price; a wallet asks for more room to receive, the
hub lending it at its interest if it lends that much; a wallet opens
unasked no contract whose fee and interest are more than half the coin
paying it. A wallet opens no contract of graph 17 or before: it refuses
such a quote, and hubs quote 18 or later.

What the hub lent, its operator may have it mint: `licash-hub mint --to
ADDRESS --sat N` (with the hub's seed, beside the running hub) has it issue
N sat of fresh notes to a wallet's address, such as its own swap
provider's, as an own lock settled at once, and prints the `licash-wallet
lock claim` that wallet takes them with. It mints no more, in all, than it
lent its contracts whose F is buried (3 blocks and its funding depth) and
unspent, the parts of their caps their holders did not fund; what it minted
counts for good, so contracts ending lower what it may mint again, and none
is clawed back. A hub that opens no contracts, or lends nothing (the
binary's default), mints only with `--beyond-lent`: notes no bitcoin of its own in a
contract backs, on the operator's word. Nothing is minted when it opens a
contract: only on this ask. The command writes the ask in `<data>/mint/`,
tagged with a key of the seed, and the running hub (not a standby, not
responding only) takes it within 2 seconds, unless it is older than 10
minutes, and answers there; the ask is withdrawn if the hub does not take
it in `--wait` seconds (60). What it minted is in `hub.sqlite` (`minted`,
with each lock and preimage): asked again under that preimage, as after a
restart midway, it mints nothing more, and a lock it minted and did not
settle yet is settled when it starts. The ledger counts the notes as issued
to holders, as the payouts watch does.

For a wallet to choose a hub by before it pays a deposit, `/v1/info` also
says, under `contracts`, `funds`: the most it lends of one contract's cap
now, and `full: true` while a new opening is refused (as many contracts
live, or openings under way or unfunded, as it takes, or its wallet short
of its reserve; absent otherwise). They are hints, up to a minute old: the
offer is what binds. A hub lending less than 512 sat (none, with the binary's defaults) is
`unfunded`: only a contract its holder funds whole opens there. A hub saying
neither reads as having room; the app grays a recommended or announced hub
that is full, and `licash-wallet contract terms` prints `room none` with why
(`room` and `funds` with `--json`). This release drops a hub's fixed terms
(and `--contracts-fixed-only`): `/v1/info` no longer says `cap`, `price`,
`reserve` or `blocks` beside `range`, and wallets of an earlier release that
read them do not open contracts at an upgraded hub. Upgrade the apps with
the hub.
The collateral of a contract is its cap exactly: its graph's payout pays in
one output each of `2^i` sat for its bits (17 to 31, the most whose outputs
pay at most the cap together), and one output more of the rest, `cap - (2^bits
- 1)`, none if the cap is `2^bits - 1` and 512 sat at least otherwise (the
graph's least unit); a cap whose rest would be less is none. A contract
opens on a block as deep in the hub's scan as its lock checkpoints, which
it takes as one when the contract opens if newer, so that every lock
named after it can be claimed in it: the hub offers no contract until its
scan of the chain has begun, nor while it lags the tip by more than that
depth. F, a contract's
funding, spends the wallet's coins, which stay locked while the opening
lives. A holder's first request, her Open, is signed (BIP-340) by the key
of the coin she deposits, over her quote and her Open: the hub refuses one
its coin did not sign before it asks its node of the coin or counts it
among the 16 openings under way, so that only a coin's owner opens on it. Once
its node confirms her coin, the hub holds her deposit for the opening, in
memory, before it binds its own deposit or garbles anything: at most 16 are
held, one opening at a time on a deposit, and none on a deposit a stored
opening not given up spends. The same Open sent again while its task works is
answered 202, another on its deposit is refused; the hold lasts as long as its
task, a 202 or not, and is freed when it ends, stored or refused. An opening the hub gives up before it signs F
(an hour idle) keeps its deposit from opening there again for 6 hours;
another coin opens at once. The holder signs her deposit into F first, in her consent: the hub
checks that signature, and that her deposit is still unspent in its node's
mempool, before it signs its own inputs, then saves F whole, broadcasts it
and answers it to her. Its signatures leave only inside the whole F, so a
holder naming a coin she cannot spend gets none, and the hub signs nothing
for her. The hub broadcasts F again each round while F is in no block and
no coin it spends is spent elsewhere. A holder whose F is in no block and
in no mempool her chain sees 6 blocks after she signed it, as when the hub
withholds it, spends her deposit back to her own wallet, at no more than
F's fee rate, so that it never replaces an F a mempool holds. F can still
stay out of every block, for example when the node never relays it, so
the hub frees those coins itself. Once a coin F spends is
spent elsewhere 6 blocks deep (her deposit, say), it gives the opening up
and unlocks them. If F is still in no block 144 blocks (a day) after the
hub first saw it, or once F may no longer fund its contract, the hub
spends one of its own coins F spends back to its wallet, then gives the
opening up once that is deep. At most 16 signed openings may wait unfunded
like this; past that, new openings are refused as unavailable, and the
operator is alerted once. An opening counts from the moment the hub signs
it, not from the responder's next pass. The 16 bound new openings, not the
total: up to 16 under way may still be signed past it. While either bound
is reached, the hub's quotes are refused as unavailable too, before a
holder asks for anything. F's fee stays within the quote's ceiling (10
sat/vB) over F unsigned, as wallets check it: when the node estimates a rate
near or above the ceiling, F is funded again at a lower one. Since graph id 8,
a contract's graph returns
the hub its reserve if it never responds. Apps older than the graph id a
hub quotes open no contract at it until they are updated, while contracts
opened before keep their terms (see [Upgrading](#upgrading)). Openings are kept in `hub.sqlite`, as sensitive as the seed. Each
opening receives the kept garbled instances from
the holder's wallet, kept in `<data>/opening-instances/`. The hub takes one opening's step, or
builds one instance, at a time, the others waiting their turn: each opening
takes about 30 CPU seconds over a few threads, and the hub holds about
700 MB once it has opened a few: allow it 2 GB of memory.

A contract keeps ten instances: 250 MB on BN254, 656 MB on BLS12-381 ([Contracts on BLS12-381](#contracts-on-bls12-381)).

The hub never removes an instance itself. It quotes and opens no new
contract (503, logged as an error) while the filesystem of `<data>` has
less than 5 GiB or 5% free; contracts already open are unaffected. Watch
its free space, and grow it before it runs out. The instances of an
opening given up before the hub signed F (abandoned in the dashboard's
openings), and of a contract ended (logged as `contract ended` with its
id), are no longer needed: once a backup holds them, their
`opening-instances/<id>/` directories may be deleted to free space.
Never delete those of a contract that is still open.

With `--contracts-payout-wallet URL` (a wallet's JSON-RPC, as
`--contracts-wallet` takes one), each contract opened from then on pays the
hub's share to a new address of that wallet instead of the one that funds
it: what a contract returns at its close, its fold or a default. Make it a
wallet without private keys watching a descriptor whose keys are offline,
on this node or another of the same network:

```sh
bitcoin-cli -named createwallet wallet_name=payout disable_private_keys=true blank=true
bitcoin-cli -rpcwallet=payout importdescriptors \
  '[{"desc": "tr([FINGERPRINT/86h/0h/0h]XPUB/0/*)#CHECKSUM", "active": true, "timestamp": "now"}]'
```

The hub asks it `getnewaddress "" bech32m` for each opening, so it needs
an active ranged `tr()` descriptor; a wallet that holds private keys is
taken with a warning. Spend from it with a PSBT signed where the keys are
(`walletcreatefundedpsbt`, the signer, `finalizepsbt`). What this leaves
on this host: the funding wallet's balance, the collateral of contracts
opened before the option (they keep the address they were signed with),
and the fee coins' change, the outputs a dispute leaves the hub and coins
spent back, which the funding wallet signs for. What contracts return no
longer refills the wallet that funds new ones: top it up from the payout
wallet by hand, or the largest cap `/v1/info` names shrinks with its
balance. No contract opens while the payout wallet gives no address, and
none is ever paid to the funding wallet instead. An opening never funded
leaves its address unused: a signer that looks only 20 addresses past the
last one used may need a wider gap to find them all.

A Core login of the hub's own (`-rpcauth`) can be limited to the calls it
makes with `-rpcwhitelist=USER:CALLS`. Without contracts:
`getblockchaininfo,getblockhash,getblockheader,getblock,estimatesmartfee,sendrawtransaction`.
With `--contracts`, also
`submitpackage,gettxout,getbalances,fundrawtransaction,signrawtransactionwithwallet,gettransaction,lockunspent,sendtoaddress,getnewaddress,listtransactions,getmempoolentry,abandontransaction`.
The payout wallet's login, if another:
`getwalletinfo,getnewaddress,getblockchaininfo,getblockhash`. A call left
out is refused by the node (HTTP 403). This limits the calls, not the wallet: a login that funds contracts still spends its
wallet, which is why that wallet holds no more than contracts need.

Every live contract (signed and not ended, or under way) is an exit the hub
may have to prove at once, should all its holders force their contracts
closed together. `--contracts-max-live` (32 by default, sized for a prover
with a GPU) bounds them. Up to half of it, contracts cost what the hub's
terms say. Past half, the hub's fee (its opening fee and its yearly rate
alike, not the holder's reserve) doubles at each eighth more: 2, 4, 8, then
16 times at 87.5%. At the maximum it opens none until one ends. So the half
it can always defend pays its way, and the rest pays for more or better
hardware. `/v1/info` prices contracts as surcharged now, and a quote made
at another step is refused with 409: wallets give that opening up and ask
for a quote once more, opening at the new price if within what their
holder agreed to pay. An alert says when
the surcharge rises or the hub is full. An upgraded hub already past the
maximum keeps its contracts and opens no new ones until some end.

On regtest, contracts are under a mock proof authority: such a contract
protects nothing. On signet and Mutinynet they are under the genuine programs
kept in `sp1/programs/` (new contracts under the newest, those opened before
under theirs, each played to its end), a trial: SP1's public Groth16
setup, the signets' headers checked by their work alone and not the
network's signature of each block. The hub's terms on signet are its least:
144 blocks (a day, on signet) for the wallet to answer a challenge and for
each party's outputs to wait, 3 blocks deep, 12 blocks at least to respond to
a request, 144 for the holder to contest a response and 48 for the hub to
prove and assert it once contested (a proof takes half an hour on a CPU of
48 GB). A proof's cost follows the contract's blocks in
the graphs before id 11, so a contract's length is chosen in blocks, not in time;
in id 11 on it does not (below).

The terms of Bitcoin's network are set for a hub whose downtime costs it
what a claim asks, and that locks little in each contract. It has 144 blocks
(a day) at least to respond to a request, time to bring back a hub that
dropped or to start its standby, and 144 more to prove and assert a response
once contested, time for its GPU to prove for many holders exiting at
once (a proof in about 75 s, below). The holder has 288 blocks (two days) to challenge a
false proof and 144 to contest a response, and the hub 144 (a day, where
signet has 12) to answer a challenge, which may come at any block of those
two days: a hub down when it comes has as long to be brought back as one
down at a request. Each party's outputs wait 144, and
funding, requests and publications are final 6 blocks deep. The hub's reserve
is 60,000 sat: the least a contract's transactions are built with is 58,252
sat (their fee floors, their anchors and what the holder's request hands back
to the holder), and only what the reserve holds above that repays the holder
the fee of the transaction that disproves a false proof (20.7 kvB) beyond 1
sat/vB, about 1.1 sat/vB in all. A holder who must challenge when blocks
cost more pays the difference, which is why that window is two days. The
hub's own transactions pay their fees from its wallet's fee coins, not from
the reserve. A contract lasts 1,296 blocks (nine days) at least, and its cap
is 268,435,454 sat at most, the widest whose forced close the holder's 25,000
sat reserve of graph 17 affords at 3 sat/vB (kept for graph 18, whose forced
close her own coins pay). No contract opens on Bitcoin's network yet:
no program is trusted there, and a hub started with `--contracts` on it
refuses to run.

Mutinynet rehearses those terms: the same blocks and the same reserve, a
twentieth of the time, but for what a proof takes, 2,880 blocks to prove and
assert, the day that Bitcoin's 144 are, with the shortest contract as many
blocks longer (4,032); it is 3 blocks deep,
as signet, and its caps are bounded by `--contracts-max-cap` alone. Its days
to respond and to answer a challenge are 144 blocks there, 72 minutes: a
drill of a hub brought back in time is that much harsher than on Bitcoin's
network. Before this release its
terms were signet's, with 960 blocks to prove and assert and a 100,000 sat
reserve. Contracts opened then keep them, and the hub admits new ones by the
shortest assert window among the contracts it holds (see
[Upgrading](#upgrading)).

A proof reads Bitcoin through block headers, so a hub's statement asks for
work on top of a holder's request's response: a chain mined in private
would have to carry that much to fool it. By default it asks the network's
floor (6 blocks on signet, 1 on regtest). The more value its contracts
protect, the more an operator should ask: `--contracts-work-depth` sets it
for the contracts quoted from then on, up to 144 blocks beyond the floor.
The assertion window and the shortest contract a holder may choose grow by
as many blocks, so the prover keeps as long to prove; contracts already
open keep their terms.

#### Recovery windows

Each operator chooses how long its hub has to act once a holder forces a
contract closed, and so how long a holder waits for her money should the
hub stay silent. The network's terms (above) are the default. A self-hosted
hub that may be down for a while can ask more time, and be sure to respond
and prove in it. A hub that is always up can ask less, and holders may value
its shorter recovery and pay more for it. Each flag sets one window, in
blocks, of the contracts quoted from then on (contracts already open keep
their signed terms):

| Flag (environment variable)                                         | Window                                                            | Range                                               |
| ------------------------------------------------------------------- | ----------------------------------------------------------------- | --------------------------------------------------- |
| `--contracts-response-window` (`LICASH_HUB_CONTRACTS_RESPONSE_WINDOW`)   | the hub's time to respond to a holder's request                   | 8 to 1,008                                          |
| `--contracts-assert-window` (`LICASH_HUB_CONTRACTS_ASSERT_WINDOW`)       | from its response to its assertion's deadline, at the floor's work | the floor's work + 4 to the wallets' ceiling - 144 |
| `--contracts-answer-window` (`LICASH_HUB_CONTRACTS_ANSWER_WINDOW`)       | the hub's time to answer a holder's challenge                      | 2 to 1,008                                          |
| `--contracts-challenge-window` (`LICASH_HUB_CONTRACTS_CHALLENGE_WINDOW`) | the holder's time to challenge the hub's proof                     | the network's floor (144, 6 on regtest) to 1,008    |

Wallets refuse a quote with any window longer than a week (1,008 blocks),
or an assertion window longer than a week of the network's time plus the
floor's work and 144 (1,158 blocks on Bitcoin's network and signet, 1,153
on regtest, 20,310 on Mutinynet). The hub refuses to start with a window wallets would
refuse, at any `--contracts-work-depth`. Within those limits every choice is
valid: the Android app shows each hub's total, from a holder's request to the
hub's last answer, before she opens a contract, tinted past a week and with a
warning past two. Bitcoin's network's defaults total 864 blocks (six days).
The hub's info says its windows (`contracts.windows`), and wallets read the
quote's own.

Longer windows have costs:

- The shortest contract a holder may choose grows by as many blocks as the
  windows are longer than the network's, the response window's twice (it
  comes before her request and after it). The hub refuses to start if that
  is more than `--contracts-max-blocks`.
- A contract is of use to a holder only until her wallet's exit plan
  stops allowing a lock of the hub's full length (`--lock-window` less
  `--lock-reaction` blocks): from her request's deadline back, the hub's
  response window, her exit margin, a timeout's slack, a day of Bitcoin's
  blocks and that lock. Wallets offer no contract with under 1,008 such
  blocks (a week on Bitcoin, 8.4 hours on Mutinynet; none asked on regtest,
  whose tests' contracts are a few hundred blocks) and show a contract's
  length as them, the day it is to be renewed by beside it. The hub logs a
  warning at start when its shortest contract (`min_blocks` in its info) is
  below that: its holders then choose a longer one, or, if
  `--contracts-max-blocks` does not reach it, are offered none.
- `--lock-window` must cover the response window: the hub refuses to start
  otherwise. A longer lock window makes the hub reachable by fewer swap
  providers, which need the source hub's lock window to be longer than the
  destination's.
- A shorter challenge window gives a holder less time to find a block cheap
  enough for the transaction that disproves a false proof. The reserve of
  Bitcoin's network repays only about 1.1 sat/vB of it (above), which is why
  its default is two days.

Run a standby with the same window flags (and `--lock-window`) as its hub,
so that once it takes over it quotes new contracts on the same terms.
Contracts already open are played on their own signed windows either way.

A hub with contracts plays its holders' exits itself, polling its
contracts' Core wallet at `--chain-poll`. When a wallet forces its contract
closed, its request R and its publication (the claim it files) come on
Bitcoin. Once the publication is as deep as a contract's funding, the hub
records every note the claim names as spent in `hub.sqlite`, whatever the
dispute pays her: no spend takes them after, and her claim of them is
evidence against any other claim of the same notes, in any contract. It
reads her filing as the contract's statement does
(`licash::recovery::named`): under the lean filing an item that is not valid
(a note never issued, a hold signature not its note's) is worth nothing and
leaves the rest a claim, which the hub answers and whose notes it records,
each that its hold key signed for, the one never issued too. A note named
with a signature that is not its hold key's is nobody's to give up, and is
not recorded. One exception, of the lean filing before graph 24: the statement verifies no
hold signature of the notes a lock of hers spends, so it owes her the refund
of a lock the hub never certified whether or not their hold keys signed her
claim. The lock in her filing is signed by their owners all the same, so a
hub retires each such note by it (the component `shown` of `hub.sqlite`,
made empty when a hub of an earlier release opens its file): no spend takes
the note after, the lock itself is never served, and it is the hub's
evidence against any other claim of the note. Then
it decides what the claim is owed against its ledger: the spends it retired
the claimed notes for (owner-signed, a granted one with its unlock, which
the ledger keeps from its release on: the component `unlocks` of
`hub.sqlite`, read by a copy without the seed as well), the locks other claims
gave them up by, other claims of them, and, for each timed lock the claim names, the branch it did
not settle it on (its preimage, or its expiry). Against one unsettled it
cites its expiry if it would refund it now (expired at depth, unactivated
on every block scanned, no payment under way), else a preimage of its hash
it saw, else its expiry: a preimage another lock of the same hash was paid
with, or one activated only after the lock expired, is not cited against a
lock that expired unactivated. Nor is any preimage cited against a lock the
hub never admitted (one a claim names with a checkpoint it does not know,
or whose expiry has not come, or on another profile): it was never paid by
the hub, so its hash's preimage, which may not be public, is not shown for
it, and only its expiry is cited, if the statement takes it. A candidate its statement
refuses, or that voids nothing but items not valid anyway, is left out
alone, and the others cited. So that each spend is one it can cite, the
hub releases and locks none of more than 64 notes or whose evidence (its
signed proposal) is over 64,000 bytes: refused as invalid
(`licash::spend::MAX_INPUTS`, `licash_hub::MAX_EVIDENCE_BYTES`), its notes
not retired. A record its ledger holds against the claim and cannot cite
(one it cannot read back, or one its statement cannot) is evidence lost:
an alert names the contract and why at once, on the first round it
decides, since nothing the hub does by itself will cite it. While its ledger gives it
no evidence (its scan behind the claim's block, a halt), it responds
nothing and tries again at each poll; once half the blocks it may respond
in are gone, an alert names the contract and why, and the hub answers on
what its statement decides with no evidence at all, if that is less than
she asks (an item not valid, a refund not yet expired): less than its
ledger would have saved it, more than no answer. The same alert tells of a
publication or headers the hub cannot read, and another of a prover that by
then has not said whether it can prove the answer. Owed all it asks, the hub lets
the holder's timeout pay her. Owed less (a claim of notes that are not the
keyset's, or spent), it responds with what is owed, publishes in the
response's disclose slot what that evidence needs public (a granted spend's
unlock, a preimage), and waits. Its disclosure is due before her wallet,
finding none, contests the response (a block before the last she may, its
margin aside), its fee rising as that nears and a larger fee coin funded
when it pays too little, up to what a contest would put at stake; once
contested, before the proof needs it deep enough. From graph 17 (regtest,
signet and Mutinynet; contracts opened before keep graph 16) the statement counts a
disclosure only in a block at most the publication window above the
response's, so it is due by then too: a later one counts for nothing, so
the hub posts none, proves nothing, and her contest wins her claim and its
reserve, which the operator is told of once. A party waiting on a preimage
thus learns within that window whether the hub disclosed it or owes the
refund. The operator is told
when it is in no block halfway there, and again past it. The holder, shown that evidence at
`/v1/contracts/openings/{id}/evidence` under a signature of the contract's
claim key (nobody else is), checks it herself, and leaves the response
alone if it bears out, which pays her what it says once her contest window
has passed and which the hub posts itself, no proof made. Contested, the
hub proves that statement and asserts the proof; challenged, it answers
with a kept instance, on the proof it asserted (pinned in `hub.sqlite`
before it signs). The assertion carries π1's signed digits alone. A holder finding no proof
on chain that verifies asks the hub for the π2 and π3 of its proof
(`/v1/contracts/openings/{id}/proof`, under a signature of her claim key
over the assertion's txid, 96 bytes back) and leaves the assertion alone if
they prove it with the chain's π1; if the hub shows none that do by halfway
through her challenge window, she challenges as ever. On regtest the proof is the
mock authority's; on signet the hub proves with `licash-sp1` (docs/sp1.md,
`LICASH_HP_PROVER` names another; a contract on BLS12-381 is proven by a second command alone, which `LICASH_HP_PROVER_BLS12_381` names, such as `licash-sp1-bls12-381`: on the hub's own machine, one proof at a time with the others, and only while the first is ready too; unset, its claims get no response), as described below. It sweeps its outputs of each payout to its
wallet, leaving any worth less than the fee its own input adds at the
current rate (each spends with a one-time signature, a few hundred vB)
until a lower rate (the equivocation sweep too), and gives up on those
not worth it even at its least rate of 1 sat/vB, ending the contract as if
they were spent; a payout's rest pays each party's wallet
directly. A holder may close her contract early, and be paid her claim in
the same transaction: she POSTs her nonce, the amount she claims and the
notes it is made of to `/v1/contracts/openings/{id}/fold/claim`, signed
with her payment key in the contract (so that nobody else replaces or
asks for the fold offered to her), and the hub answers its nonce and its fee at its fee rate if its ledger holds
nothing against those notes (none spent, none claimed in another claim).
She then POSTs her partial signature and the filing of her claim (settled
notes of its keyset alone, worth the amount or more) to `.../fold/sign`.
The hub retires the notes in its ledger, all or none, and only then signs
the fold with her (MuSig2, its nonce kept in memory and used at most once;
a partial signature that does not check leaves it offered),
paying her the claim and the rest to the hub less the fee, and broadcasts
it. A note anything spent is refused, not disputed: no
dispute follows a fold to cite the spend in. The holder then asks the
ledger, at `/v1/inquire` (notes of one keyset, each signed for by its hold
key, so that only its holder learns anything of it), for what it holds
against them: the owner-signed spend, with its unlock, or the claim signed
elsewhere. She checks that herself, drops the notes it proves spent, takes
the change of those spends and folds again on the rest; the ledger is
read, nothing retired. Should a fold not confirm
after the hub retired the notes, she files the same claim on Bitcoin by a
forced close, which the hub pays as ever; a contract that ends by its
default or by a fold that pays no claim leaves them retired, as it leaves
the claims of any dispute. The same routes without a claim
(`.../fold` with her nonce alone, signed, `.../fold/sign` with her
signature alone)
fold paying her nothing, for the wallets that close that way. Any
key-path spend of a contract output is such a fold, and ends the contract.
A contract no one exited ends at its close: the hub posts its
default, which pays the hub its collateral back (the holder has no reserve),
to its wallet. The fee coins its wallet funds for these transactions are
kept in `hub.sqlite` before use, and funded again only once one is gone:
its funding in conflict with a block, or refused by the hub's node when
broadcast again as spending inputs spent or missing (after a reorg, or
another spend of the wallet's coins). The operator is told, once a
contract, and the wallet's funding abandoned so its coins are free; the
coin gone is kept on, and taken back should its funding confirm after all.
A funding refused by the node's policy (its fee, a full mempool), or for a
reason it does not tell, or one the wallet no longer knows (restored older
than `hub.sqlite`) while the coin is in no block or mempool, is not proven
gone: the hub funds no other for it and waits, its operator told, until
12 blocks before the transaction's deadline, when it funds another lest
the transaction miss it. A contract ends only once the fee coins it left
in a block (a smaller one a larger replaced, one gone that confirmed after
all) are swept back to the hub's wallet. Each coin is
funded under a tag of its own, the wallet's comment of its funding, so a
hub stopped between funding one and keeping it finds it again in its
wallet's last 1000 transactions rather than fund another. A contract ended 6 blocks deep is
not looked at again. The same database pins the evidence each response is
decided on and each one-time signature (the response, the assertion) before
it is made, with the openings, so that one copy holds both as of one moment:
a second answer signed with a one-time key over other evidence gives the
holder the hub's outputs. A request is the one pinned when it is the same
transaction claiming the same `b` with the same `E`, however its witness
writes them: a request mined again after a reorg, its digits written
otherwise or her signatures made again, is answered as pinned. One mined
again claiming another `b` or `E`, its txid the same (she signed two), is
signed nothing more, and the operator is told: her payout of another `b` the
hub takes whole by `equiv_b` with her two signatures, before her outputs'
wait ends (up to graph 17). Of the same `b` and another `E`, a contract of graph id 16 on has
the hub post its signed response again, which reads the txid alone: its
statement owes a claim nothing whose `E` her one-time key signed twice, the
other signature shown in its input with no evidence. Her
publication a reorg took out after the response, and withheld since, the hub
takes her slot back by its reclaim when she contests, and proves her claim,
empty, owed nothing; one mined in its place that her `E` makes ineligible it
proves owed nothing alike, with no evidence. On mainnet the hub
decides on a request 6 blocks deep for that. So the hub signs none where it can tell one was:
the openings keep each answer before it is signed, and one kept with nothing
pinned for it, as when the pins' rows were lost, is not decided anew. Nor is
one neither keeps (the whole database restored older) while a transaction in
the node's mempool already spends what only that answer can. Where neither
tells (the database restored older and that transaction gone from the
mempool) it decides anew: nothing replaces the backup. A response in a block
whose evidence is lost is not asserted on. Where it signs none the operator
is alerted, and her timeout pays her what she claims, with the hub's reserve
once a response is in a block: restoring the newer `hub.sqlite` is the only
way back without witnesses.

#### Contracts on BLS12-381

BLS12-381 contracts are experimental and not for production: SP1's Groth16 wrapper on BLS12-381 is an open pull request (succinctlabs/sp1#3086, pinned by commit in `sp1/host`), there is no public trusted setup for it yet, hubs accept graph 26 only with mock proofs (but in an experiment on regtest alone, `--contracts-experimental-bls12-381` given to both hub and holder, under the genuine programs and her own setup), and the modified garbling has had no external audit. BN254 contracts are unchanged.

No option makes a hub quote graph 26 but the experiment on regtest [below](#her-own-setup-on-bls12-381): otherwise its tests alone do, under the mock authority. A hub may also be configured to take holders' own setups on BLS12-381 ([below](#her-own-setup-on-bls12-381)), under which no contract opens yet outside that experiment. The hub's image holds the BN254 prover and setup checker alone. Sizes and what is left to do are in [sp1.md](sp1.md#bls12-381). Upgrading to a release that knows graph 26 changes nothing for a hub's contracts; going back over an active graph 26 opening is not supported ([releases.md](releases.md#contract-generations)).

#### Her own setup

With `--contracts-own-setup-fee SAT` the hub also opens contracts under a
holder's own Groth16 setup ([sp1.md](sp1.md), "A setup of her own"), for
SAT more than its fee each, unsurcharged: what keeping and checking hers
costs. The check costs the hub hours and tens of gigabytes before any
contract is opened, so it is paid for first: she posts a spend of her notes
to `POST /v1/contracts/setups/{digest}/paid` (a `Release`, as `/v1/release`
takes), paying SAT in its public fee beyond what the spend itself owes.
The hub refuses one that pays less (402) before releasing it,
releases it, and records the spend, before it answers, as the payment for
that setup. A spend pays one setup (409 for another), and the same one
again is told the setup is paid, nothing more taken.
A spend that paid for another setup, or for a check that was had, is refused with the header `Licash-Spend: used` beside its 409: her wallet pays again on that header alone, not on another refusal, a reverse proxy's answer or none, so a proxy in front of the hub must let the header through.
Only then does it take
her transcript at `PUT /v1/contracts/setups/{digest}/{phase1,phase2}` (402
until then), say how far it got at `GET /v1/contracts/setups/{digest}`
(`unpaid` until paid), and quote a contract under it (`&setup={digest}`)
once it is ready. It needs the prover (not the mock authority) and
`licash-setup` (`LICASH_SETUP`), both in its image. `licash-wallet contract
setup upload HUB DIR` pays and uploads.

Its setups are kept in `setups/` of its data directory: each transcript
until it is checked (two at most at once), then its keys (gigabytes each)
for as long as a contract may be open under it; nothing of a ready setup is
deleted. A check takes over an hour and 26 to 50 GB of memory, one at a
time ([sp1.md](sp1.md) has the measurements); the test proof runs when no
dispute's proof is to be made, and stops for one.
A setup refused keeps its reason (`failed`) and nothing of its transcript
or keys, except the keys installed of one whose test proof failed. Only a
transcript `licash-setup verify` refuses (exit 3) or one of another key is
refused for it; a check that crashed, ran out of time or memory, or could
not read or write a file (exit 1) is tried again, refused once it was cut
short twice, and one that could not start (no `licash-setup`, no SP1
circuit) is not counted. A payment buys one verdict: of a transcript the
check refuses, it is used up, and the holder pays again for another try;
a check the hub failed to finish, an upload dropped as idle or a setup
that was refused for the hub's part (cut short twice, its test proof) keeps
it. To have a refused setup taken again, delete its directory,
`setups/<digest>/` (a payment not used up stays), or, of one whose test
proof failed, its `failed` and `tests`. An upload that made no progress for
three days is dropped, one holding no part yet after six hours. Payments
are kept apart from the setups' directories, so that dropping an upload
loses none: `setups/paid/<digest>` names the spend that paid for a setup
whose check is to be had, `setups/payments/<proposal>` the setup a spend
paid for, for good (`<digest> used` once its verdict was had).
A record there that reads as neither is not acted on: the hub answers its spend 503, logs it, and says nothing of the spend to her wallet, which pays no other, until the operator mends the file.
The spend's record is the authority: a marker in `setups/paid/` counts only while the record of the spend it names reads `<digest>`. One naming a spend used up (the hub stopped between the two) counts for nothing, and the next payment replaces it. A marker that is not read, that names a spend of no record, or whose spend's record names another setup, is not acted on either: an upload and a payment are answered 503, and so is the setup's status while it is short of its check (of one checked, being tested, ready or refused the status is told as ever); no spend is released, no check started and no upload of it dropped as idle, logged, until the operator mends the files. Nothing is mended at start.
A refusal is kept in this order: the spend's record rewritten to `<digest> used`, then `failed`, then the marker deleted; if the record cannot be rewritten the refusal is not kept, and the check is tried again as one cut short. A hub that stops after the first step leaves a transcript whole on a payment used up: it logs it at each round and neither checks nor refuses it, nor takes another payment for it, and answers its status and a payment 503 saying so, until the operator deletes `setups/<digest>/`, after which it is paid for and uploaded again. Each record is synced to disk, its directory too, before the next is written, so that a loss of power leaves no later one without the earlier; where a directory cannot be synced the record is written all the same, as it was before, and the hub logs it.
A release before this one wrote `failed` first and used the payment up after. A hub of it that stopped between the two holds a setup whose `failed` says its transcript does not verify, or is of another key, while `setups/paid/<digest>` still names a spend whose record reads `<digest>`. Nothing in `setups/` tells that from a payment made since for a setup still refused, which the hub takes (to no use until the setup is taken again), nor from one taken while a transcript uploaded before payments was checked, which that check does not use up; the times the files were written at do not prove it either. So the payment counts: taken again, the setup is checked on it, at worst a second time on one payment. Leave it so unless the hub's own log shows that this payment bought the verdict (the setup paid for by that spend, then refused, and the hub stopped at once, no payment for it since). Only then use it up by hand before the setup is taken again: `printf '%s used' <digest> > setups/payments/<proposal>` (the proposal the marker names; no newline), then delete `setups/paid/<digest>`.
What is in `setups/<digest>/` and is not read is not taken for absent. The hub reads the directory, the text of `failed`, that `ready`, `verified` and the `.complete` of its installed keys are files (they say what they say by being there: nothing in them is read, nor are the keys, which the check and the prover read), and that each part of its transcript is a file that opens. Where one of these is there and is not so (its permissions, a directory or a pipe in a file's place, a file in its directory's place), the setup's status, an upload and a payment are answered 503, no spend released; nothing of it is dropped as idle, no check and no test proof of it starts, and it holds one of the two places of those pending. Where its `attempts` is there and is no number its check is not started, and where its `tests` is, no test proof of it is made: each may have had them. An emptied file is no number: delete it to have the count start over. Each is logged at every round until the operator mends it, and nothing is mended or deleted at start.
A reverse
proxy in front of it must
let a request body of 3.3 GB through, and wait for it (24 hours).

A hub holding a live contract under a holder's own setup does not start
without `--contracts-own-setup-fee`: it proves that contract under her
setup alone, and would answer none of its claims. A standby is to have
`setups/` too, copied as the hub's backups are: a claim of a contract
whose holder's setup it does not hold ready is withheld, alerted, and
each such contract is alerted at start. Its installed keys link to SP1's
public setup in the image (`/usr/local/share/licash-sp1/groth16`): a
standby runs the same image.

Each setup holds one of the two places of those pending for as long as
it is uploaded, so a holder who paid for two can keep others waiting for as
long as she keeps uploading, however slowly (an idle upload is dropped,
and each place costs her the fee). A payment is a spend of notes the hub
released: it names no setup, so one who sees the spend before the hub does
could post it for another setup first; spends are posted over the hub's own
TLS connection, as every payment is.
A wallet has its spend released, its fee paid, before it posts it as a setup's payment. The hub takes the payments of a setup one at a time, so of two posted at once it records one; it cannot keep two wallets from each paying the fee for one setup at once. The spend posted second is answered as one posted for a setup paid for: it is not recorded, pays for no other service by it, and pays for the setup if posted again once the setup is to be paid for.

Upgrading from a release that took uploads signed for with a coin: setups
that were whole, being checked, installed or ready are untouched, an upload
still short of its parts is told `unpaid` and waits to be paid for (or is
dropped as idle), and `setups/coins/` stays, unused, to be deleted at the
operator's leisure.

##### Her own setup on BLS12-381

Off by default, experimental and not for production ([sp1.md](sp1.md#bls12-381)): the hub takes, checks and tests such a setup, but no contract opens under it outside the experiment below: the hub refuses an Open that names one. A holder who pays for its check gets a verdict and nothing else, so turn it on only to try the path. It is on with `--contracts-own-setup-fee` and `LICASH_SETUP_BLS12_381`, which names `licash-setup-bls12-381`; the hub then also needs `LICASH_HP_PROVER_BLS12_381` and `LICASH_SETUP_BLS12_381_CIRCUIT`, a directory holding SP1's BLS12-381 wrap circuit as SP1 built it (`groth16_circuit.bin`, `constraints.json` and `groth16_vk.bin`, a key of BLS12-381), and does not start without them, naming what is missing or wrong. That the two commands exist is found only when they run. The image holds none of the three. Unless the fee and `LICASH_SETUP_BLS12_381` are both set, the routes below answer 404 and nothing of BLS12-381 setups is read or written.

The one exception is an experiment on regtest, to prove the path before the external audit: started with `--contracts-experimental-bls12-381` (`LICASH_HUB_CONTRACTS_EXPERIMENTAL_BLS12_381`), with the setups above configured, the hub quotes every new contract on BLS12-381 (graph 26) under the genuine programs in place of the mock ones, none on BN254, and opens it under its holder's own setup, for a holder given the same option ([wallet-cli.md](wallet-cli.md)). The hub refuses to start with it on any other network, and without it, on either side, nothing changes. Its keys and circuits are not for production. Give it a data directory and wallets of its own: contracts opened under the mock programs are not carried on with it, nor its contracts without it. A hub whose live signed contracts are all of the other mode refuses to start, naming them and how to start it; one holding both, as only an earlier build of the experiment could leave it, starts and tells its operator of the others, which it does not play: their claims get no response, and each is paid all it asks. Its prover of BLS12-381 answers claims only once ready, its probe free of problems and its benchmark kept (`sp1-proofs/bench-bls12-381.json`), and with no public setup on this curve neither is, unless `LICASH_SP1_BLS12_381_BENCH_SETUP` names a setup to probe and benchmark under in its place ([sp1.md](sp1.md#two-builds)): the holder's, as the hub installs it, `setups-bls12-381/<digest>/sp1` of the data directory. Until it is installed, the hub tells its operator that its prover of BLS12-381 is not ready, and probes it again every 15 minutes. On the CPU it admits no contract of graph 26 at regtest's planned 10 minutes a block, the worst exit of one planned at hours, unless its proofs are scaled (`--contracts-proof-scale`), which is sound only where no block is mined while it proves.

Its routes are those of a BN254 setup under `/v1/contracts/setups-bls12-381/`, the fee and the payment the same, and the hub's info says `own_setup_bls12_381: true` in `contracts.range`. Its setups are kept in `setups-bls12-381/` of the data directory, laid out as `setups/` is (their `paid/` there too); the records of the spends that paid are those of `setups/payments/`, for both curves, one of BLS12-381 written `bls12-381:<digest>`, so a spend still pays one setup. Both curves share the two places of the setups pending, the disk's room (a hub taking BLS12-381 keeps 12 GiB spare at every admission, of either curve, where another keeps 8) and the one check at a time, under the same `LICASH_SETUP_MEMORY_GB` and `LICASH_SETUP_HOURS`. Phase 1 is 4.83 GB and Phase 2 at most 3 GiB: a reverse proxy must let a body of 4.9 GB through. Such a hub bounds each check, of either curve, by 96 GiB unless told (`LICASH_SETUP_MEMORY_GB`, 64 elsewhere), and does not start told less, or a value that is not a whole number, naming why: at full size the check ran out of memory as the default 64 bounds it, which a hub answers by cutting it short twice and refusing the setup, and took 52 min as 96 bounds it, on 128 threads with a peak of 67.2 GiB ([sp1.md](sp1.md#a-setup-of-ones-own-on-bls12-381)). Give it a machine with that much memory to spare. One full-size setup has been run through a hub, in the experiment above on regtest: checked in 52 min, ready 66 min after its upload, and two contracts under it disputed to their ends with genuine proofs ([sp1.md](sp1.md#through-a-hub-on-regtest)).

Phase 1's exact size tells the curves apart, Phase 2's does not (their ranges overlap): a transcript sent to the other curve's route that passes the sizes is checked, refused and uses up its payment. The wallet checks the key, and the sizes of the parts it is about to send (Phase 1's whenever it has it), against the curve named before it pays.

Its test proof is made by the second prover, once that prover's `probe --suite bls12-381` answers with the program installed, whatever problems it reports: until SP1 publishes a setup of this curve it always reports one. Until then the setup stays `testing`, no attempt is counted, and the operator is told why. So a prover with another problem can fail a setup's test three times: the setup is then refused with its installed keys kept, its payment is not used up, and the operator tries it again by deleting its `failed` and `tests`, as on BN254. A test of either curve that fails puts off the next test of both for a while.

Turning it off again, or running a release from before it, leaves `setups-bls12-381/` as it is. A release from before it answers a spend recorded `bls12-381:…` with 503 and logs it, taking it for no setup.


A witness (`licash-witness`, a service of its own) keeps each one-time
answer apart from `hub.sqlite`, so that neither a restore of it older than
an answer nor a second copy of the hub can sign another. Before it signs a
response or an assertion, the hub writes what it signs (its `b′`, the
request's txid, `b` and `E`, and the evidence pinned; for an assertion, π1's
digits and its proof) to every witness of its set, in a fixed order, and
signs only what all of them keep alike: the first decision any of them
kept, which a hub restored older is given back, and signs again the same.
It enrolls each contract in every witness before it signs its F: a witness
keeps no decision of a contract it never enrolled, and the hub opens none
while any witness is unreachable or refuses. A witness unreachable, of
another set, of a sequence lower than the hub last saw (restored older),
or not sealed alike (made anew) stops all signing until it is mended, and
the operator is alerted; two witnesses holding two decisions stop that
contract for good. A witness holds no key of the hub's: each entry is
signed with the hub's witness key (of `seed`, `licash-hub witness-key`)
and checked by the witness; the hub reaches each over TLS to the
certificate it pins.

Set up, each witness on a host apart from the hub and from the others
(another provider, another power and network), two at least on mainnet:

```sh
licash-hub witness-key                      # the hub's witness key
licash-witness --data W init --hub-key KEY  # the first: prints set_id and pin
licash-witness --data W2 init --hub-key KEY --set-id SET_ID
licash-witness --data W run --listen 0.0.0.0:8339
licash-hub run --contracts --contracts-witness-set SET_ID \
    --contracts-witness https://w1.example:8339#PIN1 \
    --contracts-witness https://w2.example:8339#PIN2 ...
```

A witness answers anyone who reaches its port, so firewall it to the
hubs it serves. It serves 1,024 connections at once at most, lets go of
one whose TLS handshake or request head takes longer than 30 seconds,
and refuses an entry whose body is still arriving 15 seconds after its
head (as long as a hub waits for its answer). Even so, a client that
reaches the port can hold those connections and keep a hub's writes out.

A hub that never signed a contract seals its new set as it enrolls its
first. One that signed contracts before it had witnesses imports them
first, the hub stopped (signet and regtest only): `licash-hub
contracts-witness-import --network signet --contracts-witness-set ...`
enrolls every contract, keeps each answer it signed as it signed it and
each it may have signed with what it no longer knows (begun, nothing
pinned) never to be signed, then seals the set and binds `hub.sqlite` to
it. Run it again if it fails before its seal. `--contracts-witnesses none`
keeps the answers in `hub.sqlite` alone, as before witnesses: on regtest
and signet only, and refused once `hub.sqlite` is bound to a set.

A witness's database only grows. Back it up as the hub's (`licash-witness
backup --to FILE` while it runs) for its own sake, but never restore it: a
witness restored older is refused. A witness lost is made again from one
that survives, `licash-witness --data NEW clone --from SURVIVOR.sqlite`
(the survivor's database, or a backup of it taken after its last entry),
under a TLS identity of its own whose pin replaces the lost one's in the
hub's `--contracts-witness`. A survivor restored to an earlier point, or a
witness made anew, is never a replacement: with every witness lost, the
hub signs no answer of the contracts it enrolled. Two witnesses that
disagree are never mended by cloning one over the other: the hub would
sign whichever was cloned.

A dispute's links are presigned at 1 sat/vB, each with a 330 sat anchor
only its poster spends. The hub posts its response and its assertion with
a fee child spending the anchor and fee coins of its wallet, as one package
(Core's `submitpackage`, else each in turn): at the node's estimate for
half the blocks left before the link's deadline, doubled for each 3 blocks
fewer than 12 left, 16 times at most, and made again at the higher rate
while the link is in no block. The pair pays at most what missing the
deadline costs the hub (the claim it would pay beyond what it responded,
and its reserve for the assertion); the hub alerts once above that, and
once a link is in no block halfway to its deadline. Its answer to a
challenge and its terminals take a larger fee coin the same way. Its
children and their coins are kept in `hub.sqlite` before broadcast. A
wallet that funds no fee coin (out of coins, locked, not loaded) takes
nothing from a link: the hub posts it with the child its other coins make,
or alone at its presigned fee, and alerts once a contract. Its terminals pay
no fee of their own and wait for a coin, so keep the wallet funded.

#### Taking over

A copy of the hub takes its contracts over with `licash-hub
contracts-takeover`, an operator's act on the copy that is to open them
from now on: it keeps a new instance id in `<data>/contracts-instance`,
then writes the next epoch, naming it, to every witness. A witness then
enrolls no contract for a copy of an older epoch, so every other copy
opens none. Each copy that opens contracts asks its witnesses which leads
at start and every minute; superseded, it alerts and stops, and started
again it responds only, as `--respond-only` runs it: no API but
`/health`, no opening, fold, announcement or onion service, its responder, fee bumping and alerts on. It keeps what
it saw in `<data>/contracts-superseded`, so that started while a witness
is unreachable it responds only still.

Any number of copies may respond at once, and none signs two answers of
one one-time key: each answer is the first the witnesses kept, whichever
copy decided it, and every copy signs it alike. First come is not newest
wins: a copy restored older answers with what a newer one decided, but a
copy that decides first (its ledger missing spends the other holds)
binds every copy to its answer. Leading says which copy opens contracts,
not which holds the newest ledger. Take the contracts back to the first
copy the same way, once it is the newest.

A takeover needs the hub's database bound to these witnesses, and every
witness reachable and of this release (one of an earlier release refuses
it: upgrade it, then take over again). One that fails part way leaves
the witnesses it reached keeping the new epoch, which fences the other
copies all the same: run it again on the same copy, which finishes that
epoch rather than taking the next. Two copies taking over at once may
both fail; the first witness by pin decides which leads. A witness
unreachable leaves leadership unknown: the hub runs as it last knew
itself (superseded or not), signing no contract answer until it is
reached, though a hub that runs whole still serves wallets.
Until a first takeover no copy is fenced, as before epochs.

A hub of an earlier release ignores epochs: once another copy took over,
its enrollments are refused, so it opens no contract, but it still serves
wallets and runs its gateways. Stop it, as the restore steps say.

#### The standby

A standby is a copy of the hub on another machine that holds no `seed`:
it runs all the time beside the hub, answers the disputes of the contracts
open if the hub is lost, and can do no more. Write its keys on the hub,
beside the running hub or with it stopped, then run it through its
entrypoint, `licash-hub-standby` (the hub's image built with `--target
standby`), on its own `<data>` with them:

```sh
licash-hub standby-keys standby.json        # on the hub, with its seed
LICASH_STANDBY_REPLICA=file:///replica/hub \
licash-hub-standby --standby-keys standby.json run --chain ... --contracts \
    --contracts-wallet ... --contracts-witness-set ... --contracts-witness ...
```

Its image is `ghcr.io/lichenbtc-org/licash-hub-standby`, and
[deploy.md](deploy.md) lays out a hub with one, hidden behind WireGuard
and fed by the hub.

It runs as `--respond-only` does, asked or not: no API but `/health`, its
responder, fee bumping and alerts on. With no seed it issues no note,
releases and locks no spend and announces nothing, and
`init`, `standby-keys`, `contracts-takeover`, `contracts-witness-import` and `ledger-promote` refuse
its keys. It is refused without `--contracts` and their witnesses.

What it holds:

- `standby.json`: the hub's keysets and address, which the hub publishes,
  and its witness key (of `seed`, and of no use but to the witnesses).
- A copy of `hub.sqlite`, of a ledger a hub of this release started on:
  such a ledger keeps the unlock of each spend the hub released, which
  the standby cites as the hub does, and one that does not is refused by
  name (start the hub of this release on its ledger, then copy it again).
- `opening-instances/`, `header-chain/` and `sp1-proofs/` (without
  `bench.json`), as any restore.
- A Bitcoin Core wallet of its own, funded with the fee coins its answers
  need.

Never give it `seed`, `contracts-instance`, nor a login to the hub's Core
wallet.

It serves no wallet, so a holder who exits while it alone answers is
shown neither what it responded on nor its proof: the holder contests each
response and challenges each assertion, and every claim it reduces costs
it a proof and an answer to a challenge. Size its prover for that.

A live hub takes each step of a dispute at once, so the standby leaves it
each one until halfway through its window: halfway to the deadline of a
response, a disclosure, an assertion or an answer to a challenge (three
quarters of the way while a transaction spends its coin in the mempool,
the hub's own as it raises its fee), and half a response window after a
close, a terminal or a sweep may be posted, which have none. On mainnet
that leaves it 72 blocks (12 hours) to respond in, or to rent a GPU and
prove in. Before then it funds, signs, writes to its witnesses, posts and
proves nothing, and a step whose transaction is in a block by then is not
its to take. It plans its
proofs from halfway through the assert window too, and so responds only
to the claims it can prove in that half.

Its ledger is as old as its copy, so it takes a step only on a ledger its
entrypoint restored after it started past the step's midpoint, which holds
what a live hub did by then. Started on an older one, it stops with exit
code 75, and its entrypoint restores `hub.sqlite` from the hub's newest
replica (`LICASH_STANDBY_REPLICA`, as `litestream restore` takes it) into
`LICASH_HUB_DATA` (`/data`; it takes no `--data`) before starting it again;
give its container a restart policy (`restart: unless-stopped`). It stops
too every quarter of a response window (36 blocks on mainnet), so that a
contract opened since its last restore is in its ledger before that
contract's first step is due. A restore that fails, or takes over
`LICASH_STANDBY_RESTORE_TIMEOUT` seconds (300), leaves it on the ledger
restored before, and it alerts at that start (`standby-unrestored` says
why): check the replica and the private network to the hub, as a contract
opened since is not covered. A restore also drops the standby's
notification cursors, and the image tells only of alerts and
reorganizations (`LICASH_HUB_NOTIFY_KINDS=alert,reorg`), not of each
start. Keep the finished files of `opening-instances/`, `header-chain/`
and `sp1-proofs/` synced beside it from the hub, before its replica and
never deleting there, and stop once it acted; `deploy/hub/sync` does so
([deploy.md](deploy.md)). Never run Litestream on the standby itself.

Run without the entrypoint (`licash-hub --standby-keys ...`, as earlier
releases did, with no `standby-restored` in its `<data>`), nothing would
restore a newer ledger, so it never stops for one: it alerts at start and
takes each step at its midpoint on the ledger it has.

Before its first act of its own it writes `<data>/standby-acted` and alerts:
its ledger is then its own, and the entrypoint never restores over it
again, nor over a `hub.sqlite` it did not restore itself (one a standby of
an earlier release ran on: adopt it with `touch <data>/standby-restored`
if that standby never answered on it). It then answers as any copy does:
a claim of notes spent after its copy is paid in full, and its answer, if
the witnesses keep it first, is the one every copy signs. Never restore
the hub from it. To serve wallets again, stop it, restore the hub from its
newest backup with its seed and take the contracts over ([Taking
over](#taking-over)); remove `standby-acted` and `hub.sqlite` from the
standby's `<data>` once the contracts it played have ended, and it is
restored afresh at its next start. What it sweeps and collects goes to its
own wallet.

What the standby's machine exposes: `hub.sqlite` holds the secret of each
opening, and with the witness key whoever holds them answers each
contract's disputes as the hub. Holding a contract as well, they can be
paid all it claims with the hub's reserve, whatever it is owed, for each
contract they hold. They mint no note, and take nothing a holder is owed.

The responder can only answer what its node shows it. The hub alerts once
if the node's tip stays unchanged for 12 blocks' time (2 hours, 6 minutes
on Mutinynet, never on regtest), which means the node is stalled, out of
sync or cut off, once if the responder's rounds fail for 10 minutes, and
once if one round does not return in 10 minutes (something it waits on is
stuck; a thread of its own looks every 30 seconds). It alerts again once
each recovers. A round stuck so that the hub's every task waits is told
in its log at once, and to `LICASH_HUB_NOTIFY`'s targets only once the
hub runs again (restarted): watch `/health` too.

A response commits the hub to a proof: its assertion must confirm within
the assert window (48 blocks on signet, 2,880 on Mutinynet, 2 of them to
confirm in), or the
holder's timeout pays her what she claims, as if it had not responded. So
the hub proves one statement at a time, earliest deadline first, and
responds to a claim only if its prover can still make that proof in time
without making one it committed to late. It does not set a proof it is
making aside for one due sooner: a claim's proof is planned after the one
being made, and the hub responds only if it is in time then. Contested by more holders at once
than it can prove for, it proves for the largest stakes and lets the others'
timeouts pay them (a claim is decided on the poll after the one that first
saw it, all of them known). It plans with its prover's speed, measured at
startup (`licash-sp1 probe <program>`, then `licash-sp1 bench` once per device, kept in
`<data>/sp1-proofs/bench.json`: delete it to measure again, as after
changing the GPU). The probe also executes the program contracts open
under on the benchmark's input, which the image's own library made: a
program built before a change of the format of notes, spends or Bases
panics reading it, and leaves the prover not ready. Before it keeps or
signs anything of a new opening, the hub executes the program the
opening's Base names on an input of that Base (`licash-sp1 hp-reads`), and
refuses the opening with 503, and alerts, if the program can't read it: it
could prove nothing of such a contract, and each claim of it would be paid
all it asks. A hub of the mock authority has no prover and checks neither. So that no claim it could reduce is paid by a timeout,
it opens a contract only if its prover could make, one after another in an
assert window, the largest proof of an exit of every contract it is
committed to and of the new one (all its headers to the close, and the
most its publication and evidence may carry; of a chained contract, its
tail and openings, and not its age), and the one batch of its header chain
a dispute may wait for: its holders may all exit at once. It checks this as a holder opens and again, holding its funding lock,
as it funds F, and refuses an opening with 503 when there is no room, or
while its prover is not ready. `--contracts-proof-scale` scales each
proof's estimate (1 by default), for the contracts it opens and the claims
it responds to alike: above 1 for a prover slower than its benchmark, below
1 for a hub whose operator runs machines beside it by hand, or to admit
more than it can surely defend. With `--rent-key` it is 1 or more (the hub
refuses to start otherwise): the hub plans with the machines it rents
instead (Rented provers, below). Long contracts
take the most room, as a proof grows with the headers it checks, but those
of a chained graph, which take no more than short ones. A prover not ready (none installed, no
Groth16 setup, under 8.5 GB of memory, a failed benchmark) responds to no
contested claim. The hub's notifications alert it, a prover that fails, a
proof the plan would make late, an assertion's deadline 6 blocks away
unproven, the claims a round gave no response to, and more contracts open
than proofs of the smallest one its prover makes in an assert window (the
exits it can contest at once). Each proof's work is
in `<data>/sp1-proofs/<id>/`: its input, frozen once it first holds, the
prover's progress, carried on across restarts, its `prover.log` and
`proof.json`. The proof is pinned in `hub.sqlite` before the assertion
is signed.

#### Disputes on request

A test hub can dispute a claim its holder asks it to, though the claim is
owed whole, as a dishonest hub would: for holders to try their wallet's
contest on a test network without a second, dishonest hub. Only a build
with the `forced-disputes` cargo feature can, its image
`ghcr.io/lichenbtc-org/licash-hub-disputes` (and
`licash-hub-disputes-standby` for its standbys), and only when told how
many such disputes it may lose in all:

```sh
licash-hub run --chain ... --contracts --contracts-forced-disputes 5
```

`--contracts-forced-disputes N` (`LICASH_HUB_CONTRACTS_FORCED_DISPUTES`,
0 by default, none) is refused on Bitcoin's network. With it above 0,
`/v1/info` names the feature `forced-disputes`, and the hub takes
`POST /v1/contracts/openings/{id}/dispute`, its body the holder's 64-byte
Schnorr signature by the contract's claim key over the tagged hash
`licash/contracts/dispute/v1` of the contract id (`wallet-cli contract
force-close --dispute` sends it). Asked again, the request stands; past `N`
contracts asked in all, it is refused (409). Each contract asked is kept
in `hub.sqlite`, component `forced_disputes`, for good: a later forced
close of it is disputed too, while the hub runs with the flag. A hub
without the feature never reads it, and one restarted with the flag at 0
disputes no more claims, but never tries to prove a response it already
signed so.

When that contract's claim is requested and owed whole, the hub responds
that it is owed nothing, which it cannot prove and never tries to: her
wallet contests, the hub asserts nothing, and her contest's timeout pays
her claim and the hub's reserve (100 000 sat on signet and regtest, 60 000
on Mutinynet), each forced dispute a loss of the hub's. A claim owed less
than it asks is answered on its evidence as ever. A holder whose wallet
does not contest in time is paid nothing: tell testers to keep it online.

A standby of the release image that takes over such a dispute alerts that
the hub's statement does not hold, and asserts nothing all the same: run
`licash-hub-disputes-standby` beside a hub that disputes on request.

### The header chain

A contract of graph id 11 on is decided on the hub's header chain, proven once
(docs/sp1.md, The header chain), so that its proof does not grow with its age:
contracts of 6 to 24 months cost the hub what a new one does. The hub keeps
the chain in `hub.sqlite` (the component `header_chain`: its start, every header
after it, the receipts of the chain program) and the receipts' files in
`<data>/header-chain/<chain program's id>/`, beside it.

- **Start.** At the first quote of a chained contract, 144 blocks below its
  checkpoint (a holder can name a block near the tip, which a reorg could take
  back, and nothing authenticates a start). A hub quotes a checkpoint only if
  it is a block of the chain in the state its Base binds (it follows the node's
  as it quotes), and refuses with 503 otherwise.
- **Following.** Each poll of the responder follows the node's chain through
  the blocks 6 deep, in the hub's process, with no proof. A reorg cuts the chain
  back to the last block it and the node agree on, and the receipts, and the work
  kept of batches, beyond it; the chain is cut back only on what the node says of
  its blocks, never on what it fails to say. Its operator is told of a chain that
  cannot follow the node's (a start no longer on it, a reorg of 1,000 blocks).
- **Proving.** A batch is proven by the hub's prover when no dispute's proof
  can run, for a day of blocks since the last receipt, or for the blocks a
  dispute asks for at once, which is made before another dispute's proof, as that
  one cannot start without it. A batch of the day is stopped for a dispute, and
  proven again whole after it. A receipt is kept only if the chain still
  commits it and its file is the one that was made (a digest is kept); the newest
  four are, and the newest that is 100 blocks below the tip, so that a reorg
  does not leave the chain to be proven again from its start. The prover is not
  ready without the chain program installed (`sp1/programs/<id>.elf`).
- **A dispute** asks for the receipt through the last block of its exit (its
  request, publication, response and disclosure), takes the few headers after
  it that carry the work its contract asks, and opens what the judgment reads. Its
  proof is frozen with that receipt (`<data>/sp1-proofs/<id>/chain.receipt`) and
  proves it alone. Behind by more than a day (the hub down for days), a
  dispute waits for the batches that catch up, which no admission has reserved
  for: keep the hub running, and its chain proven.

Back up `hub.sqlite` and `header-chain/` as above. A hub without its header chain (its component
lost, a restore older than the chain) cannot prove a chained dispute and is
told so; its holders' claims are then paid by their timeouts. Upgrading from a
release before graph id 11 starts no chain until the first chained quote and
changes no contract opened before: they keep their programs and their
reserves. A release that changes the chain program (a change to `licash-chain`,
or to the zkVM's recursion) is a new chain, proven from its start, and its
statement a new program; the receipts of the old chain are for the contracts
opened under it.

The image of apps/hub/Dockerfile (x86-64) has the prover, which proves on
the GPU when the container has one (`--gpus all`, or a Compose
`deploy.resources.reservations.devices` entry with the NVIDIA runtime;
drivers 570 or newer, 24 GB of GPU memory), on the CPU otherwise, and
all it needs with no network: SP1's public Groth16 setup, its GPU server and
the programs contracts open and opened under. The prover is not ready
without the one they open under, and responds to no claim of a contract
whose program it lacks (alerting the operator).

On an RTX 3090 a dispute's proof takes about 75 s (73 s measured, and 13 s
of its program's setup once a process), a chained contract's the same
whatever its age, and a batch of the header chain about 2 s more than its
setup. A contract of an earlier graph (id 10 and below) takes more for each
header since its checkpoint. On the CPU a proof takes 48 GB of memory or
more and about 25 minutes (17 minutes with 93 GB, measured on 32 threads):
too slow for many disputes at once. ARM images have no prover: their hubs
respond to no contested claim on signet.

The hub proves one proof at a time: two or four at once on one GPU took as
long each. Its operator says how much faster than its benchmark its prover
is with `--contracts-proof-scale` (1, by default), the time a proof takes
over the time the benchmark says. The hub then opens contracts and responds
to claims as a prover that fast would. When the proofs it committed to are
in time only at that speed, it alerts its operator, once, with how many and
the block the first is due by. A response whose proof is not made in time
pays the holder what the claim asks, as no response would have, and costs
the hub its fees besides: leave it at 1 until a faster prover has been
tried. With `--rent-key`, the hub rents machines when its proofs need them
(below).

#### Rented provers

With `--rent-key <market>=<file>`, the hub rents GPU machines on GPU
marketplaces when its proofs need them, and lets them go once they do not:
clore.ai (`clore`) and vast.ai (`vast`), on-demand, each by its API key in
a file. Configure one market, or several so that one down, out of funds or
out of offers does not stop it: each rent takes the cheapest offer that
fits among all.

The hub resolves each rented machine's address once per attempt and
requires a public IP. It uses the same IP and port for the greeting and
for SSH, checking the machine's host key.

- `--rent-machines N` (1): the most machines rented at once. Fixed: the hub
  never rents more, and admits only what these and its own prover can make.
  A machine released but not yet confirmed ended by its market (its release
  failed) is billed still: it frees no slot of this count, but all open
  rentals, those and the machines rented, are never more than twice N, and
  both counts are checked before every offer tried. A release the market
  accepted while the machine stays listed is repeated, and told to the
  operator after 15 minutes.
- `--rent-usd-hour` (1.0): the most a machine may cost an hour, as billed:
  one its host repriced between the offer and the rent is released once
  listed, at most a few minutes of it paid.
- `--rent-gpu` (`RTX 3090,RTX 4090`, those tested): the GPU models a machine
  may have, as parts of their names. A machine also needs 24 GB of GPU
  memory, 64 GB of memory and 16 threads (the Groth16 wrap runs on its CPU).
- `--rent-image`: what the machines run, by default the prover image of the
  hub's own commit, `ghcr.io/lichenbtc-org/licash-hub-prover:sha-<commit>`,
  which CI publishes with it. A build of no known commit (one made by hand)
  needs it told.

Each is `LICASH_HUB_RENT_KEYS` (comma separated), `LICASH_HUB_RENT_MACHINES`,
`LICASH_HUB_RENT_USD_HOUR`, `LICASH_HUB_RENT_GPUS` and
`LICASH_HUB_RENT_IMAGE` in the environment.

Before configuring it, check it: `licash-hub rent-test --rent-key ...`
tells each market's balance and the offers that fit, and whether the image
may be pulled, and with `--machine`
rents one, waits for it, probes it and releases it (a few cents; its ledger
is `<data>/rent-test`).

**How it plans.** The hub plans each proof as made by its own prover, if
ready, and by `--rent-machines` rented ones, each taken as proving only
about 45 minutes after it is rented (two attempts at a machine that comes
up, and its probe), and as failing each proof once: it opens contracts and
responds to claims within what those make in time with room for a machine
to fail a proof late (3 minutes past its planned time, 2 more before it is
taken as lost, and the renting's looks to notice and hand it on) and for
another, rented then, to make it again in full, and alerts when the proofs it
committed to would be late even with all of them. To respond to a claim, it
plans a machine making a proof as held by it until then, that proof failing
once too. For a proof that can start now it rents at
once, the fewest machines that make in time what all would; for one that
can start only later (a standby's, from halfway through its window) it
waits until a machine rented 10 minutes later would be too late. It lets a
machine go after 10 minutes idle, once one rented later would do as well. Rented
machines are planned as 1.5 times slower than the reference benchmark: the
hub's own, if it proves on a GPU; otherwise one machine rented at start is
benchmarked, kept in `<data>/rent/bench.json` for the image, and the hub is
not ready to respond until then. A benchmark is not taken at its word: it
must be of a GPU no faster than those rented are, and account for the time
it took here. A proof under its holder's own setup is
made by the hub's own prover alone, and so is the header chain's batch a
dispute waits for while the hub's own prover is ready, even on its CPU (slow,
but never waiting for a machine to be rented). A machine that takes longer than planned
is let go of, and its proof made elsewhere.

**What it handles.** A machine that does not come up, fails its probe
(no GPU, too little memory, the image's programs missing), fails a job, or
whose proof does not verify, is let go of and avoided for a day; its job is
made by another. After a machine fails, those that did their work before are
rented first for six hours. A proof failing on a machine that made one kept
is taken as the proof's: that machine is kept. Three machines failing one
after another, or an image lacking the programs, pause the renting (10 minutes, doubling up to 4
hours), and the operator is alerted. A receipt of the header chain a machine
makes is verified before it is kept (`licash-sp1 chain-verify`).

**State.** `<data>/rent/rentals.sqlite` holds every rental, written before
it is asked, so that the hub releases what it rented even when a market did
not answer or the hub stopped: at each start and every 5 minutes it settles
it with what the markets list, releasing the rentals it does not hold (an
earlier run's), and extending the leases of those it does. A machine also
exits after an hour with nobody logged in. A market's account is the hub's
alone: a standby runs with its own (its own `<data>/rent`, not synced), and
a labelled rental the ledger does not name, 12 hours old, is told of, not
released.

**The image.** Before renting, and every 5 minutes, the hub asks the
image's registry for it as anyone would: an image no market could pull
(private, or not there) rents nothing, and is alerted. A package CI
publishes to ghcr.io is private until its owner makes it public (the
package's settings on GitHub), once.

**Alerts.** The hub's notifications tell, as each starts (again if it
changed or came back, at most every 6 hours; meanwhile in the log): no
market could rent a machine now (a key refused, no offer that fits, a
balance under a lease of the cheapest), a rent that failed in every market,
a release that keeps failing (billed meanwhile), a market not listing the
rentals the hub holds, a lease not extended, a stray rental, the renting
paused, the image unpullable, and proofs late even with all machines. With
markets configured, its own prover's not being ready is no alert, unless it
was ready before (a GPU lost). A rent that fails in every market is tried
again after a minute, doubling up to 10 minutes. Startup is not refused by a
market's trouble: renting that cannot start is alerted, the hub proving on
its own.

**Privacy.** A machine rented sees what it is sent: a dispute's input (its
contract's evidence: the exit's transactions and the notes it cites). Its
host can withhold or delay a proof, not forge one: the hub verifies every
proof it is given, whoever made it. The hub plans for one machine failing
each proof; machines failing it one after another (one host behind several
of the cheapest offers, say) can still make it late, and a claim the hub
responded to then pays its claimant, the hub's reserve with it. A hub whose
own prover makes its proofs in time alone does not depend on them.

What a machine runs: `ghcr.io/lichenbtc-org/licash-hub-prover`
(apps/hub/Dockerfile, `--target prover-worker`, x86-64), the hub's prover of
the same build behind an SSH server, as root:

- `LICASH_PROVER_SSH_KEYS`: the public keys that log in, one a line.
- `LICASH_PROVER_HOST_KEY`: the server's ed25519 key, its OpenSSH private
  key file in base64, so that its public half can be pinned; without it,
  one is made at each start. The image holds none. The hub makes one for
  each machine, and a key it logs in with at each start.
- `LICASH_PROVER_SSH_PORT`: 22 by default; the hub uses 2222.
- `LICASH_PROVER_IDLE_EXIT`: seconds with nobody logged in after which it
  exits; never by default, an hour as the hub starts it.

Each job is `licash-prover-job [--within <seconds>] <command> [args]...`
over SSH: its files in as a tar on stdin, `licash-sp1 <command>` run on
them (`probe`, `bench`, `hp-prove`, `chain-prove`, `hp-exec`,
`chain-exec`, with paths relative to them), and the files it made out as a
tar on stdout (its stdout kept as `stdout`). One job runs at a time (one
ending is waited for up to 30 s, exit code 75 after that), and a job ends with its SSH session, after `--within`
seconds (124) or on `licash-prover-job stop`, with the GPU server it
started. The hub takes back only the files the job makes, as regular files
of 64 MB at most.

The hub stops, with an error, when one of its loops stops: the chain's
watch, the tweaks' index, the watch over payments
out, the contracts' responder and sweeper. Run it under a supervisor that
starts it again (as Docker's `restart: unless-stopped`).

With `--onion`, the hub also serves its API as an onion service of a Tor
client of its own (Arti), and announces its URL, reaching the relays
through Tor too. The service's key is in `<data>/tor/state`: back it up to
keep the address. Under load, the service asks its clients for a proof of
work (Tor's onion service defense), unless `--onion-pow false`: each new
circuit to it then costs work, and the hub caps the contract requests in
flight over one circuit (see below). Licash's own clients solve
it, as do Tor clients from 0.4.8 on.

From one source, the hub serves at most 8 contract requests at once: past
them it refuses as unavailable until one is answered. A source is an onion service's circuit (every
stream of one rendezvous shares it, another circuit is another source), or
else a client's IP address, whatever its ports: an IPv4 address over IPv6
is that IPv4 address, an IPv6 address is taken exactly. Clients behind one
NAT share a source. Asking for many thus costs many circuits (over Tor,
many proofs of work while the service is under load) or many addresses.

Behind a reverse proxy, the hub's TCP peer is the proxy: every client
would share its one address. Name the proxy with `--trusted-proxy`
(`LICASH_HUB_TRUSTED_PROXY`), an address or a CIDR block, repeated or
comma separated. From a trusted peer only, the hub reads
`X-Forwarded-For`, from the right while each address is trusted: the
first that is not is the client (the leftmost if all are). It ignores the
header from any other peer. A trusted proxy's header that does not parse
(an entry that is not a bare IP address, such as one with a port, or more
than 16 entries) has requests refused as invalid, so a
misconfigured proxy shows at once. For Traefik:

- set the entry point's `forwardedHeaders.trustedIPs` to nothing (the
  default), so Traefik replaces any `X-Forwarded-For` its clients send
  with the address it saw, rather than appending to theirs;
- run `licash-hub run --listen <private address>:8338 --trusted-proxy
  <Traefik's address or network>`;
- firewall `--listen` so only Traefik reaches it: a client reaching the
  hub directly from within a trusted block could name any source.

The hub bounds what runs at once, but not
how often one client asks. On the clear web, also limit each client's
request rate at the proxy (Traefik's `rateLimit` middleware, with
`sourceCriterion.ipStrategy`), keyed by its address, at well above what a
wallet asks (a few requests a second, in bursts of some tens).

Notification targets are Apprise URLs (`gotify[s]://`, `tgram://`,
`ntfy[s]://`, `json[s]://`, `apprise[s]://`); `test-notify` checks them.
Each notification lists the event's figures, ids cut to 12 characters as
on the dashboard: a spend released or a lock paid or refunded shows the
hub's income, its fee, and its rate as a percentage of the amount. Costs,
such as the miners' fees of its contracts, go unrecorded, so no profit is
shown.
`--notify-kinds` picks the kinds of event: by default all but locks
admitted (`locked`), still under way, whose fee is the hub's only if they
pay. The high-priority ones need
a look: a double spend refused; a lock activated on Bitcoin (its preimage
published in time, so it pays), or one the hub had refunded already, after
a reorganization (it owes the payee too: check the reserves); a
reorganization at or below a checkpoint (the hub follows Bitcoin no more,
taking and refunding no locks, until you act); a halt; and alerts.

```sh
docker build -f apps/hub/Dockerfile -t licash-hub .
docker run --rm -v licash-hub:/data licash-hub init
docker run -d -p 8338:8338 --shm-size 2g -v licash-hub:/data licash-hub
```

The prover's executor maps its runs in `/dev/shm`, which a container has
64 MB of unless given more (`--shm-size`, Compose's `shm_size`): the
prover is not ready with less than 1 GB.

## Keysets

A hub issues under one keyset, index 0 of its seed, made by `init` and
never rotated: this release has no command that adds or retires one.

Rotation, when it comes, keeps these rules, each forced by what a keyset
is tied to now:

- Spending. A proposal names one keyset, for its inputs and its outputs
  alike, so a hub that stops issuing under a keyset stops its notes being
  spent at all. Retiring a keyset therefore needs a proposal whose inputs
  are of the old keyset and outputs of the new one first: a change to the
  spend's format, its owners' signatures and every verifier of it,
  contracts' programs included.
- Issuance. Under a retiring keyset the hub issues only what it was bound
  to before it retired it: grants it offered and not yet released or
  forgot, and the pay or refund branch of each lock under it. Everything
  new is under the active keyset.
- Redemption and evidence. Notes of a retiring keyset stay spendable into
  the active one, and its spent set, issuances and the evidence citing
  them are kept, for as long as a contract opened under it is open or a
  claim citing its notes can be made: never deleted with the keyset's
  retirement.
- Identity. A hub's proof of identity signs its list of keysets
  (`Info::identity`). A wallet adds a hub of one keyset only, and keeps
  the list it first proved for good: it takes no other from the hub, even
  signed, since a hub showing a list to one wallet and another to the rest
  would tell that wallet's notes apart. A signed list that differs, heard
  from the hub or relayed by a swap provider (`/v1/swaps/info`), is kept as
  a dispute in the wallet's file: the hub's own proof that it told two
  parties two things. A disputed hub is no longer added, paid at or given
  a contract; its notes there stay spendable and its contracts
  recoverable. Rotation therefore needs wallets that take a new list on
  terms every one of them can check alike, such as a list announced ahead
  on Nostr: not yet designed.
- Upgrade. A ledger of before names one keyset with no state: it is the
  active one. Marking keysets active or retiring is a new component of
  `hub.sqlite`, made with the first rotation, never inferred from its
  absence.

## Upgrading

Stop the hub, back up `<data>` (see the backups above), replace the binary and start it
again, except from a ledger of schema 5 or earlier, whose hub is not replaced (below).
Before starting it:

- Install every program of `sp1/programs/` (see `docs/sp1.md`): a contract
  keeps the program it opened under for as long as it lives, and a prover
  lacking one responds to none of its contested claims.
- Every store a build since value notes wrote is read, a component of an
  earlier version stepped forward at the first start
  ([releases.md](releases.md#compatibility)); a component of a later
  version, as after a downgrade, is refused and left as it is. A database or
  file of a layout before value notes is refused by name, never read nor
  replaced.
- On signet and Mutinynet this release quotes graph 20 (spends of 64 outputs
  and transaction locks), under a new program `00856902…`
  ([releases.md](releases.md#contract-generations)): install it first (the
  image holds it, beside `00bfbfef…`). Contracts opened before (graph 19)
  keep their generation and are proven with `00bfbfef…` until they end; while
  one lives, the hub takes spends of 16 outputs at most and no transaction
  lock, and opens the wider limit once none does. A wallet of a release
  before refuses the quote, so upgrade the apps your users run with it.
- This release proves with SP1, not RISC Zero (docs/sp1.md): its contracts
  open under Base v7, and it reads no contract opened under RISC Zero. It
  refuses to start on a contracts store (format 4 or earlier) holding a
  contract that has not ended, saying so: run the release before until
  they end (`--contracts-max-live 1` stops new openings), or start this one
  from a new data directory, giving them up. Their proofs' work in
  `<data>/hp-proofs/` is neither read nor removed: delete it once they
  ended. The benchmark is measured again, in `<data>/sp1-proofs/`.
- The first start of this release serving wallets binds `hub.sqlite` to
  `<data>` (the component `generation`, and the file `ledger-generation`):
  a ledger of a release before has neither, and serves as it did. Leave
  `ledger-generation` out of backups and syncs, and in place on a
  restore: the backup taken before the upgrade, restored in place, is then
  held until promoted (`licash-hub ledger-promote`). A release before
  ignores both.
- The first start of this release keeps in `hub.sqlite` the unlock of each
  spend the hub released before (the component `unlocks`, a hash for each,
  in one transaction): until then the hub derived it from its seed each
  time it cited the spend. Nothing else of the ledger changes, and a
  release of before still opens the file; the unlocks of what it releases
  meanwhile are kept at the next start of this one.
- The first start of this release adds to `hub.sqlite` the component
  `minted`, empty: no release before minted (`licash-hub mint`). A release
  before still opens the file, and ignores it.
- A Core login of the hub's limited by `-rpcwhitelist` needs, with
  `--contracts`, `listtransactions`, `getmempoolentry` and
  `abandontransaction` too (above). Without `listtransactions` its operator
  is told, and a hub stopped between funding a fee coin and keeping it
  funds another.
- A hub of `--contracts` started without witnesses refuses to start:
  name its witnesses ([Contract witnesses](#contract-witnesses)), and on
  signet, with contracts signed before, import them first; or, on regtest
  and signet, keep them in `hub.sqlite` alone with
  `--contracts-witnesses none` (`LICASH_HUB_CONTRACTS_WITNESSES=none`).
  Its contracts under way are answered only once it runs again, so do this
  before their deadlines. Never start an earlier release on a `hub.sqlite`
  bound to witnesses: it knows none, and signs as if it had none.
- Witnesses keep which copy of the hub leads ([Taking over](#taking-over)):
  upgrade every witness before taking over, as one of an earlier release
  refuses it. Nothing changes until a first takeover: no epoch, no
  `contracts-instance`, every copy unfenced as before. Once one copy took
  over, an earlier release of the hub on another copy opens no contract
  (its enrollments are refused), and answers as ever, but still serves
  wallets. An upgraded hub with witnesses asks them which copy leads at
  start and every minute; one unreachable is tolerated.
- On Mutinynet, new contracts take the terms of Bitcoin's network (above):
  144 blocks at least to respond, 2,880 to prove and assert, 288 for the
  holder to challenge and 144 for the hub to answer, a 60,000 sat reserve,
  4,032 blocks at least. A hub there refuses to start, saying which,
  with a `--lock-window` below 144 blocks (the default) or a
  `--contracts-max-blocks` below 4,032 (the default is 52,560). Contracts
  open keep their terms. Signet's and regtest's terms are unchanged.
- Recovery windows are the operator's to choose ([Recovery
  windows](#recovery-windows)). A hub started without the new flags quotes
  exactly as before. Its info now says its windows (`contracts.windows`),
  which earlier apps ignore. Updated apps refuse a quote with a window longer
  than a week, which no network's default is.
- Openings speak version 3 of the opening protocol: she signs her deposit
  into F before the hub signs. Upgrade the hub first, then the apps. An app
  of version 2 opens no contract at a hub of version 3 until it is updated.
  An opening already under way when the hub is upgraded finishes once its
  app is updated too, before the hub abandons it after an hour idle. One
  the hub had already signed finishes the old way. Once a hub has stored an
  opening of version 3, do not downgrade it: an earlier release cannot read
  that opening.
- The hub converts nothing: no deposits on Bitcoin, no Lightning gateway
  and no swaps, and it reads no swap provider's file. Remove `--lnd`,
  `--ln-*`, `--swaps*`, `--deposit-*` and `--allow-unbacked-locks` from its
  command, which it no longer knows. It no longer opens the `deposits` and
  `lightning` tables of `hub.sqlite`, nor checks that an earlier release's
  gateway or swaps are done: finish them under the release before it first
  (`sha-4dc35057` is the last with the Lightning gateway). Run a swap
  provider (`licash-swaps`) for what users had from the hub.

### From a ledger of schema 5 or earlier

A hub of value notes (note format v7) reads a `hub.sqlite` of ledger schema 6
only, and there is no migration. A note is of any amount, hidden from the
hub, and a hub's fees on a spend or a branch of a lock are flat, so the
ledger counts what it knows in public instead (see [Notes and
fees](#what-the-hub-charges)): a ledger of schema 5 or earlier is refused at
start, saying so, and left as it is, and its contracts end under the hub that
opened them, which keeps its binary, its programs and its URL. A Docker hub
that follows `main` must be pinned to its own `sha-` tag first. When they
have closed, make a hub anew with `init` in a new `<data>` and a new seed;
never copy the old `seed` into it. The swaps wallet of that release,
`<data>/swaps/wallet.sqlite`, is of an earlier wallet schema, refused by this
one: spend or pay out its notes with the old binary first. `licash-hub audit`
and `init --max-pow` are gone, and so are the `--spend-fee-ppm`,
`--lock-fee-ppm` and `--refund-fee-ppm` flags.
