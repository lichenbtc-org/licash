# Observatory reference

`licash-observatory` watches the hubs and swap providers of one or more
networks and serves what it sees as a web page and a JSON API. Anyone can run one: the
page is read-only, and nothing on it can make the observatory act.
`licash-observatory run --help` lists every flag and environment variable.

```sh
licash-observatory --data ./observatory run --network signet --listen 0.0.0.0:8350
licash-observatory --data ./observatory run --network bitcoin,signet,mutinynet
```

Each network is served under its name (`/signet`, `/mutinynet`), with a
switch between them in the header; `/` leads to the first, or to the funded
one. Each has its own records and, if funded, its own wallet, in
`<data>/<network>/`; Tor's state is shared in `<data>/tor` (none through a
Tor daemon, `--proxy`). `--hub`,
`--provider` and `--relay` name one network's services, so they take one
network only.

## Finding services

Every ten minutes, the observatory reads hub and provider announcements
(Nostr kind 38338) for its network from the usual relays, or from those
given with `--relay`. `--hub URL` and `--provider URL` add services that do
not announce themselves; such a service is known by its URL.

An announced service counts as up only if its info names the key that
announced it, so a URL cannot answer for another service. A service is
still probed for seven days after its last announcement, so going away
shows as downtime rather than vanishing. Probes are kept for 90 days.

Announcing is free, and so is answering as the key that announced, so a
flood of announcements must not hide or delay the services that work.
Those that answered as themselves in the last seven days are asked of the
relays by their keys too, so newer announcements filling what a relay
answers cannot hide them. The 256 of each role first seen among them, and
those configured, are probed apart: at most 8 of them at once, and 4 of
all the others, so a flood of new services delays only its own probes.
At most 2,000 services of a role announced may be watched (seen in the
last seven days), answering or not: past that, announcements of keys not
watched in that role are passed over, with a warning in the log, while
those watched and those configured with `--hub` or `--provider` are kept
up to date. A key announcing the other role, or coming back after seven
days unseen, takes room as a new one does. An announced
service that never answered is forgotten, with its probes, seven days
after it was last seen, and any announced service 90 days after, with its
terms, making room for others. An info of more than 64 KiB is not taken
as the service's, and a service's terms are kept as they change, the
latest 16 versions of them, at most 256 KiB of them a service (its latest
always).

## Probes, and Tor

Each service's URLs are probed every `--probe-every` seconds (300 by
default), each at a random moment in the first half of the round, so no
service can tell a probe from a user. Every probe goes over Tor, on its own
circuit, so every service is measured from the same place and none sees
the observatory's address. One probe makes three timings on one connection:

- **Setup**: the Tor circuit, the stream and TLS. This is mostly Tor's,
  and is shown apart.
- **Round trip**: `GET /health`. This is the service as seen through Tor,
  and leaderboards rank by its median.
- **Work**: `GET /v1/info` (or `/v1/swaps/info`) less the round trip, which
  is the time the service took to answer.

Onion URLs are reached the same way. With `--proxy socks5h://host:port`
(`LICASH_OBSERVATORY_PROXY`), services, relays and the wallet's hubs are
reached through a Tor daemon's SOCKS port instead of the observatory's own
Tor client, which is then not started and keeps no state. Names, onion
services' included, are resolved by the daemon, and each probe gives
credentials of its own, so that the daemon takes a circuit of its own for
it as long as the port isolates streams by credentials (Tor's default,
`IsolateSOCKSAuth`). The port must be on the same machine or a private
network: what goes to an onion service crosses to it unencrypted. An
announced URL naming an address that is not public is not asked of the
proxy. Only `socks5h` is taken, never `socks5`, so no name is resolved
outside Tor.

```sh
licash-observatory --data ./observatory run --network signet --proxy socks5h://127.0.0.1:9050
```

`--direct` reaches services without
Tor, for regtest or a VPN of one's own: onion URLs are then skipped, and
services see the observatory's address. Anyone may announce a URL, so
outside regtest a direct probe connects only to public addresses, as the
host resolves: none on the observatory's own machine or network, unless
given with `--hub` or `--provider`.

## What the page shows

Each network has one page, `/<network>`, for holders, providers and hubs
alike. Its sections, in order:

- **What you can do**: a card for each way value moves, each direction
  apart: pay in Licash, move to another hub, receive and pay onchain,
  receive and pay over Lightning, receive while offline (donations), and
  protect your notes with a contract. Each says the cheapest fee for the
  amount chosen, of the services answering now, the largest move they say
  they can make now, how many offer it, and small lines of both over the
  range. An amount outside every service's limits says from or up to what
  amount the way is offered instead of a fee. *Details* lists each
  service's fee and limits, and charts them. With two hubs or more, a grid
  gives the cheapest move from each hub into each other.
- **Liquidity**: a chart over the range of what can move into hubs (the
  most providers offer to move into each), out onchain, out to Lightning,
  and what hubs lend to a contract's opening; then each hub's, with *Full* when it
  takes no opening. Liquidity is what services advertise, not a
  reservation.
- **Hubs** and **Swap providers**: a card for each, with its state, a strip
  of its probes (green all answered, amber some, red none), uptime, its fee
  for each way it offers at the amount, and the most a provider offers to
  move into each hub (its advertised limit, not what it holds).
- **Measured moves**: how the observatory's own moves went, by kind, and
  folded, its budget and its latest moves.
- **Reliability**: each service's probes, uptime and median round trip, and
  where a probe's time goes (Tor's setup, the round trip, the service's
  work).

Fees are shown for 10,000, 100,000 or 1,000,000 sat
(`?amount=10000|100000|1000000`), and charts cover 24 hours, 7 days or 30
days (`?range=24h|7d|30d`). The fees of the past are those of the terms
then, priced for the amount chosen now. A chart's gap is a time nothing
was measured: no history is made up for before the observatory kept it.
A way counts a service only while it answers.

A service answers, and is shown up, while a probe of it answered in the
last three rounds (15 minutes by default) at a URL it has now, whether its
last probe did or not: a probe lost over Tor does not take it down. It is
down once none did, and not probed lately if none was made.

**A service's page** (`/<network>/service?id=`) has its URLs, a chart of
its round trip and probes, what it offers at the amount and how its terms
went, its terms in full (Licash, Lightning, onchain, protection, its
interest and what it lends), how far its chain is behind the other hubs',
and the moves that used it. `/<network>/hubs`, `/providers` and `/moves`,
pages of before, lead to their sections.

Pages refresh every two minutes and read whole without script. The site's
one script, `/assets/app.js`, served by the observatory itself, shows what
a chart holds under the pointer; nothing is loaded from elsewhere.

Uptime is the share of probes that answered.

Terms are read part by part. A service running another version, whose info
has a part this one cannot read, shows that part as not known, and is still
counted as up.

## Moving a balance

With `--budget SAT`, the observatory also keeps a wallet,
`<data>/<network>/wallet.sqlite`, made with a seed of its own on the first
run, and moves part of it between the services of one network. With several
networks, `--funded NETWORK` says which: the others are watched, and show
no moves. This
measures what probes cannot: whether payments go through, how long they
take, and what they cost.

| Move | What it does | Share of the budget | At most every |
| --- | --- | --- | --- |
| In Licash | pays itself at a hub | 10% | 10 minutes |
| Between hubs | swaps through a provider from one hub to another | 30% | 30 minutes |
| Over Lightning | asks a provider for an invoice paying itself at a hub, then pays it through a provider from notes at a hub, both settled in notes (see below) | 30% | 30 minutes |
| Onchain | pays out of a hub through a provider to the address of a deposit a provider takes for notes at a hub, then claims the notes | 30% | 24 hours |

An onchain move is timed by its swap: from asking the provider to the
moment its coin is on the network. The blocks waited for after that, and the
deposit's claim, are not counted in its time, only in what it
costs; the page shows the swap's time and the whole apart. A move made
before this was timed, or that failed before the provider's coin, shows no
time.

Each move moves `--amount` sat (2,000 by default), and an onchain move
at least the smallest deposit its provider takes (10,000 sat by default). Onchain moves
are made only with `--chain URL`, Bitcoin Core's JSON-RPC
(`http://user:pass@host:8332`) or Esplora (`esplora+https://host/api`),
which the observatory reads directly, not over Tor, to follow its payouts
and broadcast their claims. Such a move costs the provider's and the
hub's fees and two transactions' miners, around 2,000 sat on signet: with
a budget of 10,000 sat a month, its 3,000 sat share pays for one every
twenty days or so. A kind of move whose single move costs more than its
share is never made. How often a kind of
move comes is its share of the budget over what its last moves cost: a
move costing 3 sat comes far more often than one costing 300, and none
more often than the table's limit. Each wait is drawn between half and one
and a half times that mean, so no service can tell when the next comes.
A move is made only if the 30 days before it, with its quote, stay within
its share and the whole budget, and it costs no more than its quote: a
provider asking more by the time the move is made, for a swap, a
deposit or an invoice and its payment, is refused before anything is
locked or paid out, and the move fails. The payout of an onchain move
may cost a tenth or 100 sat more than it was planned at, whichever is
more: its miners' share follows the chain's fee estimate, which moves
between the probe the move was planned from and the payout.

A move over Lightning needs no Lightning node of the observatory's. It
asks a provider taking payments over Lightning (`licash-swaps run
--receive`) for an invoice paying its wallet at a hub where that provider
pays its own invoices in notes (a hub it trusts, `lightning.notes` in its
info), then pays the invoice through that provider, or a peer paying them
in notes too ([swaps.md](swaps.md)), from notes at any hub the payer
takes locks at, the same or another. The invoice is paid by a lock of the
wallet's to the payer and a lock of the provider's to the wallet: no
Lightning payment is made, by either provider's node. So it measures the
providers' receipts and payments and the hubs' locks, not routing over
Lightning; an invoice a provider would pay over Lightning is no route. Its
quote is the receipt's fee, the payer's and the hub's on the lock, within
a swap's limits below, the lock's blocks too. The move is done once the
wallet received the invoice's notes. A provider paying no invoice in notes
leaves the kind waiting; the moves recorded before 2026-11-27, through a
hub's gateway, are shown with the others. A kind that waits shows why on
the Moves page.

A swap is quoted at a few providers at random until one agrees to its
limits: a fee of 1% and 100 sat, and a margin (how long the notes stay
locked if the provider never pays) of what the hub swapped to forces on a
provider and 72 blocks more, a week at most, as a wallet allows; on a
network of quick blocks, twelve hours of blocks if more, so that on a
network of 30 second blocks a provider asking for 482 is not refused for a
few hours of a few thousand sat. A lock paying an invoice may keep its
notes 210 blocks, or twelve hours of blocks if more.

Moves are made one at a time, and each costs what the wallet holds less
after it: fees, and anything lost. Only services answering are used (see
above), each at its URL that answered last, a source hub only if it holds
enough, and the rest at random. A move not done in time (2 minutes in Licash, 15 between hubs, 5
over Lightning, 6 hours onchain) counts as failed; the wallet takes it
on later, as it does moves under way when the observatory stops. A lock
paying an invoice that was not paid is refunded once expired, within a
swap's margin (about 70 blocks through the provider itself). An onchain
move that failed after its payout is counted at its quote, as its value
may still be on its way.

Fund the wallet at any hub the observatory watches, with the `licash-wallet`
CLI beside it, and let the observatory take the payment on:

```sh
export LICASH_WALLET=./observatory/signet/wallet.sqlite
licash-wallet receive 20000 --lightning --hub https://hub.example --via https://swaps.example   # pay it from any node
licash-wallet balance
```

The *Moves* page shows the budget, what each kind spent, when the next
comes, and every move with its route, time, quote and cost. The success
leaderboard ranks services by the share of moves through them that went
through.

The balance is unprotected, like any hub's notes without a contract:
keep it small, as a hub that stops paying loses it. Pay it out with
`licash-wallet` when the observatory stops.

## JSON API

`GET /signet/api/v1/view?range=7d&amount=10000` returns everything the
pages of a network show. Amounts are in sat. Besides each service's health
and terms:

- `offers`: each way each service offers by its latest terms, answering or
  not: its price, least and most amount, and the liquidity behind it.
- `market`: the ways for `amount` (10,000 sat if not one of the three
  shown): each with every service's quote and 48 points over the range
  (`fee`, the cheapest; `most`, the largest move; `offered`, by how many;
  none where nothing was measured); `pairs`, each hub into each other that
  some provider moves between (a pair absent has none); and `pools`, the liquidity of each kind now and over the range, in all and
  at each hub.
- `fees`: each way's fees on 10,000 sat, of the services answering.

An answer is made once while its view is shown (20 seconds), then the same
for all who ask. Announced names are read up to 64 characters.

`GET /health` answers `ok`.

## Records

`<data>/<network>/observatory.sqlite` holds the services, probes,
terms, samples of terms and moves. Its schema is versioned; an observatory refuses records
written by a later version rather than misreading them. Amounts are kept
in millisatoshis since its version 2: a file of version 1, in whole sats,
is converted once as it is opened, so an older image no longer opens it
(keep a copy from before the upgrade to roll back). A column added
later (as the swap's time of an onchain move) is nullable and added when
a file is opened, so an older image still opens the file after a rollback.
So is a table added later: `samples`, the history of fees and liquidity,
made empty on the first start of a version keeping it. Its charts begin
then; an older image leaves it be, and its rows of services forgotten
meanwhile go at the next start of a newer one.

A service's terms are sampled at most once in each 30 minutes, from a probe
that answered: its info, less what a hub says that changes each block or
is never priced (keysets, locks, proofs), with hub addresses shortened, in
the service's own format, so that a later observatory reads them as it
reads infos. A sample of more than 8 KiB is not kept.

Announcing is free, so the records are bounded in all, not only a service
at a time. A probe takes about 190 bytes on disk, and the observatory keeps
at most `--max-probes` of them (`LICASH_OBSERVATORY_MAX_PROBES`, 5,000,000
by default, about 1 GB): past it, the oldest probes of announced services
are forgotten first, those of configured services never. The default holds
the 90 days of about 190 URLs probed every 5 minutes; with more services
watched, or a smaller disk, set it to the space allowed divided by 190
bytes. Terms take at most 64 KiB a service for the latest, which is always
kept, and 64 MiB in all for the older terms of announced services, the
latest first. Samples are kept for 90 days, and at most one for every 20
probes kept (250,000 by default): past it, the oldest of announced services
go first, those of configured services never. A sample takes about 1 to 2
KB, so they add about 60 bytes on disk for each probe allowed (8 KiB at
most, about 410 bytes); 250,000 hold the 90 days of about 57 services. Under
a flood of announced services answering, the history of announced services
grows shorter; the services configured keep all theirs.

## Docker

```sh
docker build -f apps/observatory/Dockerfile -t licash-observatory .
docker run -d --name observatory -p 8350:8350 -v licash-observatory:/data \
  licash-observatory run --network signet --budget 5000
docker exec -e LICASH_WALLET=/data/signet/wallet.sqlite observatory \
  licash-wallet receive 20000 --lightning --hub https://hub.example --via https://swaps.example
```

The image listens on `0.0.0.0:8350` and keeps its records, wallet and
Tor's state in `/data`; point `licash-wallet` in it at the wallet with
`LICASH_WALLET`. To use a Tor daemon on a private Docker network instead,
add `-e LICASH_OBSERVATORY_PROXY=socks5h://tor:9050` with the daemon's
`SocksPort 0.0.0.0:9050` reachable from that network only.
