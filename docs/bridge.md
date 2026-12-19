# NWC bridge reference

`licash-bridge` serves Nostr Wallet Connect (NIP-47) for apps out of
accounts it keeps, over a Licash wallet of its own at one hub: it pays
invoices and is paid over Lightning through a swap provider, as hubs run
no Lightning gateway.
Optionally it gives its accounts Lightning Addresses, with zaps. It is
custodial: the bridge holds what its accounts hold. Anyone can run one,
for themselves or as a provider for others, and a wallet can use several.
`licash-bridge --help` lists the commands, flags and environment variables.

## Run it

Use the image `ghcr.io/lichenbtc-org/licash-bridge`, or build it with
`cargo build --release --manifest-path apps/Cargo.toml -p licash-bridge`.

```sh
licash-bridge --data ./bridge init --network signet --hub https://hub.example
# prints the pairing code its owner registers with
licash-bridge --data ./bridge run --listen 0.0.0.0:8090 \
  --via https://swaps.example --public-url https://bridge.example \
  --relay wss://relay.example --name "my bridge" --max-payment 50000
licash-bridge --data ./bridge status
licash-bridge --data ./bridge pairing --renew  # hand the account to a new wallet
```

`run --public-url URL` (or `LICASH_BRIDGE_PUBLIC_URL`, comma separated) is
required: the URL wallets reach the bridge at, `https://domain`. Give it
once for each way the bridge is reached, such as its onion address too
(`--public-url https://bridge.example --public-url http://xyz.onion`); the
bridge refuses to start without one. A wallet signs each request for the
URL it reached the bridge at (lowercase scheme and host, no trailing
slash), and the bridge answers a signed request only if it is addressed to
one of its public URLs, as a request refused as `a request for another
bridge`. Put the bridge's public URLs exactly as wallets add it. The first
is where its Lightning Addresses are served and what `--announce` names
first; all are announced.

Security note: the key a wallet signs with at a bridge comes from its seed
and the bridge's Nostr key, which a bridge's info names for anyone to copy.
Without the address signed into each request, a malicious bridge serving
another bridge's info would get requests signed that it could replay at
that bridge within five minutes (a registration with its pairing code, the
connection of an app, or a payment). With it, a request signed for one URL
is of no use at any other.

`run --via URL` (or `LICASH_BRIDGE_VIA`, required) names the swap
provider ([swaps.md](swaps.md)) to pay and be paid through: it pays the bridge's invoices for a lock of
their amount and its fee, and makes its invoices, locking what they are
paid to the bridge at the hub. The provider is trusted for its fees and
sees each payment's amount, and links the bridge's receipts. Its terms
are asked again each round: its fee on receiving is what the bridge's info
names, and its limits are the Lightning Addresses'. While it holds too
little at the hub to pay the bridge, its terms are still named, with
nothing to be paid at once. Invoices ask to the millisatoshi: a top-up or
a Lightning Address payment of a part of a sat is credited exactly, paid
in notes of under a sat. The provider must
name the feature `receive-exact` for the bridge to be paid through it.

Back up `<data>/wallet.sqlite`: it holds the bridge's wallet and its
accounts, connections, payments and invoices in one SQLite database.
`status` shows the accounts, what they are owed, what the wallet holds,
and whether it is short or frozen.

It serves at most 1,024 connections and 256 requests at once, its
Lightning Addresses' included, and 8 deposits besides, answering more as
unavailable at once. A request is served once its body has arrived: up to
four times as many may be arriving at once, their bodies no larger in all
than as many served would hold. It lets go of a client whose request head
takes longer than 30 seconds, and refuses a request whose body is still
arriving 60 seconds after its head.

Wallets and connected apps running in a web page reach the bridge from
another origin, so its API, deposits and Lightning Addresses answer any
origin as the hub's do (see `docs/hub.md`): `Access-Control-Allow-Origin:
*`, refusals included, no credentials, a preflight of a JSON POST answered
before the limits above. Each request carries its signature in its body, and
the bridge authorizes none by a cookie, a header or an address (the caller's
address is only passed on to its hub, to be counted there). A reverse proxy in
front of the bridge must pass these headers on and add none of its own.

### Owner and open bridges

By default the bridge keeps one account, its owner's: the wallet that
registers with the pairing code `init` printed (`licash-wallet bridge add
URL --pairing CODE`, or the Android app). `pairing --renew` makes a new
code that hands the same account to whoever registers next, such as the
owner's restored or new wallet. From then on the key before changes nothing
of the account, even by a request it made before (a withdrawal whose fee is
being quoted, say). The account's NWC connections are handed over with it,
and still pay: its new owner sees them, and revokes those it does not want.

With `--open` anyone registers an account with their wallet's key: a
provider's bridge. Limits bound it:

- `--max-balance` sat any account holds, counting its invoices still open
  or being made, and its payments under way, which may come back to it; a
  deposit in notes counts what its payment pays, not what was asked, and
  past it is refused untaken, to be handed over again once there is room;
- `--max-payment` sat any one payment pays;
- `--max-accounts` accounts in all (10,000 by default: each is kept for
  good, with up to 256 connections, so an open bridge is always bounded;
  one holding more already keeps them, and registers no more);
- `--registrations-per-hour` new accounts in any hour (60 by default).

Each management request is signed by the account's key and answered once.
The bridge remembers the recent signatures of keys that hold an account,
256 per key, with room for all of every account it may hold (those it
holds, or `--max-accounts`), and refuses more of a key as unavailable
until older ones expire (10 minutes), rather than forgetting any early:
however many accounts others register, an account's requests are
answered. The bridge records a digest of each signed request before
acting on it, keeping it through the last second the signature is valid,
even across restarts. A client whose request was interrupted must sign
again. A key without
an account is refused whatever it asks except registering, and a refused
registration may be asked again, so the bridge does not remember what such
a key signs and strangers cannot fill its places.

On the first upgrade from bridge records of version 2 or 3 to version 4,
the bridge cannot know which requests the previous version answered.
It refuses management requests ("bridge upgraded") and leaves unanswered,
silently, NWC requests of live connections, dated through five minutes
after the upgrade, including that last second. Clients with accurate
clocks can sign again after those five minutes. Restarting does not
extend or clear this cutoff. New bridges have no such pause. Older
releases cannot open the upgraded records.

### Lightning Addresses and zaps

At its first `--public-url https://domain`, the bridge serves LNURL-pay at
`/.well-known/lnurlp/NAME` for each account that picked a name
(`licash-wallet bridge address NAME`), so payers reach it at `NAME@domain`.
The bridge signs zap receipts with its own key, so an address takes zaps
only for the Nostr public key its owner set for the account
(`licash-wallet bridge zap-key NPUB`, `--clear` to remove it, or "Zap
key" on the bridge's page in the Android, desktop and web apps; a signed
request to `/v1/bridge/zap-key`): without one, it does not offer zaps
(`allowsNostr` and `nostrPubkey` are absent) and refuses a zap request,
and with one, it refuses a request whose single `p` tag names another key
before making an invoice. A receipt is published only while the account's
key is still the request's `p`. Accounts of an earlier release have none, so their addresses
take plain payments alone until the owner sets one.
It accepts NIP-57 zap requests made within the last 10 minutes (and not
more than a minute ahead of its clock), naming no other address's `lnurl`
if they name one, and takes each request once: the same one again, for the
same amount, gets its invoice back while unpaid, and is refused otherwise;
asked again while its invoice is being made, it is refused: ask again later.
It publishes the zap receipt on the
requested relays once paid: up to 8 of them, and only `wss://` relays at a
public address or public domain. It drops loopback, private, link-local,
unique-local and unspecified addresses, `localhost`, single-label names,
`.local`, `.internal` and `.onion`, so a payer cannot point it at a
service on its own network. If no requested relay is left, it uses its
own `--relay`s. With `--proxy` (such as Tor's), it publishes zap receipts
through it, so the payer's relays learn nothing of the bridge's address,
and the proxy resolves their names. Without it, it does not resolve
domains, so a public name that points at a private address can still be
reached, over TLS to that name; firewall the bridge's egress if that
matters. The provider's fee on receiving comes out of what the account is paid.

Anyone may ask an address for invoices, so each address has at most 64
unpaid and unexpired at once (its top-ups included). Past that it refuses
until some are paid or expire, so a flood fills that address alone. The
hub takes at most 8 unpaid receipts from one source, and the bridge is one
source unless the hub trusts it as a proxy. The bridge asks for each
address's invoices as a proxy of its caller would: it names the caller in
`X-Forwarded-For`, after whatever the caller's own proxy forwarded. Run the
hub with `--trusted-proxy <the bridge's address>` (and that of any proxy
in front of the bridge, which must replace rather than append to its
clients' `X-Forwarded-For`, as [docs/hub.md](hub.md) says of Traefik), so
that each caller counts apart. Otherwise every caller shares the bridge's
8. NWC invoices are asked for no caller, and count as the bridge's own.

### Announcing

An open bridge announces its public URLs on its relays with
`--announce` (role `bridge`, tag `licash-bridge`), naming the key its info
names. `licash-wallet discover --bridges` lists the open bridges announced
there that answer as the key that announced them, those at hubs the wallet
trusts first; the apps' "Get a Lightning account" under "Connected apps"
reads the same list for the wallet's own choice (below), leaving out those
reached over plain HTTP across a network.
Announce on relays wallets look on: those its hub names, or well-known
public ones.

### How a wallet chooses a bridge

A wallet's key at a bridge derives from its seed and the bridge's Nostr
key, so the same seed finds the same account at the same bridge again.
`licash-wallet bridge adopt` (and `adopt_bridge` in the app core) has the
wallet choose a bridge itself, once, on its owner's say:

1. A wallet that keeps a bridge keeps it: it asks nothing and the bridge
   found are not looked at. A bridge kept is never replaced or moved
   automatically; the owner removes it (`bridge remove`, the account stays
   at the bridge) to choose again.
2. Otherwise, of the first 8 bridges found announced (those at hubs the
   wallet trusts come first, which discovery sorts), the wallet asks each
   that is open, on its network and not reached over plain HTTP across a
   network whether it already has an account there: a signed, read-only
   `account` request, which a bridge answers with the account, or refuses
   with a `declined` problem for a key it has none of, making none. The
   first with an account, whatever it holds, is adopted again by
   registering, which is idempotent for a key with an account. This is a
   restore: no other bridge takes the place of the one holding the
   account.
3. Otherwise the best of those: at a hub the wallet trusts, then the
   lowest `receive_fee` on 10,000 sat as its info says, ties at random.
   The wallet registers there; if the bridge refuses (full, say), the next.

The choice is deterministic but for ties, and not a random sample of the
market: a bridge holds the owner's sats for good, and trying several to
see which works would only reward one that has not failed yet. A bridge asked while down
is not known to hold an account; one such restored is added by its URL
(`bridge add`), as is a bridge for its owner alone, with `--pairing`.

## Accounts and apps

Amounts are kept in msat. A wallet tops its account up by paying an
invoice of the bridge from any of its hubs, by hand or by rules (below a
balance, up to another, at most so much a day), and withdraws by having
the bridge pay an invoice of its own.

The account answer says the most a payout in notes pays now, its fee on
top (`withdrawable`, in msat), so that an account can be withdrawn whole
exactly. When the balance is no more than the least fee a payout costs at
the bridge's hub, so that none can pay any of it, and at most 10 sat, the
answer also offers it (`dust`) to donate to the bridge's operator: one
request (`/v1/bridge/dust-donation`) gives the whole balance, once under
an id the owner picks, and the account is debited at once with no fee, the
donation listed in its activity (`dust_donation`). It is refused unless
the amount is the `dust` the account shows, and while the bridge is
frozen.

Each app gets a connection: a `nostr+walletconnect://` URI shown once, with
its own key, the methods it may use (paying, receiving, or both), the most
one payment may be and a budget per day, week, month, year or in all. A
connection that may pay and is made without a budget gets 10,000 sat a
week (the bridge applies it, so any client is covered; the wallet's
`bridge connect` and apps offer it as the default); its owner may set
another, a large one included. One that only receives has none. Existing
connections keep what they have. The bridge answers `pay_invoice`, `make_invoice`, `lookup_invoice`,
`list_transactions`, `get_balance` and `get_info`, encrypted with NIP-44
or NIP-04 as the request was, and publishes its info event hourly. A
connection reads only its own activity: `lookup_invoice` and
`list_transactions` return the payments and invoices that connection
made, their proofs included, and never the owner's or another
connection's; a `pay_invoice` of an invoice the owner or another
connection paid, or is paying, is refused rather than answered with its
proof. `get_balance` is what the connection may still spend, the
lower of the account's balance and its budget's left; one that only
receives is refused it and is not offered it. A
payment reserves its amount and the most fee first; what it did not spend
returns once settled. A failed payment may still cost a fee (its lock's
refund): paid again, its connection's budget counts each attempt's cost.
Revoking a connection ends it for good. An account
makes at most 256 connections, revoked ones counted, as each is kept,
and has at most 256 invoices pending at once, 64 of its Lightning
address's (or top-ups) unpaid, counting those being made; one its
provider failed to make is forgotten, never handed out. An invoice's
description is at most 1,024 bytes, and one that expired unpaid is
forgotten 30 days later; paid ones are kept.

The bridge answers a request at most 5 minutes behind or ahead of its own
clock, and each request of a live connection once: it remembers what it
answered for those 5 minutes, up to 1,024 requests of one account's
connections and 65,536 in all, and answers none of that account's, or
none at all, past that until older ones age out, rather than forgetting
one that could be replayed. One account flooding the bridge thus stops
only its own; on an open bridge, 64 accounts flooding together still fill
it, which `--max-accounts` and `--registrations-per-hour` bound. Requests of no live connection are answered with an error and
not remembered. It answers 64 requests of live connections at once, at
most 8 of one account's, and apart 8 of no live connection's: past them,
a request is not answered. One account's slow payments thus hold at most
8 places; on an open bridge, 8 accounts together still hold all 64, which
`--max-accounts` and `--registrations-per-hour` bound. It records each live
connection's event ID before acting, through five minutes after the event's
timestamp, even across restarts. The relay service also ignores requests
made before it started: a
client whose clock is behind may see its first requests after a restart
go unanswered, and asks again.

A `pay_invoice` still under way once the hub was asked gives its places
back and keeps waiting apart, for at most 8 payments of one account at
once, so that it holds up no other request. It is answered with the
preimage and fees as soon as the payment settles, with `PAYMENT_FAILED` if
it fails, and with `OTHER` ("ask with lookup_invoice later") if it is still
under way after 10 minutes, or at once past those 8 waiting: an app takes
any error for a failure, so none is sent before then. `lookup_invoice`
finds the payment later. A withdrawal over HTTP waits 60 seconds.

## When the hub stops cooperating

The notes the bridge holds are at its hub. Should the hub stop
cooperating, they can go to a wallet with a recovery contract at that hub,
which claims them with its own:

1. `licash-wallet bridge export --yes` (owner bridges), or, for an open
   bridge, its operator stops `run` and runs `licash-bridge export KEY
   --out FILE` with KEY the operator wallet's key there (`licash-wallet
   bridge show` names it), then `licash-wallet bridge import FILE`.
2. The export freezes the bridge first: it pays nothing out and makes no
   new invoice or deposit address from then on (it still shows balances
   and credits the invoices it made and the payments in notes sent to
   it), and refuses to export only while a payment is
   being sent, before its lock is made. Each note is sealed to the
   wallet's key with its hold key; the export holds no seed.
3. A payment stuck on the hub, its lock made but never settled, is
   exported too: the lock's signed body, its certificate if the hub
   certified it, and the openings and hold keys of its refund to the
   bridge. An export with such locks is of a newer format (4) than one of
   notes alone (3): a wallet too old to read it refuses it whole, never
   importing part of it. Payments into the bridge still under way are not
   exported.
4. The wallet keeps the notes and refunds imported apart from its own:
   never in its balance, never spent. A recovery claims the notes only
   within the cap its own notes, locks and funding leave, then each
   refund whole, once its lock expired at depth on Bitcoin, if it still
   fits. A claim that would not be owed whole is made again without the
   refunds, then without the notes, which are dropped for good.
   `licash-wallet bridge imported` shows them.

Should the hub carry on after all, the wallet forgets them with
`licash-wallet bridge discard SOURCE` (refused while a recovery that is
not over, done or lost, claims some; those a finished one claimed stay,
the bridge's no longer), and the operator unfreezes the bridge with `licash-bridge unfreeze
--yes`. A note claimed by both is lost to both: unfreeze only once the
wallet discarded the import. The signed export is the owner's only: the
key that last registered with the pairing code, holding the bridge's one
account. It is refused by open bridges, by any bridge holding more than
one account, and to an account anyone registered with `--open`, even the
only one of a bridge run closed since: their notes are every account's, so
only their operator exports them. It is refused before anything is frozen.
