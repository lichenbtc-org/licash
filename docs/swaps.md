# Swap provider reference

`licash-swaps` serves a swap provider (`crates/licash-swaps`) over the HTTP
API of `licash_api::swaps`: clients swap notes at one hub for notes at
another, with a timed lock at each, a point lock ([hub.md](hub.md)): a swap
of notes is of point locks only, while what touches Bitcoin or Lightning
(payouts, invoices, deposits, receipts) stays on hash locks. The provider
is asked to lock to a one-time address of the client's, one for each
swap, invoice or deposit, never the address the client reuses, so it sees
the point or hash, amount and timing of its lock and cannot link requests
to one wallet by address.
`licash-swaps --help` lists the commands, flags and environment variables.

```sh
licash-swaps --data ./swaps init --network signet  # prints the provider's address
export LICASH_WALLET=./swaps/wallet.sqlite LICASH_WALLET_CHAIN=URL
licash-wallet hub add https://hub-a.example
licash-wallet hub add https://hub-b.example
licash-wallet receive payment.json              # fund it at each hub
licash-wallet lock claim --hub URL LOCK PREIMAGE  # or as `licash-hub mint` prints
licash-swaps --data ./swaps address --chain URL # fund it on Bitcoin
licash-wallet contract open https://hub-a.example  # protect its notes there
licash-wallet contract open https://hub-b.example
licash-swaps --data ./swaps run --listen 0.0.0.0:8340 --fee-ppm 2000 \
  --chain URL --notify tgram://BOT_TOKEN/CHAT_ID
licash-swaps --data ./swaps status
licash-swaps --data ./swaps events --follow
licash-swaps --data ./swaps dashboard
licash-swaps lnurl --lnurl-url https://swaps.example CODE  # a static donation LNURL
```

`status` shows earnings, aggregate balances, swap outcomes and losses,
without listing transactions or identity details. `status --details` adds
per-hub balances, the address and ten recent swaps; `status --swaps N`
requests a particular number. `status --json` retains the full structured
output and its default of ten swaps. Individual fees show their share of
the swap amount, including miner fees for Bitcoin payouts. Normal text
logs omit timestamps and Rust targets; `RUST_LOG=debug` reveals diagnostic
configuration, and `--log json` retains structured logging. Warnings remain
visible.

`dashboard` opens on completed volume, gross fees, operations in progress
and loss events. The settlement queue shows the nearest known deadlines
first. Swaps includes deposits on Bitcoin and Lightning receipts. A payment
from several hubs counts once. Its first lock has no separate claim state:
while collecting, the dashboard keeps its deadline alongside those of the
other open parts. Unknown deadlines are flagged separately.

Liquidity shows the notes at each hub, what accepted swaps, funded deposits
and held Lightning receipts reserve before locking, and the estimate left
after a lock fee, before route limits. Runway projects the change over the
selected period. The onchain figure is unspent inventory. Earnings shows
gross fees and the face value affected by loss events, including partial
losses. Neither is net profit: the records do not establish all mining,
routing and hub costs or the exact loss of every part.

The dashboard
reads `<data>` only, beside the running provider or without it, and never
writes or migrates its files. History comes from the records themselves,
over a range of 24 hours to all of it (30 days at first, or `--range`)
against the range before. Arrows or digits turn the pages, `[` and `]` the
range. Tab chooses a list, up and down select a row, Enter opens its
snapshot and Esc returns. `--json` keeps the existing page names and
historical swap totals for scripts. Live reservations, the open queue and
health take incoming payments into account in both views. The dashboard
does not upgrade storage. For an older supported layout, start the provider
to perform its normal upgrade before opening the dashboard.
A read failure keeps the last good data and the help/quit keys; `?` shows
the error detail.

`init --network` names the network of its hubs, `bitcoin` by default.
The provider swaps between the hubs its wallet added, up to what it holds
at the destination hub; an alert says when that falls below `--min`, once
a start until it recovers. Back up `<data>/wallet.sqlite`: it holds
the wallet's tables and the provider's swaps in one SQLite database, so that
one snapshot of it (`sqlite3 wallet.sqlite ".backup FILE"`, or a copy with
the provider stopped) is the whole of them, the contracts it keeps included
(and `<data>/contracts`, their instances). A directory with a `swaps.sqlite`
or a `contracts.sqlite` of an earlier layout is refused by name, never read
nor replaced: there is no migration. So is a `wallet.sqlite` of the
release before note format v6 (wallet schema 6, its swaps in whole sats):
finish its swaps and spend or pay out its notes with that release first.
The provider counts in millisatoshis: its fees are exact to one, and
amounts of notes it is given (`--min`, `--max`, the fee bases) are in sat
with up to three decimals. A stopped provider takes its swaps on when
started again, but a swap whose client lock expires before it claims it is
lost (`status` counts it, and a high-priority notification says so):
`--margin` sets the blocks it keeps for that. Each round its wallet pays
to itself the notes it was paid that their hub knows the amount of (issued
in public, as a deposit's or a receipt's are), so that the notes made are
not known to it; a failed refresh is only logged and never holds a swap up.

A client's lock the provider will not use need not wait for its expiry.
Asked (`POST /v1/swaps/release` with `{"from": HUB, "lock": ID}`), the
provider gives it up if it never took it, or if its swap failed with no lock
or coin of its own made for it (a payment of an invoice that failed at its
node is such a swap, never started again): its wallet signs away the
notes the lock pays it and records that before answering, after which no
swap of that lock is taken. The client hands that release, with its own of
any change, to the hub, which refunds the lock at once
([hub.md](hub.md)). Every other swap is declined, its lock left to expire.
`/v1/swaps/info` names `release` in its features; a client asks only a
provider that names it, of a hub that names `refund-released`, and does so
by itself once the provider declined or gave up its swap.

A swap of notes is of point locks only, so that the two hubs see unrelated
points, not one hash. The client locks to the provider at hub `from` under a
point `T` (paid by a scalar `t`), and asks for the swap with a `tweak` `d`, a
nonzero scalar, in its request (`POST /v1/swaps`). The provider locks to the
client at hub `to` under `T + d·G`, expiring as the client's lock allows. The
client claims that lock with `t + d`, which the provider reads at hub `to`
(the lock's `preimage`) and, less `d`, claims the client's lock with: `t`.
The provider takes one only if both hubs name `point-locks`, as the lock's
kind and the tweak agree, and the tweak leaves a point. A swap of notes
under a hash, a point lock without a tweak or a hash lock with one is
declined, and the client's lock is given up as for any declined swap. It
names `point-locks` in `/v1/swaps/info` features; a client asks only a
provider that does, between hubs that do, and refuses the swap before it
locks anything otherwise: there is no hash fallback. A client records `t`
and `d` with the swap before it locks. The swap's `hash` in its record is a
hash of the point locked to at `to`, so that one swap is taken to a point.
Its provider's file is of version 4, which adds the table `provider_points`;
a file of version 3 gets it empty at its first open, and a swap with no row
is read as before. The provider's wallet claims the client's lock with a
scalar its hub `to` already shows, as it claims with a published preimage,
so it needs no contract of graph 21 for that. The client's wallet claims the
provider's lock at `to` where a contract of its at that hub (graph 21 or
later) claims it, with the protection a contract gives; where it has none
there, or installs no guard, on trust in the hub, as it claims a hash lock.

A client whose balance is split between hubs pays one swap of notes from
several (`POST /v1/swaps`, an optional `parts` list of `{from, lock, tweak?}`
beside the request's own `from` and `lock`, which is the first part; at most
8 parts in all). Each part is a client's lock at a hub of its own, and
`amount` is the total the client receives at `to`. The provider makes one
lock at `to` and claims every part or none: nothing is claimed before the
client claims that lock, which shows the secret all the parts are claimed
with. A provider that names `parts` in its features takes them; a client
asks no other, as one that does not would take the first part alone. The
locks lie under `T` (the first part) and `T + e·G` (each other part, `e` its
`tweak`, nonzero and unlike any other's), the provider's lock at `to`
under `T + d·G`: no two hubs see one point. The provider claims the first
part with `t` (the client's claim less `d`) and each other part with
`t + e`.

The provider takes the swap only if every part is a distinct lock, at a
distinct hub it swaps from (not `to`), certified by its hub, unsettled,
paying the provider, under the point the tweak says, and together they pay the amount and the fee on the total
amount, as for a swap of one lock. Each part counts against its own hub's
intake limit. The provider's lock expires as for one part, from the soonest
expiry of the parts: it is declined if that is too soon. All the parts are
recorded with the swap in one transaction, and a lock that is in a swap
already, as its first lock or a part, is declined in another. A swap
that failed before the provider's lock leaves every part to be released
as for one lock (`release`, one request for each part). Once the client has
claimed, the provider claims each part on its own, the soonest to expire
first, and records each as it ends: a restarted provider claims those not
yet claimed, a part refused for good is lost (the swap is, once none is
open), and one not answered is tried again, with an alert as for one lock.
The alert that hub `to` keeps the preimage is timed by the soonest part as
well, and names it. The file's version 4 adds the table `provider_parts`
too (a swap with no row has only its first part), made empty at the first
open of a file of version 3.

A payout on Bitcoin and a Lightning invoice are paid by several locks the
same way (`parts` in `POST /v1/swaps/chain` and `POST /v1/swaps/lightning`,
beside the request's own `from` and `lock`, at most 8 locks in all), by a
provider that names `parts` in its features. Every part is a hash lock under
the one hash, the invoice's or the coin's, at a hub of its own (not the
first's), and names no tweak: a payment is under a hash, so a tweak is
declined. The provider takes the request on the rules of a swap of notes
parts: distinct locks and hubs it swaps from, each certified, unsettled and
paying the provider, each within its own hub's intake limit, in no other
swap, and together paying the invoice or the coin's value and the fees on
it. The routes of the payment end the slack before, and the coin times out
the margin before, the soonest expiry of any part. The provider makes one
payment or one coin and records every part with it in one transaction; it
holds every part's lock while it takes the request. An invoice of a
provider's own receipts, or one it pays through a peer in notes, is paid by
one lock only. A payment that failed before its node started it, or a payout
that failed before its coin was funded, leaves every part to be released
(`release`, one request for each part); once the node's payment shows the
preimage, or the client's claim of the coin does, the provider claims each
part on its own, as for notes, recording each as it ends, so that a
restarted provider claims those not yet claimed. A payout refunded
leaves every part to expire back to its client. The table `provider_parts` of the file's version 4 holds the
parts of invoices and payouts too: nothing is added to a file of version 3
beyond it.

The wallet pays from several hubs only when no single hub it holds notes at
covers the amount and the provider's fee, and only a provider naming `parts`
(`Wallet::swap_from_any`, `Wallet::pay_invoice_via_any` and
`Wallet::payout_quote_from_any` then `Wallet::payout`). It lists the hubs
the provider swaps from (and, for a swap, not the hub swapped to), each with
the notes it holds there less the hub's lock fee, within what the provider
takes in there (`takes_msat`), and locks at the fewest hubs that pay the
total together, those holding most first, each as much as it can until the
last takes the rest; one hub that covers pays alone, as before, and without
`parts` or the means the hub holding most is asked alone and fails as a
payment from it does (insufficient funds). The wallet records the payment, its
first lock and every other lock (`lock_parts`, of the wallet's file of
version 11, which adds the table empty: a payment of one lock has no row)
in one transaction before any is sent, sends the locks beside the first
first, and asks the provider once, naming every lock, only when each is
certified. A lock not sent when the wallet stops is sent when it resumes,
and the provider is asked only then. A lock refused by its hub (its notes stay
reserved while the wallet asks the hub to void the request, which refunds it at
once, less the hub's refund fee) or given up fails the payment, and the wallet
has every other lock released at once (`release`, with the hub's refund of it),
those it could not release waiting for their expiry. So does the provider's declining or giving up the payment.

With `--chain URL` (Bitcoin Core's RPC, `http://user:password@host:8332`, or
Esplora, `esplora+https://esplora.example/api`), the provider also pays notes
out on Bitcoin: a client locks the coin's value and the fees to it at a hub,
the provider pays a coin of its own to an HTLC under the lock's hash, timed
out `--payout-margin` blocks before the lock expires, and claims the lock
with the preimage the client's claim of the coin reveals on chain. A client
paying out to a silent payment address sends its scan key blinded, and the
provider answers its share of it by the coin's refund key, with a proof: the
client's claim then pays the output its payee finds by the claim's tweak,
while the provider never learns the address. A coin
never claimed comes back to the provider once timed out. Each coin is paid at
the chain's estimate when taken (no payout on mainnet without one); a coin in
no block 12 blocks before its timeout is canceled, its coins paid back to the
provider in its place, and a refund in no block is made again at a higher rate
as the client's lock's expiry nears, all of the coin at most. A refund is
followed until six blocks deep: one a reorganization takes out of the chain is
alerted and taken on again, the coin refunded anew or the client's claim taken
on the hub. A claim is taken from the chain source's mempool, without waiting
for a block: the source must be an Esplora, or a node of version 24 or later
whose login may call `gettxspendingprevout` and `getrawtransaction` (add both
to its `-rpcwhitelist`, if it has one). With one that answers neither, a
warning is logged each round and claims are read from the blocks only, which
a client can use to be paid twice. A refund the source refuses, or in no block
as the lock's expiry nears, is alerted once a run, and so is one mined after
the provider was paid the lock: it then owes the client. Fund it on chain at
the address `licash-swaps --data ./swaps address --chain URL` prints: its
wallet watches the chain from its tip when first started with `--chain`, or
from `--chain-from`. `--payout-fee-base`, `--payout-fee-ppm`,
`--payout-miner` (the coin's miners, on top), `--payout-rate` (sat/vB, the
least its transactions pay and the hint its clients budget claims at, else the
chain's estimate at start), `--payout-min` (1,000 sat, risen with fees by `--payout-fee-share`) and `--payout-max` set the
terms; `status` shows the coins, and an alert says when they pay out less
than `--payout-min`, once a start until they pay enough again. A provider
with payouts under way refuses to start without `--chain`.

The coin's claim script checks that the preimage is 32 bytes
(`OP_SIZE 32 OP_EQUALVERIFY`), as every lock's preimage is. Without that
check a client, who chose the hash, could claim the coin with a longer
preimage of it that no lock takes, keeping both the coin and its notes.
A wallet from before the check does not claim the coin of a provider after
it. A wallet after it claims the unsized coin of a provider before it, as
the coin on chain pays, and a provider upgraded with payouts open reads
the claims of the coins it made unsized, or takes them back, by the script
it recorded each paying.

A provider naming the `cosign` feature in its info claims coins by their
taproot key path, the coin's two keys signing together (MuSig2): on Bitcoin
a claim then shows a single signature, like any taproot spend, none of the
HTLC's script, hash or preimage. A wallet paid out tells the provider the
preimage directly (`POST /v1/swaps/chain/ID/cosign`) with its claim and a
nonce of its own; the provider records its lock paid, then signs last, and
the wallet broadcasts the claim by the key path in place of the one by the
script. A wallet whose deposit's notes are received asks the provider for
its claim of the coin by the key path (`POST /v1/swaps/deposit/HASH/cosign`),
signs it and hands it back (`POST /v1/swaps/deposit/HASH/sweep`); the
provider keeps it only signed over the claim it offered, paying it, and
taking the place of any claim made before, and broadcasts it. Its service
waits 30 seconds after a deposit is paid on before claiming it by the
script. Any failure leaves the claim by the script, as before: the key path
is one attempt, retried by nothing. A claim by the script out already is
left to confirm, the one by the key path being lighter and so no
replacement at the same rate; one made again at a higher rate as the
timeout nears is by the script. Nothing is stored in a new format but the
wallet's claims by the key path, in tables of their own: a provider or
wallet downgraded to a release before reads a key-path spend of its coin as
someone else's (a payout refunded, a deposit's coin lost), though the coins
went where they should.

A wallet pays for a coin to open a recovery contract with as any payout, to
its own address (see `contract open --with-notes` in the wallet's reference),
then opens the contract on it. Lightning pays for such a coin in two steps:
notes received at a hub over Lightning first, then locked to the provider as
any.

A client who never claims its coin costs the provider the fees of that coin
and of its refund, and holds the coin until it times out, while its own
lock simply expires back to it. So the provider bounds what such payouts can
cost: it takes at most `--payout-max-open` (32) payouts at once, declines a
hub's payouts once `--payout-max-unclaimed` (8) of them went unclaimed in the
last day, declines a lock whose coin would be held more than
`--payout-max-blocks` (144) blocks, and pays out no coin worth less than
`--payout-fee-share` (20) times what it and its refund pay in fees at the
rate the last one was paid at (or `--payout-min`, if larger). Each limit is a
plain decline (`declined`), never a charge: nothing is paid up front.

With `--lnd URL --lnd-macaroon FILE` (and `--lnd-cert FILE` to pin LND's
certificate), the provider also pays Lightning invoices from that LND node,
for clients' locks at any of its hubs (`POST /v1/swaps/lightning`). A client
locks the invoice's amount and the fee (`--ln-fee-base`, 2 sat, and
`--ln-fee-ppm`, 5000, routing fees included) to the provider under the
invoice's hash; the provider pays invoices up to `--ln-max` sat, and no more
than its node's channels pay now with the fee (all of them together, which
reserves and routes may cut further; nothing while the node does not
answer), as `/v1/swaps/info` says, along routes
whose timelock ends `--ln-slack` blocks (80 by default, 18 at least) before
that lock expires, and claims the lock with the preimage the payment buys.
The slack is the provider's time to learn the preimage, on Bitcoin if a
channel closes, and claim while its node or the hub is down: past the
lock's expiry the provider cannot claim it, having paid. When the invoice is
a hub's, asked for by a wallet under a hash of its own, notes at one hub pay
notes at another with no notes of the provider at the other. A payment that
fails leaves the client's lock to be refunded once expired. These locks
count like swaps against what the contracts at the source hub protect. A
provider with Lightning payments under way refuses to start without `--lnd`.
A wallet asks first, locking nothing, whether the provider would pay the
invoice for its lock at a hub (`POST /v1/swaps/lightning-quote` with
`{"from": HUB, "request": INVOICE}`, answered the lock's `amount_msat`,
the `fee_msat` in it and whether it pays `notes`, or declined as the payment itself
would be), when the provider's info names the feature `lightning-quote`:
a provider that would decline the payment is never paid a lock to.
For a direct Lightning payment, a wallet that heard the provider's terms
within the last minute can check the invoice and refresh the hub in parallel.
It can pay the quoted fee if the live price falls. A higher price or a
change to payment in notes triggers a fresh terms check before any split
or lock, within the original payment limit. The live invoice quote does
not confirm the provider's key or timelock margin: if either changes in
that minute, funds may need to wait for release or refund. There is no
automatic second lock to top up a payment already made.
A source has at most 8 quotes under way at once (a further one is
answered unavailable), as it has receipts asked and not paid.

With `--lnd` and `--lnurl-url URL`, the provider's public URL, it also
takes donations to the wallets of Licash codes over LNURL-pay (LUD-06), for
payees that need not be online. `licash-swaps lnurl --lnurl-url URL CODE`
prints a code's static LNURL, to show as a QR code: any Lightning wallet
pays it, again and again. Its info (`/v1/swaps/info`) names the URL and the
terms under `donations`, for a Licash wallet to show its own. Its pay request (`GET /v1/lnurlp/CODE`) offers
from `--donation-min` (100 sat) up to `--donation-max` (1,000,000 sat), or
what the provider holds at a hub of the code if less, and its callback
(`GET /v1/lnurlp/CODE/callback?amount=MSAT`) a held invoice of the node.
Once that invoice is paid, the provider pays the donation, less its fee
(`--donation-fee-base`, 3 sat, and `--donation-fee-ppm`, 5000), to the
code's wallet in notes at that hub, kept there for the payee to collect
for as long as the hub keeps payments, or mailed to its mailbox; then it settles the invoice. That
fee pays the hub's on the payment, what it asks to keep it included, and
the provider never pays more: a donation whose hub asks more is declined
(`give more`), and one whose hub raised its fee past it since is canceled
before it is paid, its payer refunded. The hub's fee depends on the notes
the provider spends, not on the donation; the defaults cover a default
hub's (2 sat to keep a payment) and its rate on a few thousand sat spent,
so price the fee's base and `--donation-min` for the hubs you pay at. While nothing is released
to the payee, the invoice is canceled and the payer refunded: a donation
paid too close to its HTLCs' expiry is never paid on. A payment
signed but not released 18 blocks before the HTLCs expire is settled all
the same and followed until released; one given up after that alerts the
operator. At most `--donation-max-open` invoices are open at once (100
by default), whoever asked: anyone may ask for them, of any code naming a
hub the provider holds notes at, and not pay, each holding its place for
about 11 minutes, until its invoice expires and is canceled. Past them, new
donations are refused, not those under way. An unpaid one holds none of
the provider's notes, only its place, and one source (a client's address,
or its Tor circuit over the onion service) holds at most 8 unpaid at once.
That only slows a client with many addresses or circuits, which can still
take every place for free: to keep places for paying donors, also limit
how often one client may call the callback, at a reverse proxy in front of
it. Donations, receipts and deposits canceled having engaged nothing (no
donation paid on, no receipt or deposit locked to or told paid) are
forgotten 30 days later, checked hourly, so unpaid requests do not fill
the provider's file: asked where one stands since, the provider knows
none, and a wallet asking of one that old cancels it. A provider with donations under way refuses to start without `--lnurl-url`
and `--lnd`. The provider must stay up while donations are under way: down
past an HTLC's expiry, it may have paid the payee and lose the donation.

When `--lnurl-url` is an origin with no path, over `https://` (or `http://`
for an onion service or on regtest), the provider also serves each code's
donations at a Lightning Address (LUD-16), `NAME@HOST`, and says that
domain under `donations.names` in its info. A wallet registers its code
(`POST /v1/names` with `{"code": CODE}`), answered `{"name": NAME}`: 16 hex
digits of a hash of the code, made by the provider itself, so that no one
registers a name paying another wallet. Registering again is answered the
same. A new name costs `--name-fee` sat (`LICASH_SWAPS_NAME_FEE`, 1,000 by
default, 0 for free), said as `donations.bound_name_fee_msat` in the info (a name of its own, so
that a wallet that does not bind its payment to its code reads no fee, asks
unpaid and is declined without paying): the
request carries a payment of at least that much to the provider's address
(`{"code": CODE, "payment": PAYMENT}`, as a note payment is handed over),
and is declined, nothing taken, without one. The payment's sealed note must
prove CODE its payer's (the note of a payment, proved by the code's keys and
the provider's, which only the payer's wallet makes): the hub that released
the payment knows its spend, and without that proof could ask the name of a
code of its own first and leave the payer's fee spent on it. Declined,
nothing taken, for a payment without that note or whose note proves another
code. Each payment is bound to its
name before it is taken, so the same request again (a lost answer) resumes
and registers the same name, never another. Names registered before stay
free, as does registering one again; a provider upgraded from a version
without the fee charges new names 1,000 sat unless `--name-fee 0` is set,
and older wallets that cannot pay show their LNURL instead. `GET /.well-known/lnurlp/NAME` and its `/callback` then answer as the
code's LNURL does, the metadata naming the address too (`text/identifier`).
Names are kept in the provider's database; one source registers at most 8
new ones an hour, and 100,000 in all, past which wallets show their LNURL
instead. The reverse proxy in front of it must route `/.well-known/lnurlp/`
to it; the provider logs at start which domain it serves, or why none.

With `--lnd` and `--receive`, it also takes payments over Lightning for
wallets, so that a wallet can be paid over Lightning at a hub, which runs no
gateway. Its info names the terms under `receive`.
A wallet asks (`POST /v1/swaps/receive`) for an invoice of `amount_msat` under
a hash of its own, to an address at a hub the provider swaps at (a
one-time address of the wallet's, one for each request, never the one it
reuses); the
invoice asks the amount and the provider's fee (`--receive-fee-base`, 2
sat, and `--receive-fee-ppm`, 5000, the hub's fee on the lock included),
from `--receive-min` (100 sat) to `--receive-max` (1,000,000 sat), and
`GET /v1/swaps/receive/HASH` says where it stands (`open`, `locked`,
`settled`, `canceled`; a state a wallet does not know is read as under way).
A provider whose info
names the feature `receive-exact` also takes `asks_msat`, what the invoice
asks to the millisatoshi, at least the amount and its fee, the rest its own, and
`description_hash`, the hash of a description given elsewhere that the
invoice commits to instead of a memo: as LNURL-pay wants, for a bridge's
Lightning Addresses. Once the invoice is paid,
the provider locks the amount to the wallet under that hash, for at most 15
blocks; the wallet claims it with the preimage, which the hub shows the
provider, who settles. Unclaimed, the lock is refunded once expired and the
payment fails back to its payer. Nothing is trusted to the provider, and it
cannot tell which receipts go to one wallet: the address it is given is
used once, derived from the wallet's seed and a number it stores (a wallet
restored from an older backup may take a number again, and so reuse an
address, at no risk to its funds). The lock expires early
enough for the provider to force the preimage out on Bitcoin, should the
hub keep it, and settle 18 blocks before the HTLCs expire: the invoice's
final CLTV delta is the hub's lead (the hub's depth and reaction, the refund
request's confirmation, the span the hub's disclosure counts within, a block
to read the preimage, the provider's margin, one and the alert's grace of 2
blocks), 18 blocks, 15 for the wallet to claim and 3 of slack, about 238 blocks on a hub with a day's
window, depth 3 and reaction 6. A lock that expired, neither paid nor
refunded, alerts the operator and never cancels the invoice. At most
`--receive-max-open` receipts are under way at once (1,000 by default), and
one source holds at most 24 of them unpaid at once (8 for donations). An unpaid
receipt holds none of the provider's notes, only its place: a receipt is
asked only if the provider holds its amount at the hub then, and once
paid, its amount is set aside from what the provider swaps there, if it
still holds it; if not, the invoice is canceled and the payer refunded.
A provider with receipts under way refuses to start without
`--receive` and `--lnd`. Receipts are kept in tables of their own, made in
the provider's file when first taken: an existing provider's file is
otherwise as it was.

A client may ask the provider to pay one of its own receipts' invoices, a
Licash user paying another over Lightning without knowing it. Paying it
over Lightning would route a payment out of the node and back to it: LND
pays such a circular route (the provider's payments allow self payment),
but only through a channel peer that allows it too
(`allow-circular-route=true` in its LND), so a node of one channel needs
its peer's help. A provider trusting the receipt's hub (`--trust-hub`) pays
it in notes instead: the client's lock pays the receipt, no Lightning hop,
and none of its channels' liquidity. Asked to pay the invoice, it records the
payment, sets the receipt's amount aside, cancels the invoice so that no
HTLC pays it any more, and locks the amount to the receipt's wallet the
lead (47 blocks by default) before the client's lock expires; the wallet's
claim shows the preimage, which claims the client's lock. The client's lock
must leave room for that lead and the wallet's 15 blocks to claim, which
any lock paying the invoice's final CLTV delta does. The provider's fee is
its Lightning fee, as for any invoice. An HTLC that paid the invoice first
keeps it: the payment in notes fails, the client's lock is refunded once
expired. A receipt not locked or not claimed this way is canceled, the
client's lock refunded; nothing is lost, as the invoice is never settled.
Its info names its receipts' node under `lightning.notes`, with the fee (`base_msat` and `ppm`) and
the blocks above the tip a lock paying it in notes outlives at least (the
longest lead at a hub it trusts and the wallet's 15 blocks to claim: 62 by
default) and the hubs it trusts: a wallet locks for those blocks and 3,
about half a day, instead of a route's, and pays such an invoice of any
amount, whatever the provider's channels pay. A wallet asking for an invoice
takes the cheapest provider paying its own invoices at the wallet's hub in
notes, if it costs at most 1% of the amount and 100 sat more than the
cheapest of all, and the cheapest of all otherwise. A wallet paying an
invoice orders a provider that failed to pay one, locking nothing, after
the others for an hour.
The receipts of a hub not trusted are declined: their lock to the wallet
would have to expire the span the hub's disclosure counts within and more
before the client's, which no hub admits; a client pays them through another provider. A hub error
locking to the wallet is retried while the wallet would still have time to
claim, and a held receipt is followed to its preimage even while the node
is down. Every step is recorded before the next, and
taken on again after a restart. The payments in notes are kept in a table
of their own, made in the provider's file when first taken. An older
provider would not know them, and could lose what it locked for them:
before running one, drop `--trust-hub`, which takes no more, and wait for
those under way to be settled or canceled (each logged as `receipt paid
in notes` or `receipt canceled`; `status` counts those left under `in
notes`).

A provider may also pay in notes the receipts of another provider, its
peer, at a hub the client holds nothing at: the client locks at its own
hub to the provider, which pays the invoice as the peer's client, locking
from its notes at a hub both swap at and it trusts (`--trust-hub`). The
peer pays its receipt in notes, and the payee's claim shows the preimage,
which claims the provider's lock, then the client's. No Lightning payment
is made, by either node. Its info names the peer's receipts' node under
`lightning.notes`, with no hubs, the fee covering the peer's, its own
Lightning fee and the hub's lock fee (on its largest note there too, as
the hub charges on all the notes a lock spends, change included), and
the blocks the peer's entry
names, the wallet's 3, the provider's lead at that hub and 3 more (115
with both providers' defaults: the peer's entry names 62). Asked to quote or pay such an invoice, it asks the peer
first (for a quote, 10 seconds at most, a peer not answering declining); a
peer that declines locks nothing at the provider, and the client locks
nothing either. At most 4 quotes are asked of peers at once: while all are
taken, a quote is made as if no peer paid the invoice, without waiting.
Only invoices the peer pays to its own payees are
paid this way, never through a third provider. The provider records the
payment, then locks to the peer; a payment with nothing locked to the peer
is failed at once, never paid over Lightning, and the client's lock is
refunded once expired. A payment whose lock the peer did not claim fails
once that lock is refunded. Peers are those of `--chain-via URL` (repeated,
or comma separated in `LICASH_SWAPS_CHAIN_VIA`) and, unless
`--chain-named-only`, the providers announced on the relays of
`--nostr-relay` that answer as the key that announced them; each is asked
what it pays every 5 minutes (again after 30 seconds, then twice as long
each time, while one does not answer), and at most 2 nodes of each are
paid through. The announced are those announced and unexpired at each
round, at most 64: those that answered rightly before first, then the
newest; one no longer announced is not paid through. A peer's answer about
itself is read up to 128 KiB (the same limit the wallet reads any
provider's terms to); one of more is no answer, so the peer is not paid
through. A peer's terms are held by the provider's chain routing only, not
in its wallet's kept terms.
A peer's node is taken on its word, unproved: a peer naming a node not its
own has the provider pay that node's invoices through it, which it cannot
pay, so the client's lock and the provider's to the peer are refunded once
expired (about a day for the client's), nothing lost but the hubs' fees and
the time. An operator wary of that keeps to `--chain-named-only`. The payments through peers are kept in a
table of their own, recorded under the payee's node: an older provider
alerts of them as started by another node and pays none over Lightning, but
does not follow them either. Before running one, drop `--chain-via` and set
`--chain-named-only`, which pays through no peer any more, and wait for those under way to be settled (each logged as
`invoice paid through a peer`) or failed, until `status` shows none under
`in notes` (`in_notes` in `status --json`).

With `--deposits` (and `--chain`), it also takes deposits on Bitcoin for
wallets, paid on in notes: hubs take no deposits, so coins become notes
through providers. Its info names
the terms under `deposits`. A wallet asks (`POST /v1/swaps/deposit`) for a
deposit locking `amount` to a one-time address of the wallet's at a hub the
provider swaps at,
under a hash of its own and its refund key; the provider answers the
address of an HTLC claimed with its own key and the wallet's preimage, or
refunded to the wallet after a timeout, and the exact amount to pay: the
amount, its fee (`--deposit-fee-base`, 0 sat, and `--deposit-fee-ppm`,
5000) and `--deposit-miner` (500 sat) for the miners of its claim, from
`--deposit-min` (1,000 sat) to `--deposit-max` (1,000,000 sat), and never
more than it holds at that hub then. The coin must confirm within
`--deposit-window` blocks (12) of the request. The provider does not watch
the chain for it: the wallet finds its own payment and tells the provider
(`POST /v1/swaps/deposit/HASH`) once it is `--deposit-depth` blocks deep
(3); the provider checks that block, then locks its notes to the wallet
under the wallet's hash. The wallet claims them with the preimage, which
the hub shows the provider, who claims the coin within `--deposit-sweep`
blocks (24). A coin a reorganization takes out of the chain, so that its
claim is refused, is alerted once; nothing else changes, as it may be mined
again. The timeout leaves room for the hub's response window, the
wallet's claim, the provider's lead and its sweep; deposits at hubs that
would need more than `--deposit-timeout` blocks (1,008) are declined. A
coin paid wrong, late or never locked is the wallet's to refund after the
timeout. At most `--deposit-max-open` deposits are under way at once (100),
and a provider with deposits under way refuses to start without
`--deposits`. Deposits are kept in tables of their own, made in the
provider's file when first taken. A provider restocks at a hub by opening a
contract there funded by its own coins (`licash-wallet contract open`),
whose part comes back to it as notes: by hand, or by the keeper below with
`--restock-below`.

A hub could withhold the notes it holds of the provider's: a recovery
contract at the hub (`licash-wallet contract open`) recovers them, up to
its cap, from its collateral. By default `run` takes in at each hub only
what the live contracts there protect, declining each swap or payout that
would bring what it holds and is owed there past that, and keeps them on
the chain of `--chain`, a round a minute:

- `--contract-successor-days` (14) before a contract's safe deadline, a
  successor is opened at the hub, from the wallet's coins on Bitcoin, for
  at most `--contract-max-price` sat or a quarter more than the contract
  cost (as much more again as it is larger); it counts in its stead while
  it opens. Its cap follows what the provider holds there: twice the
  contract's while that is three quarters of what is protected or more,
  half while under a quarter, within the hub's range (which a hub narrows
  to what its wallet funds) and what the largest free coin pays for.
- Where the provider holds nine tenths of what its contracts at a hub
  protect, none being opened or replaced, one more is opened there for at
  most `--contract-max-price` sat, the hub lending as much as they protect,
  or as much as it lends if that is a quarter of it at least. Only what the
  hub lends makes room: a contract the provider funds adds as many notes as
  it protects. It is paid with the provider's smallest coin that pays for
  it, funding no more than the hub lends; a hub lending less is alerted,
  and nothing more is taken in there.
- With `--restock-below SAT` (and `--contract-max-price`), where the
  provider can lock less than SAT at a hub its contracts protect notes at,
  none being opened, grown or replaced there, one more is opened that it
  funds of its smallest coin that pays for one: its part comes back as
  notes to lock. A coin is never taken for either if the provider's other
  free coins would hold less than `--keep-on-chain` sat (100,000), what its
  payouts pay out of; a coin of a deposit too small for a contract waits
  for a larger one. Neither restocks nor grows by default.
- Its safe deadline comes a day before its claim would have to confirm,
  keeping `--contract-exit-days` (14), the exit margin, for a forced close
  to play out in. There it is
  forced closed, whatever its hub says, if the other contracts at the hub
  cannot recover every note held there.
- A failed replacement is retried after growing waits. Meanwhile nothing
  more is taken in there, and with `--drain-via URL` what the hub holds
  beyond what is protected is paid out through the provider at URL to the
  provider's own address on Bitcoin.

The first contract at each hub is the operator's to open, with
`licash-wallet --wallet <data>/wallet.sqlite contract open HUB --chain URL`:
until one is, the provider takes none of that hub's notes in. With
`--contract-open-cap SAT` (and `--contract-max-price`), the keeper opens it
itself, of up to SAT protected, from the provider's coins on Bitcoin, and
again at a hub where all its contracts ended; a failure is retried after
growing waits, and alerted. Alerts name
the hubs without contracts, notes beyond what is protected, recoveries
whose collateral was lost, hubs silent for
an hour, and fees raised beyond what the contracts agreed to
(`hub fees`), and rounds of the keeper failing (its node or the
contracts' files unreadable), which force no close while they fail: after
three in a row, the provider takes nothing more in at any hub until one
succeeds. Contracts open on regtest, under the mock authority, and
on signet and Mutinynet only for now: on other networks, or without `--chain`, `run` refuses
to start unless `--no-contracts` runs it unprotected, which is reckless. A
provider upgraded to this version takes nothing more in at a hub until a
contract there is live; what it holds stays, and its payouts go on. The
contracts and the payouts spend the same coins on Bitcoin, which the
operator's `licash-wallet` should leave alone while the provider runs.

A hub that refuses the provider's lock voids it when asked, and the provider
then gives the swap, receipt or deposit up. One that refuses it and does not
void it may have admitted it all the same, and could pay it later without a
word: the provider keeps what is to pay it (it releases no lock of the
client's and cancels no invoice), goes on asking the hub, claims once the hub
shows the lock paid, and alerts as of a lock neither paid nor refunded. It
gives up 6 blocks after what is to pay it expired, or, of an invoice, once its
node no longer holds the payment. What an earlier version gave up already
stays so.

The client reveals its preimage to the destination hub, which issues the
provider's lock there and could keep the preimage from it. The provider
would then learn it only from a refund request of its lock on Bitcoin,
which the hub voids only by disclosing the preimage in time: within its
response window and, from graph 17 on, the publication window after its
response, past which a disclosure counts for nothing. Before graph 17 a
contested hub could disclose until its assertion's deadline, so the span
is the response, contest and assert windows. So its lock expires earlier
than the client's by that span, as the signed terms of the contracts
protecting its notes at that hub set it (the longest of them; the response window the hub says
its contracts have under `--no-contracts`), `--confirm` (the blocks to get
the request confirmed, 33 by default, counted from the alert, which comes
once the lock expired at depth and the hub's reaction passed and the hub
had 2 blocks more to refund, as it does on its own tick after the block, so
a hub's depth and reaction lengthen the lead, never shorten the operator's
time), the hub's depth and reaction, the 2 blocks, and `--margin`, and
`/v1/swaps/info` gives that margin for each hub. With no live contract at
a hub, it locks nothing there unless it trusts that hub. A swap is
declined unless the source hub admits a lock that late, which takes a
source hub with a longer window than the destination's: between hubs of
equal windows, the provider swaps nothing. It makes no refund request
itself: a high-priority alert names the provider's lock left neither paid
nor refunded after it expired, the height after which the request is owed
and the height it must confirm by, `--confirm` blocks after the alert. The
alert comes 2 blocks after the hub's refund is due (the hub refunds on its
own tick after the block), unless that leaves fewer than `--confirm`
blocks: then sooner, though never before the lock expired at depth. Where no
request confirmed after that height could bring the preimage out in time, as
of most locks at a hub the provider trusts, the alert comes 2 blocks after
the lock expired at depth and asks for no request: it says that none can
force the preimage out in time, and to ask the hub's operator for the refund
or the preimage. It fires on the highest height any hub the provider's wallet knows (or its
own node) reports, not the suspect hub's alone, and no later than the last
height leaving `--confirm` blocks before the client's lock (the soonest to
expire, of a swap paid by several) needs the preimage, whatever the hub
announces after the lock: the alert counts the depth signed into the lock, and the provider locks at most at the depth the hub last told it, the one its lead counts (a hub asking a deeper one when the lock is made gets none: the swap fails, the receipt's invoice is canceled or the deposit's coin is left to its payer, with nothing locked or sent to the hub). Swaps, receipts and deposits under way keep the
expiries they were made with, and their alert comes no later than before.

A usual wallet allows a provider's lock to expire what the hub swapped to
forces before its own (that hub's depth, reaction and window) and 72
blocks more, a week at most: 225 blocks at a hub of the usual terms, where
a provider of the defaults needs 202, or 208 under contracts (whose span
adds the publication window). The provider's own part, `--confirm`,
`--margin` and four blocks, is 49 by default. Should it take more than
those 72 blocks with the span its contracts add, usual wallets refuse its
swaps to that hub: the operator is alerted, once per hub until it fits
again.

An operator running a hub may trust it not to keep a preimage from its own
provider: `--trust-hub URL=SAT` (repeated, or comma separated in
`LICASH_SWAPS_TRUST_HUB`) has the provider lock there, for swaps, receipts
and deposits, only `--confirm`, `--margin` and two blocks (47 by default)
before the client's lock expires, without the hub's window, and take in up
to SAT of that hub's notes with no contract there, besides what contracts
protect (none are alerted of as missing while SAT is above zero). Swaps,
receipts and deposits then fit between hubs of a day's window: a receipt's
invoice asks a final CLTV delta of about 83 blocks there instead of 238.
The trust is the operator's alone: a hub that keeps a preimage anyway, or
stops answering past the lead, keeps what the provider locked there, and
no contract recovers what it holds there beyond what contracts protect.
Clients are as safe as with any provider; they may read the trust from the
short margin `/v1/swaps/info` gives for that hub. Nothing of it is kept:
dropped, swaps under way keep their expiries, and new ones take the full
lead again.

The operator of a hub funds its own provider there with no contract and no
payment in: `licash-hub mint --to ADDRESS --sat N` (the provider's address,
as `licash-swaps init` printed it) has the hub mint the notes, up to what it
lent its contracts (see [the hub's reference](hub.md)), and prints the
`licash-wallet lock claim` the provider's wallet takes them with, the
provider stopped or beside it. Such notes are held on trust as any beyond
what contracts protect, so `--trust-hub` covers them.

For each hub, `/v1/swaps/info` gives `takes_msat`, the most of that hub's
notes it still takes in (its limit there less what it holds and is owed);
absent means no limit, never zero.

For each hub, `/v1/swaps/info` relays the keysets its wallet keeps of that
hub, with the hub's proof of identity signing them (`pinned`). A wallet
compares them with those it keeps: a provider keeping other keysets of a
hub than the wallet, signed by the hub, is evidence that the hub shows
different parties different keysets, which might tell its users apart. The
wallet keeps both lists as a dispute and no longer receives at that hub.
Other keysets without the hub's proof are only the provider's word: the
wallet refuses that provider for that swap and keeps nothing. A provider
of an older release names none, which proves nothing either way.

With `--nostr-relay URL --announce-url URL`, the provider announces itself on
Nostr relays for wallets to discover, under the key `/v1/swaps/info` names.
Outside regtest, an announced URL is `https://`, or `http://` of an onion
service, as for the hub; wallets skip any other.
With `--tor`, it reaches hubs and relays, onion services included, through a
Tor client of its own, which keeps its state in `<data>/tor`; `--proxy
socks5h://...` goes through a Tor daemon instead. With `--onion`, it also
serves its API as an onion service, announced like `--announce-url`'s; back
up `<data>/tor/state` to keep the address. Under load, the service asks its
clients for a proof of work (Tor's onion service defense) unless
`--onion-pow false`.

Its API answers wallets in a web page of any origin as the hub's does (see
`docs/hub.md`): `Access-Control-Allow-Origin: *`, no credentials, a
preflight of a JSON POST answered before its limits.

Sources are counted as the hub counts them (see its `--trusted-proxy` in
`docs/hub.md`): an onion service's circuit, or else a client's IP address.
Behind a reverse proxy, name it with `--trusted-proxy`
(`LICASH_SWAPS_TRUSTED_PROXY`), an address or a CIDR block, repeated or
comma separated, and firewall `--listen` so only the proxy reaches it: the
provider then reads the client from `X-Forwarded-For`, and refuses a
receipt or donation whose header from that proxy does not parse. Without
it, every client behind the proxy is one source. At most 256 requests are
served at once, `/health` aside, each once its body has arrived (up to
1,024 arriving at once), and a body still arriving 60 seconds after its
head is refused.

Notification targets are Apprise URLs, as for the hub; `test-notify` checks
them. `--notify-kinds` picks the kinds of event: by default all but swaps
accepted (`accepted`), still under way. Each notification lists the swap's
route and figures, ids cut to 12 characters. A swap done shows its income
(what the client's lock paid beyond the amount), its costs (the fee its
lock at the destination hub paid) and its profit, with their rates as a
percentage of the amount; the wallet's refreshing of its notes is not counted against any one swap.
A payout shows what it charged instead, the miner fee it pays included,
since miner fees go unrecorded. A refunded swap is one whose client never
claimed the provider's lock, which cost its refund fee; a lost one, at high
priority, one the client was paid for but whose lock the provider did not
claim in return. Swaps and payouts under way resume when a stopped
provider starts again.

```sh
docker build -f apps/swaps/Dockerfile -t licash-swaps .
docker run --rm -v licash-swaps:/data licash-swaps init --network signet
docker run --rm -v licash-swaps:/data --entrypoint licash-wallet licash-swaps hub add https://hub-a.example
docker run --rm -v licash-swaps:/data --entrypoint licash-wallet licash-swaps contract open https://hub-a.example --chain URL
docker run -d -p 8340:8340 -v licash-swaps:/data licash-swaps run --chain URL
```
