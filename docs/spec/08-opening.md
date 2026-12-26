# Opening and closing a contract

This chapter covers how a holder and a hub open a recovery contract: the quote, what the holder checks, the messages with their bytes and routes, the cut-and-choose, signing and funding the transaction `F`, and resuming or abandoning an opening that stops. It also covers the setup a holder may bring for her contract's proofs, and how the two close a contract together. Read [01-primitives.md](01-primitives.md) and [02-notes.md](02-notes.md) first, and [07-contract.md](07-contract.md) for the Base, the transaction graph and the graph ids that this chapter refers to. What Lichen defines (the garbled instances and their contents, the presignatures' construction, the one-time keys, the tapscripts) is Lichen's, at the revisions `crates/licash-contract/Cargo.toml` pins: this chapter gives the bytes Licash puts on the wire and names the Lichen item where a field's content is Lichen's. Test vectors for this chapter are in [vectors/08-opening.json](vectors/08-opening.json) and [vectors/08-opening-hub.json](vectors/08-opening-hub.json), in the format of [vectors/README.md](vectors/README.md).

## Overview

**Reference:** `crates/licash-contract/src/opening.rs` (`Holder`, `Hub`, `Phase`, `HubPhase`), `apps/contracts/src/lib.rs` (`QUOTE`, `OPEN`, `STEP`, `INSTANCE`, `FUNDED`), `docs/protocol.md` (Open)

```text
holder                                                      hub
   |-- GET quote?cap&blocks[&funded][&setup] --------------->|
   |<-- Offer (quote, bounds) -------------------------------|
   | checks the offer, picks her deposit coin,               |
   | a fresh opening id                                      |
   |-- POST open: quote, Open envelope, coin signature ----->| checks, funds nothing yet
   |<-- Terms -----------------------------------------------| (Base, hub's one-time keys)
   | checks Terms, garbles N instances                       |
   |-- POST openings/{id}: Commit -------------------------->| chooses M instances to keep,
   |<-- Choose ----------------------------------------------| funds F with its own coins
   |-- POST openings/{id}: Opened (the N-M others) --------->| checks them
   |-- POST openings/{id}/instances: Instance x M ---------->| checks each against Commit
   |<-- Offer -----------------------------------------------| (F unsigned, hub's
   |                                                         | signatures, presignatures)
   | checks Offer, signs her side of the graph,              |
   | signs her deposit into F                                |
   |-- POST openings/{id}: Consent ------------------------->|
   | (signatures, her deposit's witness)                     |
   |<-- Funded ----------------------------------------------| hub signs its inputs,
   |                                                         | broadcasts F
   |-- POST openings/{id}: Funded (courtesy) --------------->|
   | F confirms funding_depth deep: the contract is live     |
   |-- POST openings/{id}/funded: FundedAsk ---------------->| (when she funded part of it)
   |<-- FundedIssued ----------------------------------------|
```

What each side has committed at each step:

| After | Holder | Hub |
| --- | --- | --- |
| Open | Her deposit coin, named and signed for, is bound to the opening id. Nothing is spent. | Holds a place among the openings under way. Nothing is locked. |
| Terms | Nothing. | Its one-time keys and Base. |
| Commit | Commitments to N garbled instances and the dealing of her input secrets. | Nothing yet. |
| Choose | Her kept choice is pinned: she opens the others and never any other set. | Its choice of M instances, and its coins locked for `F`. |
| Offer | Nothing. | Its signatures on the graph's transactions (all but the withheld ones) and its presignatures, over an `F` whose id is fixed. |
| Consent | Her signatures on the graph and her signature on her deposit input of `F`. | Nothing yet. |
| Funded | `F` whole, with the hub's inputs signed. | `F` signed and broadcast. |

Until when each side can walk away at no cost:

- The holder, until her signature on her deposit input of `F` leaves her (inside Consent). She stores it before it leaves. From then on the hub can complete and broadcast `F`, and her only way out is to spend her deposit coin elsewhere ([Storing, resuming and abandoning](#storing-resuming-and-abandoning)).
- The hub, until it signs its inputs of `F`. It does so only on a Consent whose deposit witness it verified, and only while her deposit is unspent. An opening short of that point may be given up by the hub once it has been idle.

The transaction `F` has the same txid whether or not its inputs are signed, so every signature on a transaction that spends `F` can be exchanged before `F` is signed.

## The quote

**Reference:** `apps/contracts/src/lib.rs` (`QUOTE`, `Offer`), `apps/contracts/src/hub.rs` (`quote`, `Openings::offer_of`), `apps/contracts/src/hub/terms.rs` (`Timing::quote_for`, `Timing::bounds`, `quoted_limits`), `crates/licash-contract/src/wire.rs` (`Writer::quote`, `Reader::quote`), `crates/licash-contract/src/opening.rs` (`Quote`, `Bounds`), `crates/licash-api/src/lib.rs` (`ContractRange`, `rate`, `is_cap`)

### The request

`GET /v1/contracts/quote` takes these query parameters. The answer is the Offer's bytes with status 200.

| Parameter | Type | Required | Meaning |
| --- | --- | --- | --- |
| `cap` | decimal `u32` | yes | The notes the contract protects, in sat. |
| `blocks` | decimal `u32` | yes | Blocks the collateral stays locked: how far the close is from now. |
| `funded` | decimal `u32` | no | Sat of the cap the holder funds herself. Default 0. |
| `setup` | `hex(32)` | no | The digest of her own Groth16 setup, which the hub already holds ready (see the section Setups). |

The hub answers 400 for a missing `cap` or `blocks`, a parameter that is not a decimal `u32`, a `setup` that is not 32 bytes of hex, a `cap` or `blocks` outside the hub's range (see `ContractRange` in [04-hub-api.md](04-hub-api.md)), a `cap` that is not a cap (below), and a `funded` above `cap`. It answers 503 while it admits no new opening, lends less than $`\mathit{cap} - \mathit{funded}`$ now, or its ledger or chain is unavailable. A `setup` the hub does not hold ready is a 400 (also when the hub opens no contract under a setup of a holder's own). Errors carry a plain text reason, not a problem document ([04-hub-api.md](04-hub-api.md)); the answer to a success is raw bytes, not JSON. At most 2 quotes are answered at once (**Reference default**), the others are 503.

A cap is valid when $`2^{17} - 1 \le \mathit{cap} \le 2^{31} - 1`$ and the rest $`\mathit{cap} - (2^b - 1)`$ is 0 or at least 512, where $`b = \lfloor \log_2(\mathit{cap} + 1) \rfloor`$ (`is_cap`).

### The Offer

The Offer is $`\mathrm{Quote} \mathbin{\Vert} \mathit{lock} \mathbin{\Vert} \mathit{response\_window}`$. Integers are big-endian.

| Field | Size | Value |
| --- | --- | --- |
| `keyset` | 4 + 206 | `blob` of the note keyset's 206 bytes ([02-notes.md](02-notes.md)). |
| `cap` | 4 | `u32`, sat. |
| `id` | 4 | `u32`, the graph id ([07-contract.md](07-contract.md)). |
| `unit_sats` | 8 | `u64`. |
| `bits` | 1 | `u8`. |
| `low_bits` | 1 | `u8`. |
| `deposit_units` | 4 | `u32`, the sat the holder funds (`funded`). |
| `close_height` | 4 | `u32`. Zero in a quote. |
| `reserve_alice` | 8 | `u64`, sat. |
| `reserve_hub` | 8 | `u64`, sat. |
| `to_self_delay` | 2 | `u16`, blocks. |
| `commit_fee` | 8 | `u64`, sat. |
| `presign_fee` | 8 | `u64`, sat. |
| `dust` | 8 | `u64`, sat. |
| `delta` | 2 | `u16`, blocks. |
| `delta_prime` | 2 | `u16`, blocks. |
| `deadline_margin` | 4 | `u32`, blocks. |
| `request_height` | 4 | `u32`. Zero in a quote. |
| `response_window` | 2 | `u16`, blocks. Zero in a quote. |
| `publication_window` | 2 | `u16`, blocks. |
| `contest_window` | 2 | `u16`, blocks. |
| `assert_window` | 2 | `u16`, blocks. |
| `challenge_window` | 2 | `u16`, blocks. |
| `answer_window` | 2 | `u16`, blocks. |
| `graph_version` | 4 | `u32`, the Base's graph version (3). |
| `program` | 32 | The statement's program digest. Zero in a quote: the holder names the one she trusts. |
| `setup` | 32 | The Groth16 setup digest. Zero in a quote: the holder names hers. |
| `instances` | 2 | `u16`, N. |
| `kept` | 2 | `u16`, M. |
| `checkpoint` | 4 + L | `blob` of the checkpoint's bytes (`LICASH-CP\x02`, defined in [11-statement.md](11-statement.md)); a recent block of the hub's chain. |
| `funding_depth` | 4 | `u32`, blocks. |
| `work_depth` | 4 | `u32`, blocks. |
| `max_headers` | 4 | `u32`. |
| `max_transaction_bytes` | 4 | `u32`. |
| `max_publication_bytes` | 4 | `u32`. |
| `max_authorizations` | 4 | `u32`. |
| `max_source_inputs` | 4 | `u32`. |
| `max_rate_sat_per_kvb` | 8 | `u64`, the fee rate ceiling of `F` and of the graph's transactions, sat per 1,000 vB. |
| `opening_fee_quote` | 8 | `u64`, the hub's fee, sat. |
| `lock` | 4 | `u32`, the most blocks from the hub's tip to the close (`Bounds::lock`). |
| `bounds_response_window` | 2 | `u16`, the least response window the hub accepts (`Bounds::response_window`). |

The Quote is 422 + L bytes (the 4-byte length of the checkpoint included) and the Offer 428 + L. The release test `an_offer_and_an_opening_are_as_released` pins an Offer of 532 bytes (L = 104) and an Opening ([Open](#open)) of 597 bytes: 422 + 104 + 4 + 3 + 64 for an Open envelope of 3 bytes. A reader MUST refuse an Offer that is truncated or continues past its last field. The meaning of each field of the graph, recipe, chain, limits and fees is the Base's: [07-contract.md](07-contract.md) lists them.

The hub fills $`\mathit{lock} = \mathit{max\_headers} - 144`$ and `bounds_response_window` = its response window.

### How a hub prices a contract

The price the holder pays from her deposit coin is $`\mathit{reserve\_alice} + \mathit{opening\_fee\_quote}`$, and her coin also pays her own part, `deposit_units` sat, which comes back to her as notes ([Funded notes](#funded-notes)). The coin is spent whole: it MUST be a P2TR coin of at least $`\mathit{reserve\_alice} + \mathit{opening\_fee\_quote} + \mathit{deposit\_units}`$ sat and leave less than `dust` above that.

The hub's fee is $`\mathit{opening\_fee\_quote} = \mathit{opening} + \mathit{interest} + \mathit{interest\_funded}`$, with $`\mathrm{rate}(\mathit{ppm}, \mathit{sats}, \mathit{blocks}, \mathit{year\_blocks}) = \lfloor \mathit{ppm} \times \mathit{sats} \times \mathit{blocks} / (1{,}000{,}000 \times \mathit{year\_blocks}) \rfloor`$:

- $`\mathit{opening}`$ is the hub's fixed fee.
- $`\mathit{interest} = \mathrm{rate}(\mathit{ppm\_year}, \mathit{cap} - \mathit{funded}, \mathit{blocks}, \mathit{year\_blocks})`$.
- $`\mathit{interest\_funded} = \mathrm{rate}(\mathit{ppm\_year\_funded}, \mathit{funded}, \mathit{blocks}, \mathit{year\_blocks})`$.
- `funded` is taken as at most `cap`, and the products are computed without overflow (the rate saturates at $`2^{64} - 1`$, and `year_blocks` below 1 counts as 1).
- Under load the hub surcharges its fixed fee and both rates by $`2^{\mathit{step}}`$. With $`\mathit{live}`$ contracts of at most $`\mathit{max}`$, $`\mathit{step} = \min(4, \max(0, \lfloor \mathit{live} \times 8 / \mathit{max} \rfloor - 3))`$, and no opening is taken once $`\mathit{live} \ge \mathit{max}`$ (503). The `own_setup_fee` is added after the surcharge, not multiplied by it.

**Reference default:** fixed fee 10,000 sat, `ppm_year` 50,000, `ppm_year_funded` 0, `year_blocks` 52,560 (365 days of 144 blocks, 1,051,200 on Mutinynet), `max` 32 live contracts. The surcharge starts at $`\mathit{live} \ge 16`$. A hub that opens contracts under the holder's own setup adds an `own_setup_fee` to the fixed fee (a quote with a `setup` parameter). The quote for a contract of `blocks` has $`\mathit{max\_headers} = \mathit{blocks} + 144`$.

**Reference default** terms of a quote, by network (all `unit_sats` 1, `low_bits` 9, `commit_fee` and `presign_fee` 1,000 sat, `dust` 330 sat, `delta` and `delta_prime` 6, `deadline_margin` 2, $`\mathit{bits} = \max(\lfloor \log_2(\mathit{cap} + 1) \rfloor, 17)`$, `publication_window` 6, `contest_window` as the floors below, `max_rate_sat_per_kvb` 10,000):

| Network | `challenge_window` | `answer_window` | `to_self_delay` | `funding_depth` | response window | `assert_window` | `reserve_hub` (sat) | Least `blocks` |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Regtest | 6 | 12 | 6 | 1 | 2 | 12 | 100,000 | 200 |
| Signet | 144 | 12 | 144 | 3 | 12 | 48 | 100,000 | 576 |
| Bitcoin mainnet | 288 | 144 | 144 | 6 | 144 | 144 | 60,000 | 1,296 |
| Mutinynet | 288 | 144 | 144 | 3 | 144 | 2,880 | 60,000 | 4,032 |

`work_depth` is the floor of the table in the next section. `reserve_alice` is 0 from graph id 18 on (the slim graph) and 34,700 sat before it. `instances` and `kept` are 4 and 2 on regtest and 78 and 10 elsewhere. The limits are `max_transaction_bytes` 100,000, `max_publication_bytes` 64,000, `max_authorizations` 128 and `max_source_inputs` 128. The graph id a hub quotes is 24 when its trusted program decides every rule of [the holder's checks](#what-the-holder-checks-before-opening) (compact, lean, chained, own claims, leaf, two claims, disclose-by, slim, transaction locks, point locks, signature locks, the partial recovery of a lock of her own notes and the hold signatures of its inputs), 23 when it decides all but those signatures (and to finish an opening begun at 23), 22 when it decides all but those and the partial recovery (and to finish an opening begun at 22), 21 when it decides all but that and signature locks (and to finish an opening begun at 21), 20 when it decides all but those and point locks, 18 when it decides all but those and transaction locks, 17 when it decides the rules below the slim graph (an operator may quote 17 under the mock program), else 16. In place of the newest a hub may quote 26, the graph on BLS12-381, under the mock program alone: the reference hub does so only when its code asks (`Openings::quote_bls12_381`, called by tests), and no option of its command line does but the experiment on regtest (`--contracts-experimental-bls12-381`), where it quotes 26 under the genuine programs, to open under holders' own setups alone. BLS12-381 contracts are experimental and not for production: SP1's Groth16 wrapper on BLS12-381 is an open pull request (succinctlabs/sp1#3086, pinned by commit in `sp1/host`), there is no public trusted setup for it yet, hubs accept graph 26 only with mock proofs (but in an experiment on regtest alone, `--contracts-experimental-bls12-381` given to both hub and holder, under the genuine programs and her own setup), and the modified garbling has had no external audit. BN254 contracts are unchanged.

### What a hub holds to for a quote it gave

A hub MUST open on a quote it gave: an Open whose quote equals, byte for byte, the quote the hub would give now for the same `cap`, `blocks` and `funded` at the surcharge step it quoted (an Open sent again after its first stored is taken at any step), checkpointed at a block of its best chain that is at most the tip and at most 6 blocks below its newest checkpoint, is answered with Terms barring admission limits (503). The Base the hub signs MUST be the one its quote implies: the holder refuses Terms whose Base differs from the Base she builds from the quote ([Terms](#terms)), so a hub cannot change a price, window or key after the quote. A hub that no longer gives that quote answers 409 and the holder asks again.

## What the holder checks before opening

**Reference:** `crates/licash-contract/src/opening.rs` (`Quote::check`, `Floors`, `Ceilings`, `Holder::start`, `Trust`), `apps/contracts/src/holder.rs` (`open_once`, `offer_of`, `wanted`, `response_window`), `crates/licash/src/base.rs` (`Base::check`, `Base::fundable_at`)

The holder MUST make these checks before the first message leaves her, except the last, which she makes when she builds the Base she expects from Terms. The reference makes them in this order, which another party cannot observe. A failure ends the attempt with nothing sent.

1. The Offer answers what she asked: `cap` and `lock` equal the requested `cap` and `blocks`, and `deposit_units` equals the requested `funded`. The quote's keyset is one the hub shows its wallets in its info ([04-hub-api.md](04-hub-api.md)).
2. The price $`\mathit{reserve\_alice} + \mathit{opening\_fee\_quote}`$ is within her ceiling (**Reference default:** one the wallet sets, and a sanity bound on the fee relative to her coin when she sets none). Her coin leaves less than `dust` after $`\mathit{price} + \mathit{deposit\_units}`$.
3. The checkpoint's height is at most her chain's tip, and the checkpoint she builds the Base with is the one her own chain source gives for that height. The close is $`\mathit{close\_height} = \min(\mathit{tip} + \mathit{blocks}, \text{checkpoint height} + \mathit{lock})`$, and $`\mathit{tip} + \mathit{blocks} - \mathit{close\_height} \le 36`$ (a quote older than that sells her blocks it never covers). The request height is $`\mathit{close\_height} - (\mathit{after\_assert} + \mathit{response\_window} + \mathit{contest\_window} + \mathit{assert\_window})`$, and MUST be above her tip, where $`\mathit{after\_assert} = \max(\mathit{challenge\_window} + \mathit{answer\_window} + \mathit{delta} + \mathit{delta\_prime} + 12, 140)`$.
4. Her response window is $`\max(8, \mathit{bounds\_response\_window}, \mathit{publication\_window} + 2)`$, and at most the ceiling below.
5. The quote's floors and ceilings (`Quote::check`), in this order, each a refusal when violated: `challenge_window`, `contest_window`, `publication_window`, `to_self_delay`, `funding_depth` and `work_depth` at least the floors of the table below; then `response_window`, `publication_window`, `contest_window`, `challenge_window`, `answer_window`, `to_self_delay`, `delta` and `delta_prime` at most 1,008; `assert_window` at most its ceiling; `instances` at most 128; where the graph id is 18 or above, `reserve_alice` is 0; otherwise her reserve affords a forced close of the widest filing at the rate floor of the table ([The forced-close affordability rule](#the-forced-close-affordability-rule)).
6. The graph is one she can play. The graph id MUST be at least 16. The program she trusts MUST decide every rule the graph id turns on, as the table below says. For a graph id of 16 or 17 (leaf envelopes, a reserve of hers) the purse of the rule below MUST exist. Under mock trust she MUST NOT carry a setup of her own. A graph of a curve she does not know MUST be refused ([07-contract.md](07-contract.md#the-lowest-graph-and-unknown-ids)). A quote of graph 26, on BLS12-381, MUST be refused unless she opens under mock trust or with a setup of her own, there being no public one on that curve; the reference wallet opens it under mock trust alone, but in the experiment on regtest, where it opens it under genuine trust with a setup of her own alone. **Reference default:** the reference wallet opens only on a quote of graph id 18 or above, and refuses an earlier one because no hub binds the deposit that returns her reserve.
7. The deposit: a P2TR coin, her payout script native segwit (P2WPKH, P2WSH or P2TR), her coin worth $`\mathit{price} + \mathit{deposit\_units}`$ plus less than `dust`.
8. The funded notes (checked when the expected Base is built, by the holder for Terms and by the hub for an Open): 1 to $`\min(64, \mathit{max\_authorizations})`$ funded outputs, each at most 48 bits of msat, summing to exactly `deposit_units` sat, and $`\mathit{deposit\_units} > 0`$.

The floors and ceilings, by network:

| Network | `challenge_window` and `contest_window` floor | `publication_window` floor | `to_self_delay` floor | `funding_depth` floor | `work_depth` floor | Forced-close rate floor | `assert_window` ceiling |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Regtest | 6 | 6 | 6 | 1 | 1 | none | 1,153 |
| Signet | 144 | 6 | 144 | 3 | 6 | none | 1,158 |
| Bitcoin mainnet | 144 | 6 | 144 | 6 | 6 | 3 sat/vB | 1,158 |
| Mutinynet | 144 | 6 | 144 | 3 | 6 | none | 20,310 |

The `assert_window` ceiling is $`1{,}008 \times q + \mathit{work\_depth}\ \mathrm{floor} + 144`$, with $`q`$ the blocks a day of the network over 144 (20 on Mutinynet, else 1). Every other window and delay has the ceiling 1,008 (a week of Bitcoin's blocks) on every network. The work a hub asks of a statement beyond the floor is at most 144 blocks (`MAX_EXTRA_WORK`).

The graph id turns on these rules ([07-contract.md](07-contract.md)). The holder refuses a graph whose rule her trusted program does not decide:

| From graph id | Rule the program MUST decide |
| --- | --- |
| 9 | The compact filing. |
| 10 | The lean filing. |
| 11 | The exit read through the hub's header chain, with a chain program. |
| 12 | A claim of the contract is no evidence against another of it. |
| 15 | Her claim and the hub's disclosure read from leaf envelopes. |
| 16 | Nothing owed to a claim whose $`E`$ she signed twice. |
| 17 | The hub's disclosure counted only within the publication window after its response. |
| 18 | The slim graph: no reserve of hers, no default close, a Winternitz key for the hub's $`\pi_1`$. |
| 20 | Spends of up to 64 outputs a branch, and transaction locks. |
| 21 | Point locks. |
| 22 | Signature locks. |
| 23 | A lock of her own notes that one other spend shares inputs with is owed what its other inputs held, and an exit's transactions are read with minimal CompactSizes alone. |
| 24 | A lock of her own notes counts only if the hold key of each of its inputs signed the claim. |

The program she trusts is named in the Base (`program`) and its setup in `setup`: she names the digest she trusts for the graph id (a contract opens under the program of its graph id, which a party that opens contracts of several ids holds each of), and she and the hub refuse a Base that names another. **Reference default:** regtest trusts the mock authority (a program of 32 bytes `0x0b`, a setup of 32 bytes `0x0d`, every rule decided), signet and Mutinynet trust the genuine programs of `apps/contracts/src/lib.rs` under SP1's public Groth16 setup, and no contract opens on mainnet yet.

Three requirements are not separate steps of the holder. The network is the profile of the checkpoint she builds the Base with, taken from her own chain, which she gives to `Quote::check`; a hub quoting another network fails the byte equality of the Base ([Terms](#terms)). The fee ceiling is the quote's `max_rate_sat_per_kvb`, which bounds the fee of `F` ([Offer](#offer)), and is not a limit on the price. The header budget past the close is part of the Base's own validation ([07-contract.md](07-contract.md)): $`\text{checkpoint height} + \mathit{max\_headers} \ge \mathit{request\_height} + \mathit{response\_window} + \mathit{work\_depth}`$, run whenever either party builds the Base.

### The forced-close affordability rule

Only a quote of graph id 16 or 17 has a reserve of hers (`reserve_alice` above 0). Its holder MUST refuse it unless the reserve pays for her forced close (her request R, her publication P and the fee coin of her terminals) at the network's rate floor in the table above, which only Bitcoin mainnet sets (3,000 sat per 1,000 vB). With `dust`, `reserve_alice`, `reserve_hub`, `bits` and `low_bits` from the quote:

- $`\mathit{purse} = \min(\mathit{reserve\_alice} - \mathit{dust}, \lfloor \mathit{reserve\_hub} / 2 \rfloor)`$ if $`\mathit{reserve\_alice} \ge \mathit{dust}`$ and that value is at least `dust`, else none (counted as 0 in the budget).
- $`\mathit{budget} = \mathit{purse} + 330 + 330`$ sat (the claim slot and the anchor of R are 330 sat each).
- $`\mathit{vsize} = 2{,}160 + (680 + 102 \times 64) + \mathit{terminal}`$, with 2,160 vB for R, 64 the most notes a claim files, and $`\mathit{terminal} = 2 \times (324 + 43 \times (\mathit{bits} - \mathit{low\_bits} + 1))`$ ($`\mathit{bits} - \mathit{low\_bits}`$ taken as 0 when negative).
- $`\mathit{affordable} = \lfloor \mathit{budget} \times 1{,}000 / \mathit{vsize} \rfloor`$ sat per 1,000 vB. The quote is refused when $`\mathit{affordable}`$ is below the rate floor.

From graph id 18 the rule is not applied. The constants are those of `crates/licash-contract/src/reserve.rs` (`R_VSIZE`, `leaf_publication_vsize`, `terminal_vsize`, `affordable_rate_at_most`) and `graph::purse`.

## The envelope

**Reference:** `crates/licash-contract/src/wire.rs` (`MAGIC`, `VERSION`, `VERSION_WOTS`, `Kind`, `Envelope`, `version_of`), `crates/licash/src/base.rs` (`Base::fresh_nonce`)

Below, $`\ell`$ is the number of two-bit digits of $`\pi_1`$ ([07-contract.md](07-contract.md#the-keys-of-each-party)): 254 on BN254, 381 on BLS12-381.

Every message of an opening after the Offer is an envelope.

| Field | Size | Value |
| --- | --- | --- |
| `magic` | 4 | `LCOP` |
| `version` | 2 | `u16`: 3; 4 where the graph's hub key for $`\pi_1`$ is a Winternitz key (graph id 18 or above); 6 on BLS12-381 (graph id 26). 5 is no version. |
| `kind` | 1 | `u8`, below. |
| `id` | 32 | The opening id. |
| `body` | 4 + n | `blob` of the message body. |

| Kind | Name | Sent by | Body |
| --- | --- | --- | --- |
| 1 | Open | Holder | [Open](#open) |
| 2 | Terms | Hub | [Terms](#terms) |
| 3 | Commit | Holder | [Commit](#commit) |
| 4 | Choose | Hub | [Choose](#choose) |
| 5 | Opened | Holder | [Opened](#opened) |
| 6 | Instance | Holder | [Instance](#instance) |
| 7 | Offer | Hub | [Offer](#offer) |
| 8 | Consent | Holder | [Consent](#consent) |
| 9 | Signed | Hub | [Signed](#signed) |
| 10 | Funded | Hub, and holder | [Funded](#funded) |

A reader MUST refuse an envelope with a wrong magic, a version other than 3, 4 or 6, a kind other than 1 to 10, a truncated body, or bytes past the body. Every message of an opening is of the version its graph asks (6 for graph id 26, 4 from graph id 18, else 3): a hub or holder MUST refuse a message of the other version for that graph. The graph is named by the quote in the first request, so a hub reads the Open's version from the graph in the quote.

The opening id is 32 bytes drawn by the holder from a cryptographically secure random source for each opening. It is the Base's `nonce` ([07-contract.md](07-contract.md)). It MUST be fresh and MUST NOT be reused by another opening or another choice of the hub: the holder's garbling and her secrets derive from her seed and the id, and a hub that chooses twice under one id could learn the secrets of the instances she kept. The hub binds the first id it sees on an Open, and every later message of an opening MUST carry the same id, in the envelope and in the route (`{id}` is lowercase `hex(32)`); a mismatch is a 400.

The hub's answer to a POST of an opening is a list of frames, each one envelope.

| Field | Size | Value |
| --- | --- | --- |
| `count` | 4 | `u32`, the number of frames. |
| frame | each | `0x00` then `blob` of one hub envelope. |

A reader MUST refuse a frame whose first byte is not `0x00`, or bytes past the last frame.

A hub takes the kinds 1, 3, 5, 6, 8 and 10 and a holder the kinds 2, 4, 7, 9 and 10 (a Signed is taken only by a holder that holds her signed deposit, below). A message of any other kind is refused with 400.

## The messages

**Reference:** `crates/licash-contract/src/wire.rs` (every message), `crates/licash-contract/src/opening.rs` (`Holder::step`, `Hub::step`), `apps/contracts/src/hub.rs` (`router`, `open`, `step`, `instance`), `apps/contracts/src/hub/run.rs` (`Openings::open`, `Openings::step`)

### Routes and statuses

| Route | Method | Body | Answer |
| --- | --- | --- | --- |
| `/v1/contracts/quote` | GET | none | 200 with the Offer. |
| `/v1/contracts/open` | POST | The Opening (below). | 200 with frames, or 202. |
| `/v1/contracts/openings/{id}` | POST | One envelope of kind 3, 5, 8 or 10 (an Open or Instance sent here is a repeat or a 400). | 200 with frames, or 202. |
| `/v1/contracts/openings/{id}/instances` | POST | One Instance envelope. | 200 with frames. |
| `/v1/contracts/openings/{id}/funded` | POST | The FundedAsk ([Funded notes](#funded-notes)). | 200 with the FundedIssued. |

A hub answers a POST of an opening with these statuses. A reason text may accompany the status and is not part of the protocol.

| Status | Means |
| --- | --- |
| 200 | The step was taken or repeated. The body is frames (possibly none). |
| 202 | The hub is still working on the step (funding, checking opened instances), or another request is stepping this opening: send the same message again later and get the answer. The hub waits 20 s for a step before it answers 202. An Instance upload never answers 202 (it waits for the opening's other steps). |
| 400 | The message is refused: it cannot be read, is of another opening, is out of order, fails a check below, or the opening was given up. The same message will be refused again. |
| 404 | No such opening (a step or an instance of an id the hub does not have). |
| 408 | The request took longer than its time. |
| 409 | The quote is no longer the hub's (stale checkpoint or surcharge), or on `/funded`, F is not yet signed or buried. Ask again. |
| 413 | The body is larger than the route takes ([Limits](#limits)). |
| 503 | The hub is busy or full (too many openings under way or signed and not funded, too many requests, its disk or prover or wallet short), or its chain is unavailable. Nothing was kept: ask again later. |

The body of 202 is empty. The body of a refusal is a plain text reason. The request bodies are raw bytes (an Opening, an envelope, a FundedAsk), never JSON. **Reference default** of a holder: any 4xx other than 409 ends the opening while she is short of her signature on `F`; a 409 asks her for a new quote; a 503 on the first request is taken as the hub's busy answer and she opens again later, and a 503 on a later request is asked again after a wait that grows ([Storing, resuming and abandoning](#storing-resuming-and-abandoning)).

### Open

Sent by the holder at `POST /v1/contracts/open`, as an Opening:

| Field | Size | Value |
| --- | --- | --- |
| `quote` | 422 + L | The Quote exactly as the hub offered it (`Writer::quote`). |
| `open` | 4 + n | `blob` of the Open envelope (kind 1). |
| `signature` | 64 | A BIP340 signature, by the key of her deposit coin's P2TR output (the 32 bytes after `0x5120` of its script, used as is, with no tweak), over $`\mathrm{TH}(\texttt{"licash/contract-open/v1"}, \mathrm{SHA256}(\mathit{quote}), \mathrm{SHA256}(\text{open envelope}))`$. |

So that only the owner of the coin opens on it. The body of the Open envelope:

| Field | Size | Value |
| --- | --- | --- |
| `funding` | 32 | Her x-only key for the contract's funding output. |
| `payment` | 32 | Her x-only payment key. |
| `delayed` | 32 | Her x-only key for outputs that wait out `to_self_delay`. |
| `payout_spk` | 4 + n | `blob`, her payout script. |
| `claim_key` | 32 | The x-only key her claims are signed under ([09-claim.md](09-claim.md)). |
| `deposit` | 36 | Her deposit's outpoint in Bitcoin consensus bytes: the txid (internal byte order), then the index as $`\mathrm{LE32}`$. |
| `coin` | 4 + n | `blob` of the deposit's `TxOut` in Bitcoin consensus bytes. |
| `request_height` | 4 | `u32`, as she computed it. |
| `close_height` | 4 | `u32`. |
| `response_window` | 2 | `u16`. |
| `mock` | 1 | `0x00`, or `0x01` under mock trust. |
| `request_keys` | 32 | $`\mathrm{TH}(\texttt{"licash/hp/request-keys"}, b \text{ keys} \mathbin{\Vert} E \text{ keys})`$ of the 10 and 67 hash160 keys of her request's one-time keys (the ones in Commit's `holder`), which the Base binds as `holder_wots`. |
| `ephemeral` | 33 | The point her funded notes are derived with. |
| `funded count` | 4 | `u32`, at least 1, and at most 64 and `max_authorizations` ([Limits](#limits)). The reader of an Open refuses only 0; the hub refuses a larger count when it builds the Base (400). |
| `funded` | 41 each | $`C`$ (33, not the identity) $`\mathbin{\Vert}`$ `amount` (`u64` msat below $`2^{48}`$). |
| `close_script` | 4 + n | `blob`, her default-close script (empty from graph id 18). |
| `close_fee` | 8 | `u64` (0 from graph id 18). |
| `setup` | 0 or 492 | Optional, last: the gnark encoding of the Groth16 key of her own setup. |

The Base's `funded` field commits to the outputs: $`\mathrm{TH}(\texttt{"licash/funded-outputs/v3"}, \mathrm{BE32}(\mathit{count}) \mathbin{\Vert} (C \mathbin{\Vert} \mathrm{BE64}(\text{amount msat})) \text{ for each output in order})`$. A reader MUST refuse an `mock` other than 0 and 1, an `ephemeral` that is not a point, a zero `funded count`, trailing bytes that are not exactly a 492-byte key, a key of her own under $`\mathit{mock} = 1`$, and a key whose digest is SP1's public one.

The hub checks, in order, answering the status given:

1. The Opening and the Open envelope read, the version fits the quote's graph id, and the kind is 1: 400.
2. The signature verifies over the digest by the coin's key: 400. A coin that is not P2TR fails here.
3. Her own setup, if named, is a key the hub holds ready: 400.
4. If the id is new: the hub has room (its disk has at least 5 GiB and 5 percent free, fewer than 16 openings under way, fewer than 16 signed and unfunded), else 503. This deposit's last opening was not given up in the last 6 hours (**Reference default**), else 400. The surcharge step now admits an opening, else 503: it does only while the hub has room among the contracts live. The test runs again when the opening's task starts, before the checks of item 8.
5. The cap and blocks are within the hub's range, else 400. The quote is the hub's quote at the right surcharge and at a checkpoint at most the tip and at most 6 blocks behind the newest, else 409 (or 400 for a range failure). The hub's prover has room for another contract (**Reference default**), else 503.
6. The deposit is a confirmed, unspent coin of the chain as the Open names it, else 400. Her deposit is not another opening's, else 400, and at most 16 deposits are held at once, else 503. A first Open whose deposit is held by its own task already (the same id sent again while the task of the first runs) answers 202 here. A repeated Open of an opening the hub stored does not reserve the deposit again: if its task is still running it answers 202 only after the next item.
7. From graph id 18 on, the close script is empty and the close fee 0, else 400. Before graph id 18 the hub binds a deposit of its own to the opening, for the return of her reserve, with her close script and close fee and a timeout of $`\mathit{close\_height}`$ plus the blocks it allows a close, and refuses 400 if it takes no such deposit or the binding fails.
8. The Open's `mock` equals the hub's own trust (a hub under the mock authority takes only $`\mathit{mock} = 1`$ and a genuine one only $`\mathit{mock} = 0`$), else 400. The Open's `wanted` is within the hub's bounds: $`\mathit{close\_height} - \mathit{tip} \le \mathit{lock}`$ ($`\mathit{tip}`$ the hub's, a negative difference counted as 0) and $`\mathit{response\_window} \ge \mathit{bounds\_response\_window}`$, else 400. Then, in this order, `Quote::check` passes (check 5 of [What the holder checks before opening](#what-the-holder-checks-before-opening)), the deposit passes its check (7 there), and the funded notes pass theirs (8 there, made as the hub builds the expected Base from the Open), else 400. The Base the hub builds (below) passes the program and setup trust and `fundable_at`, else 400.

The answer is a frame of Terms.

The hub builds the expected Base from the quote with exactly these fields from the Open: `nonce` the opening id, `holder_wots` the request keys, `funded` the funded root, `claim_key`, `deposit`, her party and the hub's party, `graph.request_height`, `graph.close_height`, `graph.response_window` from `wanted`, `recipe.program` and `recipe.setup` the ones its trust names for the graph id (and the digest of her own key where she named one), `chain.checkpoint` its own, and `close` from her close fields. [07-contract.md](07-contract.md) defines the Base's bytes.

### Terms

Sent by the hub in the answer to Open.

| Field | Size | Value |
| --- | --- | --- |
| `base` | 4 + n | `blob` of the Base ([07-contract.md](07-contract.md)). |
| `b_key` | see below | The hub's one-time key for $`b'`$, a Winternitz key of 4 bytes: 10 digits. |
| `pi1` | see below | The hub's key for $`\pi_1`$: a Lamport key before graph id 18, a Winternitz key of 64 bytes from it. |
| `adaptor` | 4 + $`\ell`$ * 4 * 32 | `u32` count ($`\ell`$), then $`\ell`$ digits of 4 x-only keys of 32 bytes each, in digit order. |

A Winternitz key is `message_digits` (`u32`), `checksum_digits` (`u32`), `u32` count, then that many 20-byte hashes. The keys have: $`b'`$ (4 bytes) 8 message digits, 2 checksum digits and 10 hashes (212 bytes); a key for 32 bytes 64, 3 and 67 (1,352 bytes); $`\pi_1`$ (64 bytes) 128, 3 and 131 (2,632 bytes), and on BLS12-381 (96 bytes) 192, 3 and 195 (3,912 bytes). A Lamport key is a `u32` count (254) then 254 x 4 hashes of 20 bytes (20,324 bytes). The reader MUST refuse parameters, digit counts or a key kind other than the graph id's.

The holder refuses Terms, in order, unless: the hub's keys are well formed for the graph; the hub's payout script is native segwit; the Base's bytes equal the bytes of the expected Base she builds from her quote and Open (checkpoint hers, `program` and `setup` the ones she trusts, her `wanted` and her funded root, her party and the hub's party taken from Terms): else "terms differ from quote"; the program, the setup and `fundable_at(tip)` ($`\mathit{tip} + \mathit{funding\_depth} + \mathit{to\_self\_delay} + \mathit{deadline\_margin} \le \mathit{request\_height}`$) hold; and a draft graph built on the Base presigns, so that the hub's collateral is enough. A Terms sent again equals the first, else it is refused. After Terms the holder garbles.

### Commit

Sent by the holder at `POST /v1/contracts/openings/{id}`.

| Field | Size | Value |
| --- | --- | --- |
| `b_key` | 212 | Her one-time key for $`b`$: 8 message digits, 2 checksum digits, 10 hashes. |
| `e_key` | 1,352 | Her one-time key for $`E`$: 64, 3 and 67. |
| `commitment count` | 4 | `u32`, N. |
| `commitments` | 32 each | One per instance, instance 1 first (Lichen's `Instance::commitment`). |
| `dealing` | below | The dealing of her input secrets (Lichen's `vsss::Dealing`). |

The dealing is a `u32` count ($`\ell`$), then for each of the $`\ell`$ digits and each of 4 values a `u32` count of points and then that many 33-byte compressed points (never the identity). Each polynomial has exactly $`N - M + 1`$ points. Its size is $`4 + 4\ell \times (4 + 33 \times (N - M + 1))`$.

The hub checks: the digest of the request keys equals the Base's `holder_wots`; the count of commitments is N; every polynomial has $`N - M + 1`$ points; the draft graph builds and presigns. Else it answers 400 ("commit out of order" if there is no Open). The answer is a frame of Choose.

### Choose

Sent by the hub, answering Commit.

| Field | Size | Value |
| --- | --- | --- |
| `count` | 4 | `u32`, M. |
| `kept` | 4 each | `u32` instance numbers, from 1, strictly increasing. |

The holder MUST refuse a choice that does not have exactly M entries, an entry outside `1..=N` or entries not strictly increasing. The hub chooses uniformly at random M of N instances (Lichen's `opening::choose`). The answer to the Commit carries the Choose only once the hub has funded and stored `F` ([Signing and funding](#signing-and-funding)): a hub that takes long answers 202, and the same Commit sent again gets the Choose.

### Opened

Sent by the holder after storing the choice, at `POST /v1/contracts/openings/{id}`.

| Field | Size | Value |
| --- | --- | --- |
| `count` | 4 | `u32`, $`N - M`$: one per instance not kept, in order. |
| `i` | 4 | `u32`, the instance number. |
| `seed` | 32 | The instance's seed. |
| `shares` | 4 + $`\ell`$ * 4 * 32 | The shares of her input secrets for it: `u32` count ($`\ell`$) then $`\ell`$ x 4 values of 32 bytes. |

Each entry is 32,552 bytes on BN254 and 48,808 on BLS12-381. The seeds and shares derive from her seed and the opening id, so that the same Opened can be built again: a hub refuses an Opened that differs from the one it took ("another opened set", 400). The hub checks, by Lichen's `opening::check`, that the opened instances are exactly those not kept, in order, that the shares lie on the dealing's polynomials, and that each opened instance rebuilds to its commitment for the statement of the Base and its journal. It does so at length: an answer may be 202. It refuses the message unless the choice is made and its Offer is not yet sent ("opened out of order"). The answer is empty until every kept instance has also arrived, then a frame of Offer.

### Instance

Sent by the holder for each kept instance, at `POST /v1/contracts/openings/{id}/instances` (an Instance envelope of kind 6, any other kind a 400).

| Field | Size | Value |
| --- | --- | --- |
| `i` | 4 | `u32`, the kept instance number. |
| `bytes` | 4 + n | `blob` of the instance (Lichen's `Instance::to_bytes`). |

An instance's bytes are 25,024,328 on BN254 and 65,644,392 on BLS12-381 (measured under the mock authority).

The hub checks the instance is one it kept, parses, and that its commitment equals Commit's `commitments[i]`: else 400. It stores the instance before it answers. Before it reads the body it refuses (404 unknown, 400 given up, or 400 if the phase is not "chosen" or "offered", 503 if too many uploads of the opening or of all openings are going). The answer is empty until the last piece (Opened and every instance) is in, then a frame of Offer. Instances may be sent in any order, three at a time, and again.

The holder rebuilds each instance from her seed and checks it is the one she committed to (its commitment and its hashlock equal those she sent) before she uploads it.

### Offer

Sent by the hub (kind 7). `F` is funded with the hub's coins and her deposit.

| Field | Size | Value |
| --- | --- | --- |
| `funding` | 4 + n | `blob` of `F` in Bitcoin consensus bytes, no input signed. |
| `prevout count` | 4 | `u32`, the number of `F`'s inputs. |
| `prevouts` | 4 + n each | `blob` of each input's spent `TxOut`, in input order. |
| `sigs` | below | The hub's signatures on the graph's transactions. |
| `presigs` | 4 + $`\ell`$ * 4 * 97 | `u32` count ($`\ell`$), then $`\ell`$ x 4 adaptor presignatures. |

`sigs` is a `u32` count, then entries in strictly increasing order of name (bytewise): `blob` of the name in UTF-8 (Lichen's `sig_name`), `blob` of the signature. A reader MUST refuse names that are not strictly increasing. The presignature is 97 bytes: `r_final` (32, x-only), `r` (33, compressed SEC1), `s'` (32): Lichen's `AdaptorSig`, produced by the hub's adaptor keys in `Terms` on the graph's challenge sighash and her dealing's points (`reveal::check_presigs`).

The holder checks, in this order: the opening is in the phase after the choice; the graph she rebuilds from her kept instances and `F`'s txid; the Base's program, setup and `fundable_at(tip)`; `F` itself, below; every signature the hub owes (all of the graph's but the ones the graph withholds, `HubProves::withheld`) is present and verifies under the hub's payment key, and no other is present; and the presignatures verify. Only then does she sign.

`F`'s checks, made by both sides:

- `F` has at least one input, none signed (no `script_sig`, no witness), and no duplicate input.
- There is one prevout per input, each native segwit (P2WPKH, P2WSH, P2TR). The input that spends her deposit has a prevout equal to her coin.
- Output 0 is the contract's output (the P2TR output of the graph and its value), and no other output pays that script.
- The fee $`\mathrm{sum}(\mathit{prevouts}) - \mathrm{sum}(\mathit{outputs})`$ is not negative and at most $`\mathit{max\_rate\_sat\_per\_kvb} \times \mathit{vsize} / 1000`$, with $`\mathit{vsize}`$ the unsigned transaction's.
- `F` spends her deposit.

### Consent

Sent by the holder at `POST /v1/contracts/openings/{id}`, after she signed.

| Field | Size | Value |
| --- | --- | --- |
| `sigs` | as in Offer | Her signatures on the graph's transactions, all of them (Lichen's `sign_all`), same ordering rule. |
| `deposit` | 4 + n | `blob` of her deposit input's witness for `F` in Bitcoin consensus bytes. |

The deposit witness is `blob` of a Bitcoin consensus-encoded witness of one item: `0x01`, then the item with its length as a compact size: a BIP340 signature of 64 bytes (sighash default: `0x01 0x40` then 64 bytes), or of 65 bytes with sighash type all appended (`0x01 0x41` then 65 bytes), a key-path spend of her P2TR coin over all of `F`'s prevouts (the taproot key-spend sighash of `F` for her input, committing to every prevout). Any other sighash type is refused. An empty witness is never a valid Consent.

The hub checks: an Offer was sent ("consent before an offer"); the phase is Offered ("consent out of order"); the Base's trust and `fundable_at(tip)`; every one of her signatures, in full, verifies under her payment key and no other is present; her deposit witness is a valid key-path signature. A Consent whose signatures equal those of the one stored is answered as before (its deposit witness is not compared), and one whose signatures differ is a 400 ("another consent"): she MUST send the stored Consent again, not sign again. The hub then checks her deposit is still unspent (mempool included), else 400, and signs its inputs of `F` with its wallet, stores the whole `F`, broadcasts it, and answers a frame of Funded.

### Funded

Sent by the hub at the end of signing, and by the holder as a courtesy (`POST /v1/contracts/openings/{id}`).

| Field | Size | Value |
| --- | --- | --- |
| `funding` | 4 + n | `blob` of `F`, every input signed. |

The holder checks `F` is the Offer's `F` (same txid and input count), every input has a witness and no `script_sig`, and her deposit input's witness is a valid key-path signature over `F` with her prevouts. She does not check the hub's input signatures. She stores `F`, broadcasts it, and tells the hub: the hub treats this message as the same `F` it holds (a different one is a 400, and a Funded in a phase before it signed is a 400).

### Signed

Kind 9 carries `F` with the hub's inputs signed and hers not (a body of one `blob` of the transaction). A hub of this version never sends it: it signs only after her deposit input. A holder that receives it checks that the txid is `F`'s, every hub input is signed and her deposit's is not, then completes her deposit input and answers Funded.

## The cut-and-choose

**Reference:** `crates/licash-contract/src/opening.rs` (`Holder::step`, `Hub::step`, `check_kept`), `crates/licash-contract/src/garbling.rs`, `lichen_babe::opening` (`Garbler`, `choose`, `check`)

1. The holder garbles N instances from a seed derived from her own seed and the opening id and commits to each (Commit): a commitment per instance and the dealing of her input secrets with degree $`N - M`$, which M kept instances cannot interpolate.
2. The hub chooses M of N uniformly at random after it holds the commitments (Choose).
3. The holder pins the choice before she sends anything else. She opens the $`N - M`$ instances not kept (Opened): seed and shares. A second choice for the same opening is refused: opening two different complements would reveal kept secrets.
4. The hub rebuilds every opened instance from its seed to its commitment, for the statement the Base names, and checks the shares.
5. The holder sends the M kept instances in full (Instance). The hub checks each against its commitment and keeps it.

What the garbling is, what an instance holds, and what the dealing proves is Lichen's. The holder may garble across several workers: the commitments she sends MUST be the ones her garbler builds, and she checks one of them, chosen at random, by building it herself.

## Signing and funding

**Reference:** `crates/licash-contract/src/opening.rs` (`Holder::step`, `Hub::step`, `check_funds`, `check_key_spend`), `crates/licash-contract/src/opening/fate.rs` (`Fate`), `apps/contracts/src/hub/run.rs` (`Openings::effects`)

The order is:

1. After Choose the hub funds `F` with coins of its own wallet and the holder's deposit coin, with the contract output at index 0. Its answer to Commit is the Choose frame, and the funding step may run past the 20 s a request waits: the holder sends the Commit again and gets Choose.
2. After the instances, the hub sends the Offer: `F` unsigned, its signatures on the graph and its presignatures.
3. The holder checks, signs the graph (her Consent's `sigs`) and signs her deposit input of `F`, stores both, and sends the Consent. She signs her deposit first and the hub signs last: the hub never gives a signature on an `F` she might not sign.
4. The hub checks the Consent, and that her deposit is unspent, and records the contract in its witnesses (**Reference default**), then signs its inputs and holds the whole `F`. It stores `F` before it broadcasts it, and answers Funded.
5. The holder checks and stores `F` whole, broadcasts it, and waits.

Each party decides the fate of `F` from the coins `F` spends. Taking `F`'s inputs in order, the first one whose spending transaction is buried at least $`\max(\mathit{funding\_depth}, 1)`$ blocks deep (`funding_depth` of the Base) decides: if that transaction is `F` the opening is Live, if it is another transaction the opening is Dead (the contract never exists), and while no input is so buried it is Open. A party MUST treat the contract as live only once it is Live. An opening still Open when `fundable_at(tip)` no longer holds has lapsed: the holder frees her deposit coin.

### Funded notes

**Reference:** `apps/contracts/src/lib.rs` (`FUNDED`, `FundedAsk`, `FundedIssued`), `apps/contracts/src/hub/funded.rs` (`Openings::funded`, `FUNDED_DEPTH`), `apps/contracts/src/holder/funded.rs`, `crates/licash-wallet/src/claims.rs` (`Wallet::funded_outputs`), `crates/licash/src/spend.rs` (`FundedOutput`, `funded_root`), `crates/licash/src/value.rs` (`own_lock_context`)

What the holder funds of the contract herself (`deposit_units`) is issued to her as value notes once `F` is buried. In the Open she names the outputs, each a commitment $`C`$ with its amount in the clear (the wallet makes one note of the whole amount, derived with a fresh ephemeral key as a payment to her own address, branch pay, index 0: [02-notes.md](02-notes.md)). The Base commits to them (`funded`) and a claim names them as funded items should the hub never issue them ([09-claim.md](09-claim.md)).

`POST /v1/contracts/openings/{id}/funded` takes a FundedAsk and answers a FundedIssued.

| Field | Size | Value |
| --- | --- | --- |
| `preimage` | 32 | The preimage of the hub's lock that issues them. **Reference default:** $`\mathrm{TH}(\texttt{"licash/funded-preimage/v2"}, \mathit{seed}, \mathit{id})`$ with her contract seed and the opening id, so that it is the same on every ask and known to no one else until she asks. |
| `count` | 4 | `u32`, at most 16, and equal to the number of funded outputs. |
| `masked` | 8 | `u64`, the masked amount of the output, per output. |
| `proof` | 96 | The public-amount proof that the output opens at the amount the terms name, under the context $`\mathrm{own\_lock\_context}(\mathrm{SHA256}(\mathit{preimage}))`$ = $`\mathrm{TH}(\texttt{"licash/value/public"}, \texttt{"lock"} \mathbin{\Vert} \texttt{0x00} \mathbin{\Vert} \mathrm{SHA256}(\mathit{preimage}))`$ and the output's index ([03-note-proofs.md](03-note-proofs.md)), per output. |

Each output carries `masked` then `proof` (104 bytes), so the body is $`32 + 4 + 104 \times \mathit{count}`$ bytes. The answer is 64 bytes: `lock` (32) then `preimage` (32, the one she sent). She then claims the notes with the lock's preimage as any lock ([06-locks.md](06-locks.md)).

The hub issues, once, its own lock settled at once, and asking again answers the same lock (a contract whose notes were issued is answered before the depth is looked at). It answers 400 for a body that does not read, an unknown contract (not 404), an opening given up, a contract in which she funded no part, a count that differs from the contract's funded outputs, or proofs its ledger declines; 409 until `F` is signed, is in a block, is unspent and is deep enough (**Reference default:** at least $`\max(\mathit{funding\_depth}, 3)`$ blocks); 503 when it issues no funded notes or its ledger is unavailable, and when more than 2 asks are being answered (**Reference default**). The route takes no problem document: the reason is plain text. The ask takes at most 16 outputs while an Open may name up to 64, so a holder who means to ask MUST name at most 16. She then claims the notes with `lock` and `preimage`. **Reference default:** the holder asks again after each block until she holds them.

## Storing, resuming and abandoning

**Reference:** `crates/licash-contract/src/opening.rs` (`Holder::pending`, `Hub::pending`, `Holder::step`, `Hub::step`, `Phase`, `HubPhase`), `crates/licash-contract/src/opening/state.rs` (`Holder::load`, `Hub::load`), `apps/contracts/src/holder/driver.rs` (`Driver::resume`, `carry_on`, `settle`), `apps/contracts/src/holder.rs` (`resume`, `overdue`, `cancel`), `apps/contracts/src/hub/run.rs` (`Openings::run`, `Openings::effects`), `apps/contracts/src/hub.rs` (`sweep`)

Each side keeps its opening as a state machine. It stores the state a message produces before anything that message asks (a send, a signature, an upload, a broadcast, a lock of coins) leaves it, and a restarted party loads that state and goes on. A party MUST have stored, before the message leaves:

| Message that leaves | Its sender MUST have stored |
| --- | --- |
| Open (holder) | Her quote, her checkpoint and the Open, with the opening id (her keys, her instances and her dealing derive from her seed and the id, so they are built again identically). |
| Terms (hub) | The Open and the Base it built, with the secret its one-time keys derive from, so that a Terms sent again is identical. |
| Commit (holder) | The Terms, her commitments and the hashlock of each instance (stored by the step that takes the Terms). |
| Choose (hub) | Her Commit and its choice, then `F` as funded: the choice and the selection of its coins are stored, the coins locked after, and the Choose leaves with the answer once `F` is funded and stored. |
| Opened and Instance (holder) | The hub's Choose, before any share is opened: she never opens a second complement under one id. |
| Offer (hub) | Every kept instance on disk before the state that names it, the checked Opened, and the Offer (its signatures and presignatures). |
| Consent (holder) | The Offer and her signatures on the graph, then `F` with her deposit input signed and the witness of that input, so that the hub can complete `F` from what she sends. |
| Funded (hub) | The Consent, then `F` whole (it first enrolls the contract in its witnesses, **Reference default**), all before it broadcasts `F` or answers. |
| Funded (holder) | `F` whole, stored before she broadcasts it. |

What a repeated message answers. The hub keeps the digest of the last message it took on each opening.

- A message whose bytes are those of the last one is not stepped again: the hub answers with the frames of its current phase and runs again any effect a restart cut short. The frames by phase are: after the Open the Terms; after the Commit the Choose, and `F` funded again if it was not; after the Offer was made the Offer; after the Consent no frame until the hub has signed, and then the Funded (it checks her deposit again first, 400 if it is spent, and broadcasts `F`); after it signed the Funded. An Opened or an Instance sent again never gets the Choose again.
- A message that is not the last but equals the stored one of its kind is not stepped either, and is answered with the frames of the current phase: an Open, a Commit, an Opened, a Consent with equal signatures, a Funded of the same `F`, and an Instance (which is stored again). A different message of a kind already taken is a 400. A message out of order is a 400. A holder sends the Open (with its quote), the Commit, the Opened and the Consent again after any failure and after a 202 and so gets the frames of the step the hub is at.
- An Instance the hub answered 200 to is not sent again, unless the hub, having all of them, still waits.

An Open sent again on `/open` is taken only while its quote's checkpoint is within 6 blocks of the hub's newest (409 otherwise), at any surcharge step. A bare Open envelope on `/openings/{id}` is a repeat for an opening the hub stored, and a 404 for one it did not.

Resuming a holder's opening: she loads her stored state and sends the message her phase calls for. In the phase after the Open she sends the Open; after the Terms, the Commit; after the Choose, the Opened and the kept instances (those the hub answered are not sent again; if the hub answered all of them and still waits, she sends them all again the next time); after the Offer she signs her deposit input (a local step) and then sends the Consent; after her signature, the Consent until the hub answers `F` whole, then the Funded. **Reference default** for a failure that is not a refusal (a dropped connection, a 5xx, a 202 that never ends): a step is sent again up to 3 times, a working hub (202) is asked again every 2 seconds up to 900 times, and after a 503 she waits a doubling interval of 1 to 30 seconds for up to 3 minutes in all. An opening that fails short of `F` but for a refusal is resumed at once up to 2 times.

Abandoning:

- The holder gives up an opening on a refusal (any 4xx, including a 409 on the quote, which asks for a new quote, or a refusal of hers of a message of the hub) while she is short of her stored signature on her deposit input of `F`, and **Reference default** one that has not got there a day after it began (86,400 s).
- Once that signature is stored the opening is never given up by refusal or by time. **Reference default:** if `F` is in no block and no mempool she sees `F_UNSEEN` blocks (6) after she signed, she broadcasts `F` again if she holds it whole and, if that is refused or she holds it only with her input signed, spends her deposit coin back to her wallet at a rate no higher than `F`'s, which makes `F` impossible. If `F` is Dead she frees her coin.
- The hub gives up an opening that it has not signed and that has waited for the holder's next message for an hour (**Reference default**), freeing its coins, and refuses a new opening on the same deposit for 6 hours (**Reference default**). It never gives up an opening it signed. It stops counting a signed `F` that is in no block 144 blocks after it first saw it so (**Reference default**).

## Setups

**Reference:** `apps/contracts/src/setup.rs` (`SETUP`, `SETUP_PAID`, `SETUP_PART`, `SPEND`, `SPEND_USED`, `Part`, `Status`), `apps/contracts/src/hub/setups.rs` (`Setups`, `recorded`), `apps/contracts/src/hub.rs` (`Openings::pay_setup`, `Openings::keep_setup`, `NotPaid`, `setup_status`, `setup_paid`, `setup_part`, `quote`, `terms_for`), `apps/wallet-cli/src/setup.rs` (`pay`, `post`), `apps/contracts/src/hub/run.rs` (`Openings::open`, `terms_of`), `apps/hub/src/lib.rs` (`pay_setup`, `priced`), `crates/licash-contract/src/wire.rs` (`Open`, `OWN_KEY_BYTES`), `crates/licash-api/src/lib.rs` (`ContractRange::own_setup_fee`), `lichen-babe` at the pinned revision (`sp1::Key`, `sp1::setup_digest`)

A setup is the Groth16 proving key and verifying key of SP1's wrap circuit (the v6.1.0 circuit), made by contributions to the two phases of gnark's multi-party setup: whoever knew its secret randomness could forge a proof the contract accepts. A holder who trusts no public ceremony makes a setup of her own and opens her contracts under it, so that none but she knew its randomness; a hub that offers this takes her transcript, checks it, derives the keys itself and proves under them. The hub's `own_setup_fee` in its contracts range ([04-hub-api.md](04-hub-api.md), `contracts.range`) is present exactly when it opens contracts under a holder's own setup; the routes below answer 404 on a hub that does not.

### How a setup is named

A setup is named by its digest, 32 bytes: $`\mathrm{SHA256}(\mathit{vk} \mathbin{\Vert} \mathit{root})`$. The key is of the curve of the contract's graph, and MUST be refused for a graph of the other. A setup is its curve and its digest, and the curve is never read of its files, its length or its digest: it is that of the route it is handed to (BN254 at `/v1/contracts/setups/`, BLS12-381 at `/v1/contracts/setups-bls12-381/`) and of the contract's graph. A hub keeps the setups of the two curves apart. A hub that takes setups on BLS12-381 is one that opens contracts under holders' setups and says `own_setup_bls12_381` in `contracts.range`; the routes of BLS12-381 answer 404 on any other. No contract opens under a setup on BLS12-381 now: the reference hub refuses (400) an Open that names a setup on a graph of that curve, new or sent again. The field sizes below are BN254's.

| Field | Size | Value |
| --- | --- | --- |
| `vk` | 492 | The verifying key as gnark writes it (the file `groth16_vk.bin`), laid out below. |
| `root` | 32 | The recursion root of SP1, `VK_ROOT_BYTES` of `sp1-verifier` 6.10.0, which this implementation links: `002f850ee998974d6cc00e50cd0814b098c05bfade466d28573240d057f25352`. |

SP1's own public setup has the same digest formula over SP1's key bytes. It is the value a Base of a contract under the public setup carries in `Recipe.setup` ([07-contract.md](07-contract.md)), and a contract under a holder's setup carries the digest of her key there instead. In a path the digest is 64 hexadecimal digits; a reader accepts either case and refuses any other text.

The verifying key `vk` is 492 bytes, points in gnark's compressed encoding of BN254 (a G1 point is 32 bytes, a G2 point 64):

| Field | Size | Value |
| --- | --- | --- |
| `alpha` | 32 | `alpha` in G1. |
| `beta1` | 32 | `beta` in G1. |
| `beta2` | 64 | `beta` in G2. |
| `gamma2` | 64 | `gamma` in G2. |
| `delta1` | 32 | `delta` in G1. |
| `delta2` | 64 | `delta` in G2. |
| `count` | 4 | $`\mathrm{BE32}(6)`$, the number of public-input points that follow (SP1's five inputs and the constant). |
| `inputs` | 192 | Six G1 points of 32 bytes. |
| `commitments` | 8 | Eight zero bytes: no commitments, in the two counts gnark writes. |

A point is in gnark's compressed encoding: x big-endian (for a G2 point the coefficient $`c_1`$ then $`c_0`$ of the element of the quadratic extension), with the top two bits of the first byte `0b10` if y is the smaller of $`y`$ and $`-y`$ and `0b11` if it is the larger (`0b01` marks the identity, which a key never holds).

A reader of a key MUST refuse it unless: its length is 492; its last 8 bytes are zero; it decodes as a gnark Groth16 key with six input points; every G1 point (`alpha` and the six inputs) is on the curve, in its subgroup and not the identity, and so is every G2 point (`beta2`, `gamma2`, `delta2`); `beta1` and `beta2` are the same `beta` and `delta1` and `delta2` the same `delta` (a pairing check of each); and re-encoding the decoded points gives exactly the bytes read. The last rule gives a key one encoding and so one digest. These checks make a well-formed key, not SP1's circuit's: whoever takes a key takes its setup on trust.

On BLS12-381 a key is 732 bytes: the same fields in the same order, a G1 point 48 bytes and a G2 point 96 (the compressed encoding gnark writes for that curve), under the same checks, and `root` is `VK_ROOT_BYTES` of the `sp1-verifier` of succinctlabs/sp1#3086 at the commit this repository pins.

### Parts

A transcript has two parts, named `phase1` and `phase2`: the contribution to each phase in gnark's multi-party setup format, as the holder's tool writes it. This specification does not define their bytes. A hub keeps a part only if its size is one of these:

| Part | Size in bytes |
| --- | --- |
| `phase1` | exactly 3,221,225,737 |
| `phase2` | from 536,871,115 to 2,147,483,648 (2 GiB) |

On BLS12-381:

| Part | Size in bytes |
| --- | --- |
| `phase1` | exactly 4,831,838,585 |
| `phase2` | from 805,306,651 to 3,221,225,472 (3 GiB) |

Phase 1's exact size differs between the curves, so a part of that name made for the other curve is refused; the ranges of `phase2` overlap, so its size does not tell the curves apart. A transcript that passes the sizes and is not of the curve of the route it was sent to is checked, refused and uses up its payment. A wallet SHOULD check both parts and the key against the curve named before it pays.

### Status

The state of a setup at a hub is a JSON object with a `state` field, in lowercase:

| `state` | Other fields | Meaning |
| --- | --- | --- |
| `unpaid` | none | Not paid for: nothing of it is taken. |
| `absent` | none | Paid for, and the hub holds no upload of it. |
| `uploading` | `parts`: array of `"phase1"` and `"phase2"`, in that order, empty if the hub holds neither | The parts the hub holds whole; the others are to be sent. |
| `queued` | none | Both parts held, waiting for the check. |
| `verifying` | none | The transcript is being checked and the keys derived (hours). |
| `testing` | none | The keys are installed and a test statement is being proven under them. |
| `ready` | none | The hub opens contracts under it. |
| `failed` | `reason`: string | Refused for good, and why: no contract opens under it. |

The hub reads the state in this order: no upload of the setup admitted, or the one admitted dropped, is `absent`; a refusal recorded is `failed`; a test proof verified is `ready`; keys installed is `testing`; a transcript verified or being checked is `verifying`; both parts held is `queued`; else `uploading`. An upload that was admitted and kept nothing is `uploading` with no parts, not `absent`. A setup that would be `absent` or `uploading` and is not paid for is `unpaid` instead. `reason` is free text.

### Routes

Every route answers an error with its status and a plain-text reason as the body, not a problem document of [04-hub-api.md](04-hub-api.md); one refusal of a payment also carries a header (step 8 of `POST .../paid`). A success answers 200 with the status above as JSON. A 408 has no body, and a request the HTTP layer refuses (a body too large or too slow, a body that is not the JSON expected) has that layer's own short text. The hub applies these limits before the checks of a route: the body of a `GET` or a `POST` is read first, at most 262,144 bytes (413 beyond) and within 30 seconds, for at most 32 requests of a route at once (a request that finds no place is answered 503 at once, `too many contract requests: retry later`); at most 4 `GET` and 2 `POST` requests are then answered at once, and a request that finds no place within 5 seconds is answered 503 with the same text; a `GET` or `POST` answered later than 300 seconds is cut with 408. At most 8 part uploads run at once, the ninth is answered 503 at once with the same text, and an upload is cut with 408 after 24 hours. **Reference default:** these numbers.

| Route | Method | Body | Answer |
| --- | --- | --- | --- |
| `/v1/contracts/setups/{digest}` | GET | none | The status. |
| `/v1/contracts/setups/{digest}/paid` | POST | A `Release` (JSON, `Content-Type: application/json`) of [05-payments.md](05-payments.md): the spend that pays for the setup. | The status. |
| `/v1/contracts/setups/{digest}/{part}` | PUT | The part's bytes, with a `Content-Length` header. | The status. |

A setup on BLS12-381 has the same three routes under `/v1/contracts/setups-bls12-381/`, with the same bodies, answers, checks, `own_setup_fee` and limits, which the two curves share: the places of a route's requests and of the uploads, the setups pending and the one check at a time. Where a check below says that the hub opens contracts under holders' setups (404), on these routes it is that the hub takes setups on BLS12-381. A spend pays one setup of either curve: at step 8 a spend that paid for a setup of one curve has paid another setup for the other's routes, of the same digest too.

`GET` checks, in order: the digest is 64 hexadecimal digits (400); the hub opens contracts under holders' setups (404). It then answers the status, or 503 if it cannot read what it holds of the setup, or cannot read what it holds of its payment while the setup is `unpaid`, `absent`, `uploading` or `queued` by what else it holds, or holds its whole transcript on a payment used up (step 4 of `POST .../paid`): it does not answer `unpaid` or `queued` then. It takes no signature: any party may ask the status of any digest.

`POST .../paid` checks, in order:

1. The body is a JSON `Release` (a body that is not is answered 4xx by the HTTP layer).
2. The digest is valid (400).
3. The hub opens contracts under holders' setups (404), and takes payments (503, `the hub takes no payment`).
4. If the setup is already paid for, the status is answered at once and nothing is released. The hub takes the payments of a setup one at a time, through step 8: of two spends posted together for one setup, the second finds it paid for. A spend released before it is posted, as the reference wallet's is, has paid its fee whichever is taken: the hub records one, and the other, which it took for nothing, pays for the setup if posted again once it is `unpaid`, unless it paid for another setup or service meanwhile. If the hub cannot read what it holds of the setup or of its payment, or holds the setup's whole transcript on a payment used up (it stopped before it recorded a refusal), it answers 503 and nothing is released.
5. The release decodes under keysets the hub knows, as a spend (400).
6. The spend's public fee exceeds the hub's spending fee for a spend with that many outputs ([04-hub-api.md](04-hub-api.md)) by at least `own_setup_fee` sat (402, `the spend pays the hub {beyond} beyond its fee, {asked} is asked`; 503 if the hub cannot compute its fee). A spend with a lock counts as paying nothing beyond. The hub makes no check of the spend's outputs or of any address: the payment is the public fee, which the hub keeps as income.
7. The hub releases the spend ([05-payments.md](05-payments.md)): 400 if it refuses it, 409 if it was taken as payment for another service of the hub already (a backup's, [17-backups.md](17-backups.md)), with nothing released, 503 if it cannot serve now. A spend the hub released before is released again without effect, unless it paid for another service.
8. The payment is recorded: 409 if this spend paid another setup (`a spend pays one`), or if it paid this setup's check and that check is had (`pay again`); the spend is already released then. These two refusals carry the header `Licash-Spend: used`, and no other answer of the route does. A record of the spend that the hub cannot read, or that is not as the hub writes one, is answered 503 without the header, and nothing is recorded. The record is written for the spend first and for the setup second, so that repeating the same release after a stop completes it. The spend's record is the authority: the setup's counts only while the spend it names is recorded as paying for this setup, its check not had.

The spend is a payment of the holder's notes with a public fee of the hub's spending fee plus `own_setup_fee`, and its release is what the hub takes. The reference wallet pays its notes to itself, and only when the status is `unpaid`.

`Licash-Spend: used` on a 409 says that the spend posted, which the hub released, buys no check of this setup and never will: the holder pays with another spend to have one. A hub MUST NOT set it unless its record of the spend reads so. It is the only answer that says a payment is used up. A 409 without it (step 7, or a hub of a build before the header), any other status, an answer of something between her and the hub, and an answer she does not read whole say nothing of the spend, and the reason in words is for people: she MUST NOT pay this hub again for the setup on any of them, and posts the same spend again later. **Reference default:** the reference wallet makes the payments for a setup under keys of the setup's digest and a count, two at most, whatever the hubs. It posts again a payment it made at this hub before, and makes another for this hub only when a 409 whose reason is UTF-8 text carries exactly one `Licash-Spend` and its value is `used`. Where the hub refuses the first without that and the wallet made a second for this hub before, it posts that one too, and makes no other. A payment the hub gave up for its fee before releasing it paid nothing: the next is made. A payment it made at another hub for the same setup is not posted to this one, and counts among the two: this hub is paid under the key left, if one is.

The hub does not refuse a payment for a setup that is `failed` once its earlier payment is used up: it takes and records it, to no use, since an upload of a `failed` setup is refused.

`PUT .../{part}` checks, in order:

1. The digest is valid, then `part` is `phase1` or `phase2` (400 for either).
2. The hub opens contracts under holders' setups (404).
3. `Content-Length` is present and a size the part may have (400).
4. The hub reads what it holds of the setup and of its payment (503), and the setup is paid for (402).
5. The setup is `absent`, or `uploading` without this part (409 otherwise, naming the state). A hub that already has two setups uploading, queued or verifying answers 503 for a setup it holds nothing of. A hub with less free disk than the part's largest size plus 8 GiB, after the room promised to parts being uploaded, answers 503.
6. No upload of this part of this setup is under way (409).
7. The body is read and written to a file of its own. The part is kept, whole, only if exactly `Content-Length` bytes arrived: more is 400 (`an upload longer than it said`), fewer or a broken connection is 400, and nothing is kept in either case. A part has no resume: it is sent again from its first byte.

The body is not authenticated. A part is bound to the digest in the path only by the check that follows, so a part from any sender that makes the transcript fail uses the payment up.

### The check

When both parts are held, the hub checks the setups it holds one at a time. The hub MUST NOT open a contract under a setup until all of this has passed:

1. The transcript verifies against SP1's circuit (every contribution of both phases, every point in its group), by a program of its own with bounded memory and time.
2. The verifying key the transcript yields is a well-formed key as in [How a setup is named](#how-a-setup-is-named), and its digest is the digest in the path. Otherwise the setup is `failed`, with a reason that starts `its transcript is of another key`.
3. The proving key is derived from the transcript and installed where the hub's prover reads it.
4. A test statement is proven by the hub's own prover under the installed keys and the proof verifies under the verifying key of step 2.

A transcript that verifies is an honest setup of the circuit whatever its holder knows of it, so the holder cannot make a setup under which the hub cannot prove. A check that does not finish (out of time, a crash) is tried again, at most twice in all, and a failed test proof at most three times in all, because the fault may be the hub's; a setup that is still unfinished then is `failed` and its payment is not used up (it stays recorded for the setup). A transcript that does not verify, or is of another key, fails at once, and the payment is used up: the use is recorded for the spend before the refusal is, and a hub that cannot record the use records no refusal. **Reference default:** the checking program of a transcript runs within 12 hours and 64 GB of memory.

### Quote and Open

A holder asks the quote of [08-opening.md](08-opening.md) with the query parameter `setup`, the setup's digest in 64 hexadecimal digits. The setup asked for is that of the curve of the graph the hub quotes. A hub answers 400 if the digest is not valid, if the hub opens none under holders' setups, or if it does not hold the setup `ready`. The reason is free text that names the setup's status (the reference prints its Rust debug form). The quote it answers is made under the hub's terms for such a contract: its `opening_fee_quote` is the hub's fee at its current step plus `own_setup_fee`, and `own_setup_fee` is not multiplied by the step.

The holder names the setup in her Open as its last field: her verifying key, 492 bytes, present only for a setup of her own (an Open of SP1's public setup ends before it). An Open is refused if the key is not well formed, if its digest is the digest of SP1's own key (`SP1's public key, named as her own`), or if the Open is for a contract under the mock authority. The hub's Base then carries $`\mathtt{Recipe.setup} = \mathrm{SHA256}(\mathit{vk} \mathbin{\Vert} \mathit{root})`$ of her key ([07-contract.md](07-contract.md)).

When an Open names a key, the hub checks in this order, after it has checked the signature of the coin and before any other check of the list above: the hub opens contracts under holders' setups and holds this one `ready` (400, as for the quote), and the key bytes are the key it holds under that digest (400, `her setup here is of another key`). The items of the list then run in their order (the room, the cooldown of the deposit and the surcharge, then the cap and blocks against the range under the terms for such a contract), and the quote is checked against those terms: a quote made without `setup` has a smaller fee, is not the hub's quote under these terms, and is answered 409 (`not the hub's quote: ask again`).

### What each side verifies

- The holder, before she garbles for a contract, checks that the Base names the setup she chose: `Recipe.setup` equals the digest of her key when her Open carries one, and the digest the holder trusts for SP1's otherwise ([07-contract.md](07-contract.md)).
- The hub MUST NOT release a payment for a spend that pays less than `own_setup_fee` beyond its fee, MUST take a payment for one setup only once, MUST refuse a spend as the payment for a setup once it was taken as payment for another service of the hub, and MUST NOT take an upload before it is paid.
- The hub MUST keep the keys of a `ready` setup for as long as a contract opened under it can still need a proof, and MUST NOT mark a `ready` setup `failed`: its proofs cannot be made otherwise.

### What the hub charges

A holder pays twice. First `own_setup_fee` sat once for the check of a setup, by the spend of `POST .../paid`: one spend pays one setup, and one payment buys one verdict, so a transcript the check refuses uses the payment up and the next try is paid again. Then the same sum again in the opening fee of each contract opened under it, as above. **Reference default:** an operator sets `own_setup_fee`; the check takes a large machine for over an hour.

### How long a setup is kept

A `ready` setup is kept for good. A `failed` setup keeps its refusal and loses its transcript and the keys derived from it (a setup refused for a failed test proof keeps its installed keys, for the operator to try again), and no contract opens under it. An upload of a setup that made no progress for a while is dropped whole and the setup is `absent` again: the payment stays, and the same payment pays for the upload sent again. **Reference default:** 72 hours of no progress for an upload that holds a part, 6 hours for one that holds none (it takes one of the two places the hub has for setups not yet checked).

## Closing together

**Reference:** `apps/contracts/src/lib.rs` (`FOLD`, `FOLD_CLAIM`, `FOLD_SIGN`, `FoldAsk`, `FoldOffer`, `fold_ask_digest`, `fold`, `signed_vsize`, `NOTES_REFUSED`), `apps/contracts/src/hub/dispute.rs` (`Openings::offer_fold`, `offer_fold_claim`, `sign_fold`, `asked_by_her`, `standing`, `fold_fee`, `pays_hub`), `apps/contracts/src/hub/fold.rs` (`Claim`, `FoldLedger`), `apps/contracts/src/hub.rs` (router limits, `offer_fold`, `offer_fold_claim`, `sign_fold`), `crates/licash-hub/src/claims.rs` (`Hub::fold_claimable`, `Hub::claim_for_fold`), `apps/contracts/src/holder/fold.rs` (`close_once`), `apps/contracts/src/holder/recovery.rs` (`fold_claim`, `take_for_fold`, `fold_by`), `crates/licash-wallet/src/fold.rs` (`plan`, `claim_fold_notes`), `lichen-contract` at the pinned revision (`Core::fold`, `Fold`), `lichen-btc` (`musig`)

A holder who still has her contract open can close it together with the hub instead of recovering alone. The contract's output is spent on its key path by both parties' signature, in one transaction (the fold) that pays the holder her claim on her notes at the hub and her reserve back, if the Base has one, and the hub the rest of the collateral less the fee. The holder gets her claim at once and without a dispute, a request on Bitcoin, windows or proofs; the hub gets its collateral back at once and proves nothing. The contract then ends: the hub treats any key-path spend of the contract output as the fold. The holder keeps her recovery on Bitcoin ([10-recovery.md](10-recovery.md)) for a hub that does not answer.

### The closing transaction

The fold is built identically by both parties from the Base and the funding transaction F of the contract ([07-contract.md](07-contract.md)), by Lichen's cooperative close. Let $`b`$ be the amount of the claim in satoshis (0 for a close without a claim), `reserve_alice` and the dust limit (330 sat) the Base's, and `fee` the fee the hub offered.

| Part | Value |
| --- | --- |
| Version | 2 |
| Locktime | 0 |
| Input | One: the contract output `F:0`, sequence `0xfffffffd`, spent on its key path. Its prevout is the output of F at index 0, whose value is $`V_{\mathrm{max}}`$ plus both reserves. |
| Output 1 | $`b + \mathit{reserve\_alice}`$ sat to the holder's payout script, the one of her party in the Base. Left out when it is 0. A value above 0 and below dust is refused. |
| Output 2 | The contract output's value less output 1 less `fee`, to the hub's payout script, the one of its party in the Base. Left out when below dust. |
| Witness | One element, a 64-byte BIP340 signature, sighash type `SIGHASH_DEFAULT`. |

$`b`$ MUST NOT exceed $`V_{\mathrm{max}}`$, the cap of the contract, and a claim never does. The fee is taken from the hub's output alone: the holder's output does not depend on it. A fold is refused (so neither party builds it) if output 1 would be above 0 and below dust, if it would have no output, or if the fee exceeds what is left for the hub. The Base's `close` script and fee ([07-contract.md](07-contract.md)) belong to the default at the close height, not to the fold. The contract output's key is the BIP327 aggregate of the two payment keys, each x-only key read as the point with even y, holder first and the hub second, in that order and not sorted, tweaked as BIP341 tweaks an internal key with the merkle root of the contract output's script tree.

### Routes and bodies

| Route | Method | Body | Answer |
| --- | --- | --- | --- |
| `/v1/contracts/openings/{id}/fold/claim` | POST | The ask (below) followed by her 64-byte signature. | `FoldOffer`. |
| `/v1/contracts/openings/{id}/fold` | POST | Her nonce (66 bytes) followed by her 64-byte signature: a close without a claim. | `FoldOffer`. |
| `/v1/contracts/openings/{id}/fold/sign` | POST | Her partial signature (32 bytes), then, for a fold asked at `/fold/claim`, the filing of her claim. | The signed fold, in Bitcoin consensus serialization with its witness. |

`{id}` is the contract's id, 64 hexadecimal digits. Bodies are binary. The hub reads at most 262,144 bytes of a body (413 beyond), within 30 seconds, at most 32 at once, and answers at most 2 requests of a route at once (a request that finds no place within 5 seconds is answered 503, `too many contract requests: retry later`) and within 300 seconds (408). **Reference default:** these numbers.

The ask of `/fold/claim` (`FoldAsk`), integers big-endian:

| Field | Size | Value |
| --- | --- | --- |
| `nonce` | 66 | Her public MuSig2 nonce (BIP327, two points of 33 bytes). |
| `amount` | 4 | `u32`, the claim in satoshis, from 1 to the cap. |
| `count` | 2 | `u16`, the number of notes, from 1 to 64. |
| `notes` | 64 each | `count` note identities $`P \mathbin{\Vert} Q`$ ([02-notes.md](02-notes.md)), no two alike. |

A reader MUST refuse bytes that continue past the last note. The `FoldOffer` answered (`FoldOffer`) is 74 bytes:

| Field | Size | Value |
| --- | --- | --- |
| `nonce` | 66 | The hub's public MuSig2 nonce. |
| `fee` | 8 | `u64`, the fee of the fold in satoshis, taken from the hub's output. |

The body of `/fold/sign` has no length field: the first 32 bytes are her partial signature (a BIP327 partial, a scalar, 32 bytes big-endian) and the rest, which may be empty, is the filing of her claim, defined in [09-claim.md](09-claim.md) in the format of the Base's graph.

### What is signed

Two signatures are made, by the holder's payment key (the x-only key of her party in the Base) and the hub's.

**The ask.** The holder signs each ask with a BIP340 signature ([01-primitives.md](01-primitives.md)) by her payment key over:

```math
\mathrm{TH}(\texttt{"licash/contracts/fold-ask/v1"}, \mathit{id}, \mathit{route}, \mathit{asked})
```

$`\mathit{id}`$ is the contract's id as 32 bytes. $`\mathit{route}`$ is the ASCII bytes of the route constant with the text `{id}` left in it as written, not the path requested: `/v1/contracts/openings/{id}/fold` or `/v1/contracts/openings/{id}/fold/claim`. $`\mathit{asked}`$ is the body without its last 64 bytes, which are the signature. The hub verifies it before it does any other work for the request, so that no one else replaces the fold offered to her or has one made. The signature also covers the route, so an ask for one route is not an ask for the other.

**The fold.** Both sign the key-path sighash of BIP341 of the fold's input 0 (one input, so the prevout is the contract output alone, no annex), with `SIGHASH_DEFAULT`, by MuSig2 as BIP327 specifies it: the message is that 32-byte sighash, the signature is the aggregate of the two partial signatures under the tweaked key above, the nonces aggregated in the order holder, hub. A signer whose payment key has an odd y signs with its secret key negated, so that it signs for the even-y point the aggregation used. The result is the one 64-byte witness element and verifies under the contract output's taproot output key.

### The exchange

1. The holder asks, with a fresh nonce: `/fold/claim` with her claim, or `/fold` with none.
2. The hub offers its nonce and fee, and keeps the offer in memory for this contract, replacing any earlier one. It does not retire any note yet.
3. The holder builds the fold with the offered fee and her $`b`$, computes her partial signature, and sends it (and the filing of her claim) to `/fold/sign`. This is the last step she controls: from it the hub may sign and broadcast.
4. The hub verifies her partial signature, takes its offer out, checks and retires the notes of her claim, adds its partial signature, aggregates, broadcasts the fold, and answers it.

### The claim and its settlement

A close with a claim pays the holder `amount` satoshis out of the contract's collateral for the notes it names, which the hub retires before it signs. The notes of the claim are settled notes of the Base's keyset ([02-notes.md](02-notes.md)). The filing carries no source, no activation and no item but settled notes: a lock or a fallback is left to a close on Bitcoin.

At `/fold/claim` the hub requires: `amount` above 0 and not above the cap; each of the notes an identity of two valid x-only keys; no note twice; and that its ledger holds nothing against any of the notes, that is, none is spent, none is shown spent by a lock, and none is claimed by another contract. The ledger is only read at this step, so a note this contract claimed in another claim is not refused here, and is at `/fold/sign`.

At `/fold/sign`, once her partial signature has verified, the hub checks the filing in this order: it parses as a filing of the Base's format under its keyset, limited to the Base's `max_authorizations`; its claim amount is `amount`; it has no source or activation and only settled items; the notes it names are exactly the notes asked; the notes are worth at least `amount`, their total in msat floored to whole satoshis; and the claim is owed in full by the decision of [10-recovery.md](10-recovery.md) taken with no evidence, with no reason it is ineligible. It then retires the notes in its ledger, all or none and in one step, refusing (400, `her notes`) any note that is spent, shown spent by a lock, or claimed by another contract or by this contract in another claim: each is recorded as claimed by this contract under this claim, so that no spend of it is released afterwards, and a claim recorded already is a claim recorded again without effect. It records that the fold pays `amount` satoshis. The hub issues no note for a claim: the holder is paid on Bitcoin, in output 1 of the fold.

The claim covers whole satoshis, so a close loses the sub-satoshi part of the total of the notes, and it loses every note that is worth more than what the claim leaves of the cap: a note is retired whole and paid for what the claim has room for. A hub accepts such a claim, since only the sum above is checked. **Reference default:** the reference wallet never names a note that would lose value. It names notes of the Base's keyset, each worth at least 1,000 msat, whose values each rounded up to whole satoshis add up to the cap at most, at most the Base's limit of notes (at most 64) and of the greatest sum, the fewest notes among equal sums; and it sets `amount` to the notes' total floored to whole satoshis, capped. When a payment of its notes to itself would give a larger claim, or, unless its notes are already one note made by such a payment, would give at least the claim less the payment's fee rounded up to the satoshi, it first makes that payment ([05-payments.md](05-payments.md)): it gives one note of exactly the claim (the cap in whole satoshis if the notes cover it) and the rest as change, and is made only when the hub's fee for it is at most 10 sat and 1% of the claim; the claim then names that note.

### Checks before signing

The hub, at `/fold/claim` and `/fold`, in order:

1. The id is 64 hexadecimal digits, and the body has a signature (at least 64 bytes) (400).
2. The contract exists, is not given up and is signed (400).
3. The signature is valid for the ask under the holder's payment key (400, `not her signature of the fold asked`).
4. For `/fold/claim`: the ask decodes, with a count from 1 to 64 and no trailing bytes (400). On both routes, the nonce is a valid public nonce (400).
5. The contract's output is unspent, in a block or in the mempool (400, `its contract output is spent, or not yet funded`).
6. For `/fold/claim`: the ledger answers claims for folds (503), the claim is as in the previous section (400; a refusal by the ledger starts with `her notes`, the text `NOTES_REFUSED`).
7. The fold can be built: output 1 is not dust (400).
8. The hub's output of the fold, with the fee, is above dust: else 503, `fees too high to fold now: later`.

The fee is that of the size, in virtual bytes, of the fold built with a zero fee once signed (a witness of one 64-byte element) at the fee rate the hub's node estimates for a 6-block target, at least 1 sat/vB, and 2 sat/vB when the node gives no estimate. **Reference default:** that rate. A holder MUST refuse an offer whose fee is below the size in virtual bytes of the signed fold (1 sat/vB, the least a node relays).

The hub, at `/fold/sign`, in order, after the route limits: the body has at least 32 bytes (400); a fold was offered for this contract and not replaced or taken (400, `no fold offered: POST a nonce first`); the contract's output is unspent (400); the partial signature verifies for the holder's payment key with her nonce among the two offered (400, `her partial signature`; the offer stays, for her to sign again). The offer is then taken out, whatever follows. Then a body past the partial of a fold asked without a claim (400, `a fold asked without a claim takes none`); for a fold with a claim, the filing and the ledger as above (400, `her claim` or `her notes`; 503 if the ledger holds no claims). Last the hub signs and broadcasts; a failure to sign is 503, and a failure to broadcast is no failure of the request: the answer is the signed fold all the same.

The holder, before she sends her partial signature, MUST: build the fold herself from her own copy of the Base and funding, so as to pay herself $`b + \mathit{reserve\_alice}`$ to her own payout script, and sign the sighash of that transaction and no other; check the offer is 74 bytes and its nonce a valid public nonce; check its fee is at least the signed fold's size in virtual bytes (1 sat/vB); and SHOULD keep her claim and the fold's txid before the partial leaves her (the reference does, so that it counts the contract as closed and watches for that txid). After the answer she MUST check it is a transaction with the txid of the fold she signed and a valid witness for the sighash under the contract output's key, and she then broadcasts it herself. The txid does not depend on the witness, so it is known before the hub signs.

**Reference default:** the reference holder also closes together only while the chain's tip is below the contract's close height, F is buried, the notes she funded the contract with are received, and no lock owed to her depends on the contract; it names no notes while an earlier fold of this contract that paid no claim may still confirm; and it does not take notes for a claim in the last blocks in which a close on Bitcoin can still file the claim (the last height her request may confirm at, less a twelfth of a day's blocks), because the hub has retired them by then and only that close can still pay them.

### Refusals and repeats

All statuses are with a plain-text reason.

| Request | Answer | When |
| --- | --- | --- |
| Any | 400 | A check above failed that is not 503. |
| Any | 413, 408, 503 | A limit of [Routes and bodies](#routes-and-bodies). |
| Any | 503 | The hub cannot serve now: a store or node fault, fees too high to fold, no ledger for claims. |
| `/fold`, `/fold/claim` again | 200 | A new offer with a new hub nonce, replacing the earlier one: her signature on the earlier offer's fold no longer verifies, 400. |
| `/fold/sign` again after the fold was signed | 400 | `no fold offered`: the offer was taken. The holder asks again, with a fresh nonce. |
| `/fold/sign` with a filing the ledger refuses | 400 | `her notes`: the offer is taken, nothing is retired, nothing signed. |

Her notes asked again with the same claim are accepted. A claim of notes the ledger holds against (400, `her notes`) is answered by asking the hub's inquiry ([05-payments.md](05-payments.md)) for evidence on the notes, dropping those it proves spent, and asking again with the rest, as the reference wallet does.

The hub keeps an offer in memory only and uses its secret nonce at most once: a restart of the hub loses the offer, and `/fold/sign` then answers 400 until she asks again.

### When the hub stops midway

Before the holder sends `/fold/sign`, nothing is irrevocable: she may give the close up, and the notes of her claim return to her balance. After she has sent it, the hub may sign and broadcast the fold whatever it answers, so she counts the contract as closed. If she gets no answer or an unusable one she asks again with a fresh nonce for a fold of the same claim (the hub retires a claim recorded already again without effect, and refuses the same notes under another claim), and she watches Bitcoin for any fold she has signed, which pays the same whichever of them confirms. If no fold is on Bitcoin by the height the close on Bitcoin must start for her claim to be filed in time, she starts it and files the same claim ([10-recovery.md](10-recovery.md)): the hub has retired the notes of the claim and pays it there as ever.

## Limits

**Reference:** `apps/contracts/src/hub.rs`, `apps/contracts/src/lib.rs` (`MAX_BODY`), `crates/licash-contract/src/lib.rs` (`MAX_INSTANCES`)

Protocol: at most 128 instances, and a holder garbles only when $`0 < \mathit{kept} < \mathit{instances}`$; at most 64 funded outputs of an Open (and at most `max_authorizations`); at most 16 in a FundedAsk; envelope and frame lengths are `u32`.

**Reference defaults** of a hub (a client can meet them, and a hub of another implementation may differ):

| Limit | Value |
| --- | --- |
| Body of the Open request | 1 MiB |
| Body of a step (Commit, Opened, Consent, Funded) | 16 MiB |
| Body of an Instance upload | 64 MiB (an instance is about 25 MB on BN254 and 66 MB on BLS12-381, whose upload leaves 1,464,453 bytes of it) |
| Body of a request about a contract once open (fold, evidence, proof) | 256 KiB |
| Time to read a request's body | 300 s (an Instance: 60 s without a byte, 30 min in all, 45 min on BLS12-381) |
| Time the hub waits for a step before answering 202 | 20 s |
| Quotes answered at once | 2 |
| Opens and steps read at once | 16 and 12, answered 2 at once |
| Instance uploads at once | 6 in all, 3 for one opening |
| Openings under way | 16 |
| Openings signed and not funded | 16 |
| Live contracts | 32 |
| Garbling or checking steps at once | 1 |
