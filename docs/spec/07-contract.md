# The recovery contract

This chapter specifies the recovery contract: its terms (the Base and its digest), the parameters in them and the bounds the Base enforces, the keys each party binds, the transactions on Bitcoin that Licash defines and the ones it takes from Lichen, how each ending pays, who pays the fees, and the graph versions. Read [01-primitives.md](01-primitives.md) and [02-notes.md](02-notes.md) first. How a holder and a hub agree on a Base and fund the contract is [08-opening.md](08-opening.md), the claim a holder files is [09-claim.md](09-claim.md), the recovery in time is [10-recovery.md](10-recovery.md) and the hub's statement and its programs are [11-statement.md](11-statement.md). Test vectors for this chapter are in [vectors/07-contract.json](vectors/07-contract.json), in the format of [vectors/README.md](vectors/README.md).

**Curves.** A contract is on one of two pairing curves, by its graph id: BN254 for every id up to 24, and BLS12-381 for id 26, which keeps the rules of 24. No graph has id 25. The curve is that of the hub's proof, of the garbled instances and of the hub's key for $`\pi_1`$. Bitcoin's keys and signatures are on secp256k1 on both, `graph_version` is 3 on both, and both use the same programs. BLS12-381 contracts are experimental and not for production: SP1's Groth16 wrapper on BLS12-381 is an open pull request (succinctlabs/sp1#3086, pinned by commit in `sp1/host`), there is no public trusted setup for it yet, hubs accept graph 26 only with mock proofs (but in an experiment on regtest alone, `--contracts-experimental-bls12-381` given to both hub and holder, under the genuine programs and her own setup), and the modified garbling has had no external audit. BN254 contracts are unchanged.

## Overview

**Reference:** `crates/licash/src/base.rs` (`Base`, `Parts`), `crates/licash-contract/src/graph.rs` (`build`, `Spec`, `HubProves`), `crates/licash-contract/src/lib.rs`

A recovery contract is one Bitcoin output, funded by one transaction `F` (vout 0), between a holder (a wallet) and a hub. It lets the holder recover, on Bitcoin and without the hub's help, the value of her notes at the hub up to a cap. The hub answers her claim with what it says she is owed, and must prove it in a proof of its statement if she contests ([11-statement.md](11-statement.md)); a false assertion on Bitcoin is answered by the holder's challenge, which uses the instances she garbled when the contract opened. A hub that fails to assert or to answer in time forfeits its reserve to her; a hub that only fails to respond pays her claim and keeps the rest of its reserve (see [Endings](#endings)).

- **The cap** (`cap`) is the most a claim may ask, in whole satoshis. The contract output holds the pool, which is $`2^{\mathit{bits}} - 1`$ satoshis, or `cap` when the cap is larger, plus both reserves.
- **The holder's deposit** (`deposit_units`, her part of the pool) is what she funds of the contract: the hub issues it back to her as notes once `F` is buried ([08-opening.md](08-opening.md)). The rest of the pool is the hub's collateral.
- **The hub's reserve** (`reserve_hub`) is forfeited to the holder when the hub fails to assert or to answer a challenge in time. **The holder's reserve** (`reserve_alice`) pays for her forced close; from graph id 18 she has none.
- **The deposit coin** is the Bitcoin coin of the holder that `F` spends. The Base names it by outpoint.
- **The graph** is the tree of pre-signed transactions that follows `F`. Licash defines its front (the holder's request and publication, the hub's response and disclosure, the holder's contest) and Lichen defines everything after it (the hub's assertion, the holder's challenge and the two endings).

```text
F, output 0: the contract output
(key path: both payment keys, MuSig2; leaves: default, request)
├─ default (after close_height)                      hub (and the holder's reserve
│                                                    before graph 18)
├─ fold (key path, both sign)                        cooperative close
└─ request (holder: b, E)                            slot S1 (publish / reclaim),
                                                     anchor, purse
   ├─ request_timeout (after w_H)                    holder: b
   └─ respond (hub: b')                              slot S2 (disclose), anchor
      ├─ respond_timeout (after w_X)                 holder: b'
      └─ contest (holder)                            anchor
         ├─ contest_timeout (after w_A)              holder: b
         └─ assert (hub: pi_1)                       anchor
            ├─ success (after Delta_2)               holder: b'
            └─ challenge_assert (holder: reveal)     anchor
               ├─ wrongly_challenged_k (hub: msg_k)  holder: b'
               └─ failure (after Delta_1)            holder: b
```

Here $`b`$ is what the holder claims and $`b'`$ what the hub says she is owed, both in whole satoshis; $`E`$ is the digest of her claim ([09-claim.md](09-claim.md)). The keys in the graph are the two parties' keys, the holder's one-time keys for $`b`$ and $`E`$ and her claim key, and the hub's one-time keys for $`b'`$ and $`\pi_1`$ with its adaptor keys ([Keys](#keys)).

### What is Lichen's

The construction below Licash's own transactions is specified by reference to [Lichen](https://github.com/lichenbtc-org/lichen) at the revisions `crates/licash-contract/Cargo.toml` pins (and `crates/licash-statement/Cargo.toml`, for the SP1 guests), and is not restated here:

| Revision | Crates it provides |
| --- | --- |
| `lichen` at `eaaffc00bf6a3aa7b7538559e1c7dc28a27a7c6d`, on the host | `lichen-contract` (`crates/contract`), `lichen-babe` (`crates/babe`), and `lichen-payout` (`crates/payout`, re-exported as `lichen_contract::payout`) |
| `lichen` at `9689ec5bb10187a167119ce7f08bae1dad50e978`, in the SP1 guests | `lichen-payout`, the same source as on the host |
| `lichen-btc` at `d7d2de04f7f8d51b44f61a68c7e1789f36502071` | `lichen-btc` (taproot trees, transactions, MuSig2, sighashes), `lichen-wots` (Winternitz one-time signatures with HASH160 chains) |

`crates/licash-contract/Cargo.toml` takes that `lichen` revision from a local `file://` source, an arrangement of the experimental BLS12-381 work: no build outside the machine that holds it, CI's included, can fetch it until the revision is published in Lichen's repository.

An implementation MUST build the same scripts, trees and transactions as those revisions for the items this chapter names. What each section delegates, by Lichen item:

| Delegated | Lichen item |
| --- | --- |
| The contract output's tree, the `default` leaf and transaction, the fold, a link's floor and anchor, the pre-signed transaction and its signatures | `lichen_contract::{Core::tree, Core::default_tx, Core::fold, Core::link_extra, default_leaf, anchor_tree_for, Presign, FLOOR_RATE, ANCHOR, POST_CSV}` |
| The meaning of a signed word, its outputs, its amount | `lichen_payout::Payout` (`word`, `amount`, `count`, `paid_bits`) |
| The outputs and leaves of a payout | `lichen_contract::{payout_less_signed, bit_leaf_signed, equiv_b_leaf_signed, reserve_leaf_signed, bit_tree_signed, reserve_tree_signed, default_outputs}` |
| The chain of links, a link's leaf, the tail (`assert`, `challenge_assert`, `wrongly_challenged_k`, the two endings after them) | `lichen_babe::graph::{Graph, Front, FrontLink, Tail, Pi1, link_leaf}` |
| Winternitz and Lamport verification in script, the adaptor signatures of `challenge_assert`, the garbled circuits, the cut-and-choose | `lichen_wots`, `lichen_babe::{garble, gadget, we, setup, vsss, reveal, opening}` |

**On BLS12-381** (`lichen_babe::bls12_381`) the garbling differs from BN254's, and an implementation of graph 26 MUST follow it:

- The gates check that $`\pi_1`$'s coordinates are below the base field's prime and satisfy the curve equation, not that the point is in $`\mathbb{G}_1`$, which keeps a subgroup check out of the circuit. An input that fails computes on the generator instead.
- The scalar $`r`$ is garbled as the integer $`h_{\mathrm{eff}} \cdot s`$, with $`s = r / h_{\mathrm{eff}}`$ modulo the order of $`\mathbb{G}_1`$ and $`h_{\mathrm{eff}} = 1 - z = \texttt{0xd201000000010001}`$: 319 bits where $`r`$ alone is 255. $`h_{\mathrm{eff}}`$ erases every component of a point outside $`\mathbb{G}_1`$, so such a point counts as its $`\mathbb{G}_1`$ part. With $`r`$ below the order, $`r \cdot \pi_1`$ would reveal $`r`$ modulo the cofactor.
- The masks $`\rho_i`$ are drawn from the whole curve, uniform subject to $`\sum 2^i \rho_i = O`$. A mask in $`\mathbb{G}_1`$ would vanish from $`q \cdot Q_i`$ ($`q`$ the order of $`\mathbb{G}_1`$) under a $`\pi_1`$ with a component of small order, and the hub would read $`r`$ bit by bit.
- The points that are decoded whole, $`\pi_2`$, $`\pi_3`$ and the verifying key's, are refused outside their subgroups.
- Each instance draws a 32-byte salt, the first bytes of the instance as sent and part of what its commitment hashes. Every hash of the garbling begins with the tag `lichen/babe/bls12-381/` and its kind (`and`, `dre`, `input`, `instance`, `we`), and the first three take the salt after it, so that no two instances, of one contract or of two, hash the same input, and none hashes one of BN254's. A shift of the arithmetic part is 96 bytes of its hash reduced modulo the base field's prime, where BN254 reduces 64.

## The Base

**Reference:** `crates/licash/src/base.rs` (`Base`, `Parts`, `BASE_TAG`, `MAX_BASE_BYTES`, `Base::new`, `Base::to_bytes`, `Base::from_bytes`, `Base::digest`, `Base::check`, `Base::fundable_at`), `crates/licash/tests/base.rs`

The Base is the contract's terms: everything both parties agree on before they sign the graph. Every claim binds its digest, and so does the hub's statement ([09-claim.md](09-claim.md), [11-statement.md](11-statement.md)). It contains no secret.

### Bytes

All integers are big-endian. The fields are in this order, and no other order is valid.

| Field | Size | Value |
| --- | --- | --- |
| `tag` | 12 | `LICASH-BASE\x08` |
| `nonce` | 32 | The opening's id: 32 bytes chosen fresh by the holder, not all zero. |
| `claim_key` | 32 | x-only key authorizing the publication of the holder's claim. |
| `keyset` | $`4 + 206`$ | $`\mathrm{blob}`$ of the hub's note keyset bytes ([02-notes.md](02-notes.md), `LICASH-KS\x07`). |
| `deposit` | 36 | The deposit coin's outpoint: the txid in Bitcoin's serialization order, then the vout as $`\mathrm{LE32}`$. |
| `cap` | 4 | `u32`, whole satoshis. |
| `holder` | $`96 + \mathrm{blob}`$ | A party: `funding` (32, x-only), `payment` (32, x-only), `delayed` (32, x-only), `payout_script` ($`\mathrm{blob}`$). |
| `hub` | $`96 + \mathrm{blob}`$ | A party, as the holder. |
| `id` | 4 | `u32`, the graph id ([Graph versions](#graph-versions)). |
| `unit_sats` | 8 | `u64`. |
| `bits` | 1 | `u8`. |
| `low_bits` | 1 | `u8`. |
| `deposit_units` | 4 | `u32`. |
| `close_height` | 4 | `u32`, an absolute block height. |
| `reserve_alice` | 8 | `u64`, satoshis. |
| `reserve_hub` | 8 | `u64`, satoshis. |
| `to_self_delay` | 2 | `u16`, blocks. |
| `commit_fee` | 8 | `u64`, satoshis. |
| `presign_fee` | 8 | `u64`, satoshis. |
| `dust` | 8 | `u64`, satoshis. |
| `delta` | 2 | `u16`, blocks. |
| `delta_prime` | 2 | `u16`, blocks. |
| `deadline_margin` | 4 | `u32`, blocks. |
| `request_height` | 4 | `u32`, an absolute block height. |
| `response_window` | 2 | `u16`, blocks ($`w_H`$). |
| `publication_window` | 2 | `u16`, blocks ($`k`$). |
| `contest_window` | 2 | `u16`, blocks ($`w_X`$). |
| `assert_window` | 2 | `u16`, blocks ($`w_A`$). |
| `challenge_window` | 2 | `u16`, blocks ($`\Delta_2`$). |
| `answer_window` | 2 | `u16`, blocks ($`\Delta_1`$). |
| `graph_version` | 4 | `u32`, the recipe's graph version ([Graph versions](#graph-versions)). |
| `program` | 32 | The verifying key hash of the hub's statement program. |
| `setup` | 32 | The digest of the Groth16 setup its proofs verify under. |
| `instances` | 2 | `u16`, the garbled instances the holder makes. |
| `kept` | 2 | `u16`, those the hub keeps. |
| `checkpoint` | $`4 + n`$ | $`\mathrm{blob}`$ of the checkpoint bytes ([11-statement.md](11-statement.md)), at most 256 bytes. |
| `funding_depth` | 4 | `u32`, blocks. |
| `work_depth` | 4 | `u32`, blocks. |
| `max_headers` | 4 | `u32`, headers. |
| `max_transaction_bytes` | 4 | `u32`. |
| `max_publication_bytes` | 4 | `u32`. |
| `max_authorizations` | 4 | `u32`. |
| `max_source_inputs` | 4 | `u32`. |
| `max_rate_sat_per_kvb` | 8 | `u64`, satoshis per 1,000 vB. |
| `opening_fee_quote` | 8 | `u64`, satoshis. |
| `holder_wots` | 32 | The digest of the holder's request keys ([Keys](#keys)). |
| `funded` | 32 | The root of the holder's funded outputs ([Keys](#keys)). |
| `close_script` | $`4 + n`$ | $`\mathrm{blob}`$: where the default close returns the holder's reserve. |
| `close_fee` | 8 | `u64`, satoshis: what the hub keeps of that reserve for the swap. |

The two parties are written one after the other, the holder first. Every $`\mathrm{blob}`$ here is $`\mathrm{BE32}(\mathrm{len}) \mathbin{\Vert} \mathit{bytes}`$: a `payout_script` and the `close_script` are at most 10,000 bytes, the `keyset` blob at most 4,096 (a keyset is 206 bytes) and the `checkpoint` blob at most 256. The fixed part is 810 bytes: it counts the 206 bytes of the keyset and the 4-byte length of each of the five $`\mathrm{blob}`$s. The size is 810 bytes plus the checkpoint bytes, plus the two `payout_script`s and the `close_script`; the total MUST NOT exceed 128,000 bytes (`MAX_BASE_BYTES`), checked before anything is parsed.

The digest is $`D = \mathrm{TH}(\texttt{"licash/base/v8"}, \mathit{bytes})`$: $`\mathrm{SHA256}`$ of the 14 ASCII bytes `licash/base/v8` followed by all the Base's bytes, the tag included. Changing any field changes $`D`$.

### What a reader MUST refuse

A reader MUST refuse a Base that fails any rule below. The first group is of the bytes, in the order the reference reads them; the second is of the terms, in the order the reference checks them, and is the same whether the Base was read or built. A rule that two parties apply differently makes them sign different contracts.

Bytes:

1. More than 128,000 bytes.
2. A tag that is not `LICASH-BASE\x08`. A tag with the same first 11 bytes and a smaller last byte is a Base of notes in denominations, which this version does not read; a larger one is of a later release; any other is no Base. Fewer than 12 bytes is truncated.
3. A field cut short by the end of the bytes; a $`\mathrm{blob}`$ whose length exceeds its limit above (refused when its length is read); a `keyset` or a `checkpoint` that does not decode (refused when that field is read).
4. Any byte after `close_fee`.

Keys and identity:

5. `claim_key` and each party's `funding`, `payment` and `delayed` MUST be valid x-only keys ([01-primitives.md](01-primitives.md)), checked in this order: `claim_key`, then the holder's three, then the hub's three.
6. `nonce`, `holder_wots` and `funded` MUST NOT be all zero, and the first 32 bytes of `deposit` (its txid) MUST NOT be all zero. `deposit_units` MUST be at least 1 and at most `cap`. The two parties' `payment` keys MUST differ. `cap` MUST NOT be 0.
7. Each `payout_script` MUST be 2 to 10,000 bytes.

Reserves and the default close:

8. If the graph id is below 18 ([`SLIM_FROM`](#graph-versions)): `close_script` MUST be 2 to 10,000 bytes, MUST differ from the holder's `payout_script`, and $`\mathit{reserve\_alice} - \mathit{close\_fee}`$ MUST be at least `dust` (so `close_fee` is at most `reserve_alice`). From graph id 18: `reserve_alice` MUST be 0, `close_script` MUST be empty and `close_fee` MUST be 0.

The pool:

9. `bits` MUST be 1 to 32 and `low_bits` MUST be below `bits`. The rest and the pool MUST be valid ([The pool and the rest](#the-pool-and-the-rest)), and $`\mathit{pool} + \mathit{reserve\_alice} + \mathit{reserve\_hub}`$ MUST NOT exceed 2,100,000,000,000,000 satoshis.

Graph terms (the reference checks these together):

10. `unit_sats` MUST be 1 (a unit is a satoshi) and `dust` MUST be 330. $`2^{\mathit{low\_bits}}`$ MUST be at least `dust`, so `low_bits` is at least 9 and, with rule 9, `bits` is at least 10.
11. Below graph id 18, `reserve_alice` MUST be at least `dust`. `reserve_hub` MUST be at least `dust`.
12. `to_self_delay`, `delta`, `delta_prime` and `deadline_margin` MUST be above 0.
13. `publication_window` MUST be above 1; `response_window` MUST be above $`\mathit{publication\_window} + 1`$; `assert_window` MUST be above $`\mathit{work\_depth} + 1`$; `contest_window`, `challenge_window` and `answer_window` MUST each be above 1.
14. `request_height` MUST be above the checkpoint's height, and `close_height` MUST be below 500,000,000 (a height, not a time).
15. $`\mathit{request\_height} + \mathit{response\_window} + \mathit{contest\_window} + \mathit{assert\_window} + \mathit{challenge\_window} + \mathit{answer\_window}`$ MUST NOT exceed `close_height` (and MUST NOT overflow `u32`): no window after the latest request outlasts the close. The publication window runs inside the response window and is not added.

Fees:

16. `commit_fee`, `presign_fee`, `opening_fee_quote` and `max_rate_sat_per_kvb` MUST each be at most 2,100,000,000,000,000, and `max_rate_sat_per_kvb` MUST NOT be 0.

Chain terms:

17. `max_headers` MUST NOT be 0, and $`\text{checkpoint height} + \mathit{max\_headers}`$ MUST be at least $`\mathit{request\_height} + \mathit{response\_window} + \mathit{work\_depth}`$, so that the header budget reaches the work on the latest possible response. `funding_depth` and `work_depth` MUST each be between 1 and `max_headers`.

Limits:

18. `max_transaction_bytes` MUST be 60 to 4,000,000; `max_publication_bytes` MUST be at least 1 and at most `max_transaction_bytes`; `max_authorizations` MUST be at least 128 (the most inputs of a spend, 64, plus the most items of a claim, 64); `max_source_inputs` MUST be at least 1.

Recipe:

19. `graph_version` MUST be 3. `program` and `setup` MUST NOT be all zero. `kept` MUST be at least 1 and below `instances`.

The Base's validation bounds `id` only by being any `u32`: a Base of a graph id that the reference does not build is still a valid Base ([Graph versions](#graph-versions)).

### What a party MUST check before it garbles or funds

A party MUST also check, on the Base it agreed, in this order: that `program` is the program it trusts for the graph id ([The program of each id](#the-program-of-each-id)), that `setup` is the Groth16 setup it trusts ([11-statement.md](11-statement.md) names the programs), and that `F`, confirmed at the chain tip of the day, still lets the holder request in time (`Base::check`). A program that accepts anything, or a setup whose secret someone knows, lets the hub void any claim. The time check is that $`\mathit{tip} + \mathit{funding\_depth} + \mathit{to\_self\_delay} + \mathit{deadline\_margin}`$ MUST NOT exceed `request_height` (and MUST NOT overflow): the funding buried, then the delay of the first link, with the margin to spare.

### The pool and the rest

**Reference:** `crates/licash/src/base.rs` (`Parts::rest`, `Parts::pool`, `Parts::graph_value`, `GraphTerms::maximum_amount`), lichen `crates/payout/src/lib.rs` (`Payout::word`, `Payout::amount`, `Payout::count`, `Payout::paid_bits`)

The payout of an ending has one output for each bit $`i`$ from `low_bits` to $`\mathit{bits} - 1`$, of $`2^i`$ satoshis, and, when the cap is above $`2^{\mathit{bits}} - 1`$, one more of $`\mathit{rest}`$ satoshis, as bit `bits`. The units are satoshis (`unit_sats` is 1).

- $`\mathit{rest}`$ is 0 when $`\mathit{cap} \le 2^{\mathit{bits}} - 1`$; otherwise $`\mathit{rest} = \mathit{cap} - (2^{\mathit{bits}} - 1)`$, and then `bits` MUST be at most 31 and $`2^{\mathit{low\_bits}} \le \mathit{rest} < 2^{\mathit{bits}}`$.
- $`\mathit{pool} = 2^{\mathit{bits}} - 1 + \mathit{rest}`$. So the pool is $`2^{\mathit{bits}} - 1`$ when the cap is at most that, else exactly `cap`.
- The contract output holds $`\mathit{pool} + \mathit{reserve\_alice} + \mathit{reserve\_hub}`$ satoshis (`graph_value`).

The word a party signs for an amount $`a`$ of satoshis is a `u32`, written as 4 bytes big-endian: $`a`$ itself when $`a \le 2^{\mathit{bits}} - 1`$, else $`2^{\mathit{bits}} \mathbin{\mathrm{OR}} (a - \mathit{rest})`$, and $`a`$ MUST NOT exceed the pool (`Payout::word`). A payout pays the outputs the signed word's bits select, and the bits below `low_bits` have no output, so it pays $`b`$ (or $`b'`$) rounded down to a multiple of $`2^{\mathit{low\_bits}}`$ satoshis. A word counts as a number, except that bit `bits` counts $`\mathit{rest}`$ where there is one (`Payout::count`); a word that sets a bit above the last output is no amount (`Payout::amount` is none), and the statement refuses it as a response ([11-statement.md](11-statement.md)).

## Parameters

**Reference:** `crates/licash/src/base.rs` (`GraphTerms`, `Recipe`, `ChainTerms`, `Limits`, `Fees`, `Close`)

Who chooses each value and how it is agreed is [08-opening.md](08-opening.md). The floors and ceilings a holder applies to a quote, by network, and the rule that her reserve affords a forced close are in [What the holder checks before opening](08-opening.md#what-the-holder-checks-before-opening), not here. Blocks are counted from the confirmation of the transaction a window follows. The bounds below are the ones the Base's own validation enforces ([What a reader MUST refuse](#what-a-reader-must-refuse)).

### Graph terms

| Term | Unit | Meaning | Bounds |
| --- | --- | --- | --- |
| `id` | number | The graph id. | Any `u32`; the reference builds 16 and above ([Graph versions](#graph-versions)). |
| `unit_sats` | sat | The satoshis of a payout unit. | Exactly 1. |
| `bits` | bits | $`K`$: the payout has binary outputs of $`2^i`$ units for $`i < K`$. | 1 to 32, above `low_bits`; at most 31 with a rest. |
| `low_bits` | bits | Bits below this have no output. | Below `bits`, and $`2^{\mathit{low\_bits}} \ge \mathit{dust}`$. |
| `deposit_units` | sat | The holder's part of the pool. | 1 to `cap`. |
| `close_height` | height | $`T_{\mathrm{close}}`$: the default can be posted from this height (an absolute lock). | Below 500,000,000, and not before the windows end. |
| `reserve_alice` | sat | The holder's reserve. | 0 from graph 18, else at least 330. |
| `reserve_hub` | sat | The hub's reserve. | At least 330, and the graph must be buildable ([Fees on Bitcoin](#fees-on-bitcoin)). |
| `to_self_delay` | blocks | The relative lock of `request` after `F` confirms. | Above 0. |
| `commit_fee`, `presign_fee` | sat | Passed to Lichen's `ContractParams`; no script or output of the graph at the pinned revisions reads them. | At most 2.1e15. |
| `dust` | sat | The least output. | Exactly 330. |
| `delta` | blocks | The relative lock on the signer's own outputs of a payout. | Above 0. |
| `delta_prime` | blocks | Passed to Lichen's `ContractParams`; no script or output of the graph reads it. | Above 0. |
| `deadline_margin` | blocks | Slack in [the check before funding](#what-a-party-must-check-before-it-garbles-or-funds); the margin the reference aims before each deadline ([10-recovery.md](10-recovery.md)). Licash passes 0 to Lichen. | Above 0. |
| `request_height` | height | The latest height at which the holder's request may be mined and still have every window end before `close_height`. | Above the checkpoint's height. |
| `response_window` | blocks | $`w_H`$: the hub's response after the request. | Above $`\mathit{publication\_window} + 1`$. |
| `publication_window` | blocks | $`k`$: the holder's publication after the request; then the hub may reclaim the slot. | Above 1. |
| `contest_window` | blocks | $`w_X`$: the holder's contest after the response. | Above 1. |
| `assert_window` | blocks | $`w_A`$: the hub's assertion after the contest. | Above $`\mathit{work\_depth} + 1`$. |
| `challenge_window` | blocks | $`\Delta_2`$: the holder's challenge after the assertion. | Above 1. |
| `answer_window` | blocks | $`\Delta_1`$: the hub's answer after the challenge. | Above 1. |

### Recipe, chain terms, limits and fees

| Term | Unit | Meaning | Bounds |
| --- | --- | --- | --- |
| `graph_version` | number | Lichen's graph as Licash uses it. | Exactly 3. |
| `program` | hash | The statement program's verifying key hash. | Not zero; the party's own trust ([11-statement.md](11-statement.md)). |
| `setup` | hash | The Groth16 setup digest. | Not zero; for SP1's public setup it is $`\mathrm{SHA256}(\mathit{GROTH16\_VK\_BYTES} \mathbin{\Vert} \mathit{VK\_ROOT\_BYTES})`$ of `lichen_babe::sp1::setup_digest`. That setup is on BN254: on BLS12-381 SP1 has none, and the digest is that of the holder's own key on that curve ([08-opening.md](08-opening.md#how-a-setup-is-named)) or the mock's. |
| `instances`, `kept` | count | Garbled instances made and kept by the hub. | $`1 \le \mathit{kept} < \mathit{instances}`$. |
| `checkpoint` | bytes | A block both sides checked. | At most 256 bytes ([11-statement.md](11-statement.md)). |
| `funding_depth` | blocks | The depth of `F` the statement and the holder wait for. | 1 to `max_headers`. |
| `work_depth` | blocks | The work on the hub's response the statement wants, in blocks at the checkpoint's difficulty. | 1 to `max_headers`. |
| `max_headers` | headers | The statement's header budget from the checkpoint. | Not 0, and reaching the latest response's work. |
| `max_transaction_bytes` | bytes | The most the statement reads of a transaction. | 60 to 4,000,000. |
| `max_publication_bytes` | bytes | The most bytes of a claim's filing. | 1 to `max_transaction_bytes`. |
| `max_authorizations` | count | The most notes' authorizations the statement reads of a spend or a claim. | At least 128. |
| `max_source_inputs` | count | The most inputs of a source it reads. | At least 1. |
| `max_rate_sat_per_kvb` | sat per 1,000 vB | The ceiling on the fee rate of `F`. | 1 to 2.1e15. |
| `opening_fee_quote` | sat | What the hub's quote charges to open. | At most 2.1e15. |
| `close_script`, `close_fee` | script, sat | The default close ([default](#default)). | As [What a reader MUST refuse](#what-a-reader-must-refuse) rule 8. |

## Keys

**Reference:** `crates/licash-contract/src/keys.rs` (`HolderKeys`, `HubKeys`, `DERIVATION`), `crates/licash-contract/src/graph.rs` (`HolderPub`, `HubPub`, `HubPi1`), `crates/licash-hp/src/lib.rs` (`RequestKeys`), `crates/licash/src/spend.rs` (`funded_root`, `FundedOutput`), `crates/licash-contract/src/opening.rs` (`check_funded`)

### The keys of each party

| Key | Of | Kind | Public encoding | Bound by |
| --- | --- | --- | --- | --- |
| Party `funding`, `payment`, `delayed` | Each | BIP340 key | x-only, 32 bytes | The Base's party fields. `payment` signs every 2-of-2 leaf and is half of the contract output's MuSig2 key; no script or output of the graph at the pinned revisions reads `funding` or `delayed`, which the Base carries and validates as keys. |
| Payout script | Each | Script | $`\mathrm{blob}`$, 2 to 10,000 bytes | The Base's party field. |
| Claim key | Holder | BIP340 key | x-only, 32 bytes | The Base's `claim_key`; the leaf `publish`. It also signs the requests for evidence of the hub ([10-recovery.md](10-recovery.md)). |
| One-time key for $`b`$ | Holder | Winternitz (`lichen_wots`, HASH160 chains), signs 4 bytes | 10 chain ends of 20 bytes | `holder_wots`; the leaf `request`. |
| One-time key for $`E`$ | Holder | Winternitz, signs 32 bytes | 67 chain ends of 20 bytes | `holder_wots`; the leaf `request`. |
| One-time key for $`b'`$ | Hub | Winternitz, signs 4 bytes | 10 chain ends of 20 bytes | The leaf `respond`, so the pre-signed set. |
| Key for $`\pi_1`$ | Hub | Lamport below graph 18, Winternitz from 18 | `lichen_babe::reveal::LamportPub` (one entry for each of the 254 digits), or a Winternitz key of 64 signed bytes (128 message digits and 3 checksum digits); 96 signed bytes (192 and 3) on BLS12-381 | The leaf `assert`, so the pre-signed set. |
| Adaptor keys | Hub | BIP340 keys | 254 sets of 4 x-only keys, 381 on BLS12-381 (`DIGITS`, `VALUES` of `lichen_babe::setup`) | The leaf `challenge_assert`, so the pre-signed set. |

$`\pi_1`$ is read as two-bit digits of its coordinates ($`x`$ then $`y`$): 508 bits in 254 digits on BN254, 762 bits in 381 on BLS12-381.

A Winternitz key is the chain end of each digit of the signed bytes and its checksum (`lichen_wots::WotsParams::for_bytes`: 10 digits for 4 bytes, 67 for 32). The hub's keys for $`\pi_1`$, $`b'`$ and its adaptor keys are not in the Base: they enter the scripts of the graph, so they are bound by both parties' signatures on the pre-signed set when the contract opens ([08-opening.md](08-opening.md)). The contract output depends only on the Base and the holder's keys for $`b`$ and $`E`$, so `F` can be built before the instances are in.

A one-time key MUST sign once. A holder whose key for $`E`$ signs two claims is owed nothing from graph id 16 on ([11-statement.md](11-statement.md)).

### The digest of the holder's request keys

$`\mathit{holder\_wots} = \mathrm{TH}(\texttt{"licash/hp/request-keys"}, B, E)`$, with $`B`$ the 10 chain ends of the key for $`b`$ (20 bytes each, in digit order, 200 bytes) and $`E`$ the 67 chain ends of the key for $`E`$ (1,340 bytes). The Base binds it so that only the holder can sign a request the statement accepts.

### The root of the funded outputs

$`\mathit{funded} = \mathrm{TH}(\texttt{"licash/funded-outputs/v3"}, \mathrm{BE32}(n) \mathbin{\Vert} o_1 \mathbin{\Vert} \ldots \mathbin{\Vert} o_n)`$, with each $`o_j`$ the 41 bytes $`C \mathbin{\Vert} \mathrm{BE64}(v)`$: a note's commitment $`C`$ as a point (not the identity) and its public amount $`v`$ in msat, below $`2^{48}`$. The root is refused for $`n = 0`$. At opening, $`n`$ MUST be between 1 and $`\min(64, \mathit{max\_authorizations})`$ and the amounts MUST sum to exactly $`\mathit{deposit\_units} \times 1000`$ msat. The holder's funded notes are the ones the hub issues her for her part of the pool ([08-opening.md](08-opening.md), and `Funded` items in [09-claim.md](09-claim.md)).

### Derivation

**Reference default:** each side derives its keys for one contract from a secret of the opening. Nothing outside the holder or the hub observes this, but a resumed opening derives the keys again, so an implementation that does must keep its own derivation fixed. `Seed` is `lichen_btc::keys::Seed`, with `child`, `keypair`, and `derive_bytes` of a label. `DERIVATION` is 2.

- Holder: $`\mathit{root} = \mathtt{Seed}(\mathrm{TH}(\texttt{"licash/contract/holder"}, \texttt{0x02} \mathbin{\Vert} \mathit{seed} \mathbin{\Vert} \mathrm{id}))`$ with $`\mathit{seed}`$ her 32-byte seed and `id` the opening's id. `party = PartyKeys::from_seed(User, root.child("party"))` (labels `funding`, `payment`, `delayed`, `payout`); $`b`$ is a Winternitz secret for 4 bytes from `root.derive_bytes("b")`; $`E`$ likewise for 32 bytes from `"e"`; the claim key is `root.keypair("claim")`; her garbler's seed is `root.child("garbler")`. The payout script of a contract is her own choice, not the derived `payout` key's.
- Hub: $`\mathit{root} = \mathtt{Seed}(\mathrm{TH}(\texttt{"licash/contract/hub"}, \texttt{0x02} \mathbin{\Vert} \mathit{secret}))`$, with `secret` drawn fresh for each opening. `prover = root.child("prover")`; the party keys are `PartyKeys::from_seed(Hub, root.child("party"))`; $`b'`$ is a Winternitz secret for 4 bytes from `root.derive_bytes("b")`; the key for $`\pi_1`$ is `WotsKey::new(prover.child("pi1-wots"))` from graph 18 and `LamportKey::new(prover, DIGITS)` before; the adaptor keys are `AdaptorKeys::new(prover, DIGITS)`.

## The transactions

**Reference:** `crates/licash-contract/src/graph.rs` (`Spec`, `Front`, `HubProves`, `SLOT`, `PURSE_VOUT`, `FUNDING_VOUT`), `crates/licash-contract/src/dispute.rs` (`Opening::request`, `Opening::commitment`, `Opening::commitment_from`, `Opening::publication`, `Opening::sign_publication`, `HubOpening::disclosure`, `HubOpening::reclaim`, `HubOpening::default_close`, `HubOpening::seal`, `envelope_tree`, `link_child`, `add_fee`, `ANCHOR_VOUT`), `crates/licash-statement/src/lib.rs` (`SLOT_VOUT`, `envelope_script`), lichen `crates/babe/src/graph.rs` (`Graph`, `Front`, `FrontLink`, `Tail`, `link_leaf`), lichen `crates/contract/src/graph.rs` (`Core`, `Presign`), lichen `crates/contract/src/leaves.rs`

### The table

The pre-signed set is `default`, the links and terminals from `request` to `failure`, and one `wrongly_challenged_k` for each kept instance. Both parties sign the whole set before `F` is broadcast ([08-opening.md](08-opening.md)). A link is signed with `SIGHASH_DEFAULT` (a 64-byte signature); every other transaction of the set (`default`, a terminal, `wrongly_challenged_k`) is signed `SIGHASH_ALL|ANYONECANPAY` (65 bytes, the last `0x81`), so that its poster adds a fee input. The hub keeps its signature on every `wrongly_challenged_k` from the holder. `fold`, `C`, `P`, `L` and `Dc` are not in the set. A link waits one block (`POST_CSV` = 1) after the output it spends confirms, except `request`, which waits `to_self_delay` blocks after `F`. A terminal waits its window after the output it spends confirms. All locks but `default`'s are relative (the input's sequence, by BIP 68, counted from the block that confirms the output spent). Who defines each: Licash (L) or Lichen (Lc).

| Transaction | Posted by | Spends | Paid at its outputs | Lock | Defined by |
| --- | --- | --- | --- | --- | --- |
| `F` | Hub (the holder signs her input) | The deposit coin, and the hub's coins | Vout 0 (`FUNDING_VOUT`): the contract output | none | L ([F](#f-the-funding)) |
| `default` | Either, with a fee coin | The contract output, leaf `default` | The close output and the hub's ([default](#default)) | Absolute: `nLockTime` = `close_height`, non-final sequence | L terms, Lc leaf |
| `fold` | Both sign when it happens | The contract output, key path (MuSig2, `SIGHASH_DEFAULT`), version 2 | Holder: $`b + \mathit{reserve\_alice}`$ at her `payout_script` (none if 0; not buildable if below `dust`); hub: the rest less the fee at its `payout_script` (none if below `dust`); $`b`$ at most the pool | none | Lc (`Core::fold`), [08-opening.md](08-opening.md) |
| `request` | Holder | The contract output, leaf `request` | 0: next output; 1: anchor (holder); 2 (`SLOT_VOUT`): slot `S1`; 3 (`PURSE_VOUT`): purse (holder, if any) | `to_self_delay` | L |
| `request_timeout` | Either | `request`:0, leaf `request_timeout` | The payout of [Endings](#endings) | `response_window` | Lc terminal, L payout |
| `respond` | Hub | `request`:0, leaf `respond` | 0: next; 1: anchor (hub); 2 (`SLOT_VOUT`): slot `S2` | 1 block | L |
| `respond_timeout` | Either | `respond`:0, leaf `respond_timeout` | Reduced payout | `contest_window` | Lc terminal, L payout |
| `contest` | Holder | `respond`:0, leaf `contest` | 0: next; 1: anchor (holder) | 1 block | L |
| `contest_timeout` | Either | `contest`:0, leaf `contest_timeout` | Holder's payout | `assert_window` | Lc terminal, L payout |
| `assert` | Hub | `contest`:0, leaf `assert` | 0: next; 1: anchor (hub) | 1 block | Lc |
| `success` | Either | `assert`:0, leaf `success` | Reduced payout | `challenge_window` | Lc terminal, L payout |
| `challenge_assert` | Holder | `assert`:0, leaf `challenge_assert` | 0: next; 1: anchor (holder) | 1 block | Lc |
| `wrongly_challenged_k` | Hub | `challenge_assert`:0, leaf `wrongly_challenged_k` | Reduced payout | 1 block | Lc, L payout |
| `failure` | Either | `challenge_assert`:0, leaf `failure` | Holder's payout | `answer_window` | Lc terminal, L payout |
| `C` (commitment) | Holder | The purse (`request`:3), or her own coins, from graph 18 | 0: 330 satoshis to the envelope of her claim; 1: change to her fee script | none | L |
| `P` (publication) | Holder | Slot `S1`, leaf `publish`; `C`:0 by its envelope leaf | None fixed by the graph ([Publication: C and P](#publication-c-and-p)) | none | L |
| `L` (reclaim) | Hub | Slot `S1`, leaf `reclaim` | The slot's value (330) to the hub's `payout_script` | `publication_window` | L |
| `Dc` (disclosure) | Hub | Slot `S2`, leaf `disclose`; the hub's envelope coin | 0: empty `OP_RETURN` of value 0; then the hub's change | none | L |

The data a link carries is in its witness: `request` the holder's one-time signatures on $`b`$ and $`E`$, `respond` the hub's on $`b'`$, `contest` nothing, `assert` the hub's signature on $`\pi_1`$, `challenge_assert` the reveal, `wrongly_challenged_k` the 32-byte `msg` of kept instance $`k`$. $`k`$ runs over the `kept` hashlocks, `0` to $`\mathit{kept} - 1`$, the index among the kept instances and not the instance's number. Either party can post a terminal, since both hold both signatures; `wrongly_challenged_k` only the hub. A transaction's name in the pre-signed set is the name in the first column, with `_k` written as `_0` to `_{kept-1}`. `wrongly_challenged_k` is a version 3 (TRUC) transaction.

### The structure Lichen gives every link

Every transaction of the set has one input. Every link has, as outputs, the next output of the chain at vout 0 and an anchor of 330 satoshis at vout 1 (`ANCHOR_VOUT`) that only its poster's `payment` key spends, then the extra outputs of the front. Every output of the chain has two leaves: the next link and its terminal (the output of `challenge_assert` has `failure` and one leaf for each kept instance). The link's value at vout 0 is its input less its floor (1 sat/vB of its vsize with a witness of its shape and the depth of its leaf, `FLOOR_RATE`), the anchor and the extras; each extra and the value carried MUST be at least `dust`. These are Lichen's: `lichen_contract::Core::link_extra`, `lichen_babe::graph::Graph::presign`.

The leaf of a link or a terminal (the slots', anchors' and payouts' leaves are others) is, in script order: its lock (`<n> OP_CHECKSEQUENCEVERIFY OP_DROP`), the 2-of-2 of the `payment` keys (`<holder> OP_CHECKSIG <hub> OP_CHECKSIGADD 2 OP_NUMEQUALVERIFY`, the holder's key first), then the leaf's own checks, then `OP_1`. A terminal's leaf is the lock and the 2-of-2 alone. The witness is the leaf's own items, then the hub's signature, then the holder's, then the script and the control block. These are `lichen_babe::graph::link_leaf` for the front's links, and `Graph::assert_leaf`, `asserted` and `challenged` for the tail.

The pre-signed transaction set, the 2-of-2 witnesses, the Winternitz and Lamport verification in script, the adaptor signatures of `challenge_assert`, the garbled circuits and the cut-and-choose by which the holder checks the hub's $`\pi_1`$ ([08-opening.md](08-opening.md) for the exchange) are all Lichen's (`lichen_babe::{garble, gadget, we, setup, vsss, reveal, opening}`).

### F, the funding

`F` is a Bitcoin transaction with these properties, which both parties check before they sign it:

- It spends the deposit coin named by the Base (`deposit`), whole, and every input is a native segwit coin (P2WPKH, P2WSH or P2TR). No input repeats. The deposit coin MUST be a taproot output; the holder signs it by the key path with `SIGHASH_DEFAULT` or `SIGHASH_ALL`, so that no input can be added to the transaction without her.
- Its vout 0 is the contract output, `FUNDING_VOUT`: $`\mathit{value} = \mathit{pool} + \mathit{reserve\_alice} + \mathit{reserve\_hub}`$ satoshis, and the script is the taproot output of Lichen's `Graph::tree`. No other output pays that script.
- Its fee, the inputs less the outputs, MUST NOT exceed $`\mathit{max\_rate\_sat\_per\_kvb} \times \mathit{vsize} / 1000`$ of the unsigned transaction.
- The deposit coin's value is at least $`\mathit{price} = \mathit{reserve\_alice} + \mathit{opening\_fee\_quote} + \mathit{deposit\_units}`$ and exceeds it by less than `dust`: the coin pays the price and the rest is absorbed.
- The holder's `payout_script` MUST be native segwit.

The contract output's taproot tree has the MuSig2 aggregate of the two `payment` keys (the holder's first) as its internal key, tweaked by the tree's Merkle root, which spends the `fold`, and two leaves: `default` (`lichen_contract::default_leaf`: `<close_height> OP_CHECKLOCKTIMEVERIFY OP_DROP`, the 2-of-2, `OP_1`) and `request`. The `request` leaf is `lichen_babe::graph::link_leaf` with `first = true`: the lock of `to_self_delay` blocks, the 2-of-2, then a Winternitz verification of the signature on $`b`$ (4 bytes) and then on $`E`$ (32 bytes), both under the holder's one-time keys, whose signed digits the leaf drops, then `OP_1`.

### request

`request` is posted by the holder. Its witness, bottom first, is her one-time signature on $`E`$, then on $`b`$, each a hash and a digit for each digit of the key, then the hub's and her signatures of the 2-of-2, the script and the control block: $`2 \times 67 + 2 \times 10 + 4`$ items. The word of $`b`$ is `lichen_payout::Payout::word(b)` ([The pool and the rest](#the-pool-and-the-rest)), with $`b`$ at most `cap` satoshis (the holder refuses to sign more); the digits are read as Bitcoin's script reads them (`licash_statement::script_digit`).

Its outputs are fixed by the Base:

| Vout | Value | Script |
| --- | --- | --- |
| 0 | The input less its floor and the others | The tree with leaves `respond` and `request_timeout` |
| 1 | 330 | The anchor of the holder: one leaf `fee`, `<holder payment key> OP_CHECKSIG` (`lichen_contract::anchor_tree_for`) |
| 2 (`SLOT_VOUT`) | 330 (`SLOT`) | Slot `S1`, below |
| 3 (`PURSE_VOUT`) | The purse, if there is one | The holder's anchor script |

The purse is $`\min(\mathit{reserve\_alice} - \mathit{dust}, \mathit{reserve\_hub} / 2)`$, and there is none when that is below `dust` (always, from graph 18, as `reserve_alice` is 0). The purse is the holder's: it pays the fees of her forced close, so that she needs no coin of her own on Bitcoin.

Slot `S1` has no key path (a NUMS internal key) and two leaves, `publish` and `reclaim`:

- `publish`: `<claim_key> OP_CHECKSIG`, no lock. The holder spends it to publish her claim.
- `reclaim`: `<k> OP_CHECKSEQUENCEVERIFY OP_DROP <hub payment key> OP_CHECKSIG` with $`k`$ = `publication_window`. The hub spends it after $`k`$ blocks if she did not publish; the statement then reads her claim as malformed ([10-recovery.md](10-recovery.md)).

The trees are built with `lichen_btc::taptree::TapTree`; the slot is `Spec::slot` and `reclaim`'s lock is Lichen's `BuilderExt::csv`.

### respond

`respond` is posted by the hub and carries its one-time signature on $`b'`$ ($`2 \times 10 + 4`$ items). Its outputs: vout 0 the tree with leaves `contest` and `respond_timeout`; vout 1 the hub's anchor (330); vout 2 (`SLOT_VOUT`) slot `S2` (330), whose one leaf `disclose` is `<hub payment key> OP_CHECKSIG`, no lock.

### contest

`contest` carries nothing of the holder's beyond the signatures made when the contract opened: it says she does not accept $`b'`$, so the hub must prove it or pay her $`b`$. Its outputs: vout 0 the tree with leaves `assert` and `contest_timeout`, vout 1 the holder's anchor.

### Publication: C and P

For every graph Licash builds, a claim's bytes travel in the witness of a script, not in an output (the leaf carrier: [Graph versions](#graph-versions)). To publish a claim of `bytes`, the holder builds, in this order:

1. `C`, which spends the purse (`request`:3; or, from graph 18, coins of her own) and pays vout 0: 330 satoshis to the envelope output of her payment key and these bytes, vout 1: the rest less its fee to her fee script. Its inputs have sequence `0xfffffffd` and its `nLockTime` is 0. The envelope output is a taproot output with her `payment` key as internal key (so she can also sweep it by the key path) and one leaf `envelope`: the script `envelope_script(key, bytes)` of `licash_statement`, which is $`\texttt{0x20} \mathbin{\Vert} \mathit{key} \mathbin{\Vert} \texttt{OP\_CHECKSIG OP\_FALSE OP\_IF}`$, then the bytes as pushes of at most 520 bytes each, then `OP_ENDIF`. A push is minimal: a chunk of one byte `1` to `16` is `OP_1` to `OP_16` (`0x51` to `0x60`), the byte `0x81` is `OP_1NEGATE` (`0x4f`), a chunk of 1 to 75 bytes is its length byte then the bytes, of 76 to 255 bytes is `OP_PUSHDATA1` (`0x4c`), one length byte and the bytes, and a longer chunk is `OP_PUSHDATA2` (`0x4d`), the length as `LE16` and the bytes. No script is built for 100,000 bytes or more, or whose total would exceed 100,000 bytes. The fee script is the anchor script of her payment key. The bytes of the claim are chapter 09's.
2. `P`, which spends `S1` by `publish` (input 0) and the envelope coin `C`:0 by its leaf `envelope`, beside any other inputs. `P` is signed by the claim key over all its inputs and outputs (`SIGHASH_DEFAULT`), so no input can be added to it by another party; the envelope input and the fee coins are signed by her `payment` key with `SIGHASH_DEFAULT`, after the outputs and inputs are final. Exactly one input of `P` besides the slot MUST spend a coin carrying her claim.

`P` carries the claim in the witness of its envelope input, which a block's witness tree commits to. The claim's bytes MUST NOT exceed `max_publication_bytes`. The graph fixes none of `P`'s other inputs and outputs. **Reference default:** `P` also spends `request`'s anchor (so that `request`'s fee is paid by the package) and `C`:1, its first output is a fee coin to her fee script for her later terminals, and the next is her change.

### Disclosure and reclaim

The hub's disclosure `Dc` spends `S2` by `disclose` as input 0, and a hub coin of an envelope output (the hub's `payment` key and the disclosed bytes, as above) as input 1. Its first output is an empty `OP_RETURN` (the script `0x6a`) of value 0, then the hub's change. `reclaim` (`L`) spends `S1` by `reclaim` after $`k`$ blocks and pays the slot's value to the hub's `payout_script`. For both the hub signs the slot's input over all inputs and outputs (`SIGHASH_DEFAULT`, `HubOpening::seal`), after the fee inputs are final, so that none can be added to hold the transaction out of blocks.

### default

`default` spends the contract output by the leaf `default` with both signatures, with `nLockTime = close_height` and a non-final sequence. It pays no fee: the poster adds a fee coin (the pre-signed input is `ALL|ANYONECANPAY`). Its outputs ([Endings](#endings)): from graph 18 one output paying all to the hub's `payout_script`; before it, `reserve_alice` to `close_script` then the rest to the hub's `payout_script`. The close script is the holder's own choice and is never her `payout_script`, so that the default links no coin of hers. `close_height` is a term of the Base, so the default's date is agreed for each contract. **Reference default:** the hub binds the close script to a deposit of its own that swaps the reserve for notes (the hub keeps `close_fee` of it) and that times out `2,016` blocks after `close_height` (`CLOSE_BLOCKS`), after which the holder takes the coins back herself.

### Bit and reserve outputs

The terminals pay outputs that are not scripts of a payout but taproot trees whose leaves read the signature on the word (`lichen_contract::{bit_leaf_signed, equiv_b_leaf_signed, reserve_leaf_signed, payout_less_signed}`). Bit $`i`$ belongs to the holder if bit $`i`$ of the signed word is set and to the hub if it is clear: the holder's leaf is `alice_bit_i`, the hub's `hub_bit_i`, each checking its owner's `payment` signature and the signer's one-time signature on the word. The signer's own leaf waits `delta` blocks; the other's does not. Below graph 18 each such output also has a leaf `equiv_b_i` that the other party spends at once if the signer signed two different words, and the signer's reserve is a tree with leaves `alice_reserve` or `hub_reserve` (after `delta`) and `equiv_b` (named `equiv_b_<index>` with the index `bits`, or $`\mathit{bits} + 1`$ with a rest). From graph 18 the bit outputs have two leaves only and the signer's reserve is paid to its `payout_script`.

## Endings

**Reference:** `crates/licash-contract/src/graph.rs` (`Front::pay`, `REDUCED`, `RETURNED`, `RETURNING`, `purse`), lichen `crates/contract/src/leaves.rs` (`payout_less_signed`, `default_outputs`), lichen `crates/contract/src/graph.rs` (`Core::pay_alice`, `Core::pay_reduced`, `Core::fold`)

Let $`V = \mathit{pool} + \mathit{reserve\_alice} + \mathit{reserve\_hub}`$, $`r_A = \mathit{reserve\_alice}`$ and $`r_H = \mathit{reserve\_hub}`$. A terminal's value is $`V`$ less what the links before it took: their floors, 330-satoshi anchors, the two slots and the purse. In the table, "floors" is that total.

| Ending | Posted | When | The holder receives | The hub receives |
| --- | --- | --- | --- | --- |
| `default` | Either, fee coin | From `close_height`, if `F`'s output is unspent | Before graph 18: $`r_A`$ at `close_script` | The rest (all of $`V`$ from graph 18) |
| `fold` | Both sign | While the output is unspent | $`b + r_A`$ at her `payout_script`, none if 0 | The rest less the fee, at its `payout_script`, none if dust |
| `request_timeout` | Either | `response_window` after `request`, no `respond` | The bits of $`b`$, and $`r_A`$ back, besides the purse of `request` | The bits of $`b`$ not set, and $`r_H`$ less floors and the purse |
| `respond_timeout` | Either | `contest_window` after `respond`, no `contest` | The bits of $`b'`$, and $`r_A - \mathit{purse}`$ at her `payout_script` | The bits of $`b'`$ not set, $`r_H + \mathit{purse}`$ less floors |
| `success` | Either | `challenge_window` after `assert`, no challenge | As `respond_timeout` | As `respond_timeout`, less the floors of `assert` |
| `wrongly_challenged_k` | Hub | After `challenge_assert`, with the `msg` of the kept instance $`k`$ | As `success` | As `success`, less the floors of `challenge_assert` |
| `contest_timeout` | Either | `assert_window` after `contest`, no `assert` | The bits of $`b`$, and $`r_A + r_H`$ less floors | The bits of $`b`$ not set |
| `failure` | Either | `answer_window` after `challenge_assert`, no answer | As `contest_timeout` | As `contest_timeout` |

The hub forfeits its reserve (less floors) to the holder only in `contest_timeout` and `failure`: it contested nothing, then failed to assert or to answer. In `request_timeout` (from graph id 8, every graph built) it only kept silent and keeps its reserve less what the links took.

The payouts are of three kinds, which Licash chooses for each terminal through `Front::pay`. In each, the outputs come in this order: the bit outputs, one for each paid bit in increasing order (vout $`j`$ is bit $`\mathit{low\_bits} + j`$; the rest's output, when there is one, is bit `bits`, after them), then the reserve outputs, then the rest. An output is left out when it would be below `dust`, except that the holder's $`r_A - \mathit{purse}`$ is left out only when it is 0.

- **Holder's** (`Payout::User`, `contest_timeout`, `failure`): the signer is the holder, and the words are $`b`$. The hub forfeits its reserve: the outputs are the bit outputs of $`b`$, a reserve output of $`r_A + r_H`$ less floors to the holder (a tree before graph 18, her `payout_script` from it), and the rest to the hub's `payout_script`.
- **Reduced** (`REDUCED`, `respond_timeout`, `success`, `wrongly_challenged_k`): the signer is the hub, and the words are $`b'`$. Each keeps its own reserve. The purse is treated as the hub's: the terms are $`r_A - \mathit{purse}`$ for the holder and $`r_H + \mathit{purse}`$ for the hub. The outputs are the bit outputs of $`b'`$, the holder's $`r_A - \mathit{purse}`$ at her `payout_script` (none if 0), then, before graph 18 and if at least `dust`, the hub's $`r_H + \mathit{purse}`$ less floors in a reserve output (a tree with `hub_reserve` and `equiv_b`), and the rest to the hub's `payout_script`. From graph 18 the hub's reserve is not a separate output: it is part of the rest, in the one output to the hub's `payout_script`. The holder is paid what the response said: a valid proof that she challenged costs her only the floors of her challenge, not her balance (`wrongly_challenged` pays as `success`).
- **Returned** (`RETURNED`, `request_timeout`, from graph id 8, so every graph built): the signer is the holder, and the words are $`b`$; the hub only kept silent, so it keeps its reserve less what the links took, and the holder is paid $`b`$ and her own reserve. The terms are those of the holder's payout with $`r_H = 0`$: the bit outputs of $`b`$, a reserve output of $`r_A`$ (none from graph 18, as $`r_A`$ is 0), the rest to the hub.

A reader of a bit output's leaves MUST use Lichen's scripts; the amounts above follow from `payout_less_signed`. The values paid are in satoshis; a bit output of bit $`i`$ is $`2^i`$ satoshis.

## Fees on Bitcoin

**Reference:** `crates/licash-contract/src/dispute.rs` (`link_child`, `add_fee`, `sweep_owned`, `fee_script`), `crates/licash-contract/src/opening.rs` (`check_funds`), lichen `crates/contract/src/graph.rs` (`FLOOR_RATE`, `ANCHOR`, `Core::link_extra`)

- **`F`.** The hub's inputs pay the miners' fee of `F`, bounded by `max_rate_sat_per_kvb`. The holder's deposit coin pays no more than $`\mathit{price}`$.
- **A link** pays a floor of 1 sat/vB of its own size out of the contract's value. The rest of its fee is paid by a child transaction of its poster (`link_child`): the child spends the link's anchor (vout 1, 330 satoshis) and the poster's coins, pays one change output, brings the pair to the poster's rate, and is signed with the poster's `payment` key. The child's own fee is at least its size at 1 sat/vB. The floors, anchors, the two slots and the purse come out of the contract's value, and every ending subtracts them from the hub's reserve ([Endings](#endings)).
- **A terminal** and **`default`** pay no fee of their own. The poster appends one input as the second input, a coin of its fee script (one leaf `fee`, `<key> OP_CHECKSIG`), signed `SIGHASH_DEFAULT` over both inputs; the transaction's outputs are unchanged, so the fee is the coin's whole value (`add_fee`, which takes a transaction of one input).
- **`C` and `P`.** The holder's purse pays `C`'s fee and funds `P`'s inputs. From graph 18 she has no purse, and pays from coins of her own.
- **`Dc` and `L`.** The hub pays from its own coins, which carry the bytes of the disclosure in an envelope output for `Dc`.

### The graph must be buildable

The graph exists only when every link's value, after its floor, anchor and extras, is at least `dust`, and when the hub's reserve covers all the floors, anchors, slots and the purse it forfeits: Lichen's `payout_less_signed` fails with "exceed the hub's reserve" otherwise. A party MUST refuse a Base whose graph it cannot build. The least `reserve_hub` depends on `kept` (each kept instance adds a leaf to the tree of `challenge_assert`'s output, so the control blocks and the floors grow) and on the number of bit outputs. In one configuration the reference's tests pin (graph id 16, 10 kept instances, 12 bits, a challenge window of 12 blocks, a reserve of the holder of 25,000 satoshis) it is 58,252 satoshis.

## Graph versions

**Reference:** `crates/licash/src/recovery.rs` (`COMPACT_FROM`, `LEAN_FROM`, `CHAINED_FROM`, `OWN_CLAIMS_FROM`, `BOUND_BASE_FROM`, `SIGNED_FROM`, `LEAF_FROM`, `PI1_ALONE_FROM`, `DISCLOSE_BY_FROM`, `SLIM_FROM`, `WIDE_FROM`, `TX_LOCK_FROM`, `POINT_LOCKS_FROM`, `SIGNATURE_LOCKS_FROM`, `supported`, `reserve_free`, `pi1_wots`, `no_equiv`), `crates/licash-contract/src/graph.rs` (`RETURNING`), `crates/licash-contract/src/wire.rs` (`VERSION`, `VERSION_WOTS`, `VERSION_BLS12_381`, `version_of`), `crates/licash-contract/src/lib.rs` (`suite`, `BLS12_381_GRAPH`), `crates/licash/src/base.rs` (`GRAPH_VERSION`), `crates/licash-contract/src/opening.rs` (`Trust`, `Trust::program_for`), `apps/contracts/src/lib.rs` (`trust`, `SIGNET`, `SIGNET_GRAPH_21`, `SIGNET_GRAPH_20`, `SIGNET_GRAPH_19`)

### Three numbers

| Number | Where | Value | Meaning |
| --- | --- | --- | --- |
| Graph id | The Base's `id` | Any `u32` in the Base; 16 and above are built | Selects the rules of the contract: its transactions, its payouts and everything the statement and the claim read. Fixed for the life of the contract by its Base. |
| `graph_version` | The Base's recipe | 3 | Lichen's graph shape (the hub proves, its statement under SP1; 2 was RISC Zero). It is the only value a reader accepts. |
| Opening version | The envelope of each message of an opening | 3 below graph id 18, 4 from it, 6 on BLS12-381 (id 26); 5 is no version | The version of the messages, a function of the graph id ([08-opening.md](08-opening.md)). |

Two more numbers live beside them: the Base's form byte (the last byte of its tag, 8), and the derivation version of the reference keys (`DERIVATION`, 2).

### The gates

The ids from which each rule applies. Each is compared with $`\ge`$, so a rule applies to every higher id too. The curve alone is not such a rule: it is that of the ids [named above](#the-recovery-contract).

| Id | Name | What it changes |
| --- | --- | --- |
| 8 | `RETURNING` | `request_timeout` pays [Returned](#endings): the hub only kept silent and keeps its reserve less the links'. |
| 9 | `COMPACT_FROM` | The claim is filed in the compact format ([09-claim.md](09-claim.md)). |
| 10 | `LEAN_FROM` | The statement verifies only the items the hub cites as invalid ([11-statement.md](11-statement.md)). |
| 11 | `CHAINED_FROM` | The statement reads Bitcoin's headers from a receipt of the hub's header chain, not every header of the exit. |
| 12 | `OWN_CLAIMS_FROM` | Another claim of the same contract is no evidence against a claim that holds the same notes. |
| 13 | `BOUND_BASE_FROM` | Notes of note format v3: the issuance proof's challenge hashes its Base (a naming change; no rule selected). |
| 14 | `SIGNED_FROM` | The hub cites a spend by its owners' signatures, and anyone verifies a grant (a naming change; no rule selected). |
| 15 | `LEAF_FROM` | The claim and the disclosure travel in a leaf script's envelope in a witness (the leaf carrier), not in `OP_RETURN` outputs: [C and P](#publication-c-and-p). |
| 16 | `PI1_ALONE_FROM` | `assert` carries $`\pi_1`$ alone (the hub hands $`\pi_2`$ and $`\pi_3`$ over off chain); a claim whose $`E`$ the holder signed twice is owed nothing. The lowest graph the reference builds and opens. |
| 17 | `DISCLOSE_BY_FROM` | The statement counts the hub's disclosure only in a block at most $`k`$ (`publication_window`) above its response. |
| 18 | `SLIM_FROM` | The hub's key for $`\pi_1`$ is Winternitz; payout outputs have no `equiv_b` leaf and the signer's reserve is paid to its `payout_script`; the holder has no reserve, no purse and no default close; the opening's messages are version 4. |
| 20 | `WIDE_FROM`, `TX_LOCK_FROM` | The statement reads spends of up to 64 outputs a branch (16 below), and transaction locks ([06-locks.md](06-locks.md)); the filing is the transaction-lock format. A hub accepts a spend of more than 16 outputs only while none of its live contracts is of a graph below 20. |
| 21 | `POINT_LOCKS_FROM` | The statement reads point locks ([06-locks.md](06-locks.md)). |
| 22 | `SIGNATURE_LOCKS_FROM` | The statement reads signature locks, the Pay signature evidence and a signature disclosed in two slots ([06-locks.md](06-locks.md), [10-recovery.md](10-recovery.md)). |
| 26 | `BLS12_381_GRAPH` | The contract is on BLS12-381 (experimental): the hub's proof, the garbled instances and $`\pi_1`$. The opening's messages are version 6. The statement reads it by the rules of 24, under 24's program. |

No rule starts at 19: the programs of ids 16 to 19 are one (the reference's comments call 19 the first id of value notes). The gates 8 to 15 hold in every graph built (16 and above), so for an implementation that builds only those they select nothing: they select a rule only for a contract of an older id, which the reference's statement and codec still read ([09-claim.md](09-claim.md)) but its graph no longer builds.

### The lowest graph and unknown ids

A graph id below 16 carries $`\pi_2`$ and $`\pi_3`$ on chain; no contract was opened under one. The reference refuses to build its graph (`graph::build`) and a holder refuses to open one (`supported`, `Holder::start`), though a Base of such an id is a valid Base.

An implementation MUST refuse to garble for, open or build the graph of an id whose curve it does not know, and MUST NOT take a curve by default: an id it does not know is not read as BN254. The reference knows the ids up to 24, and 26, and refuses every other, 25 among them, as a graph of a later release (`licash_contract::suite`), though it compares every statement gate with $`\ge`$ and a Base of such an id is a valid Base.

A holder accepts a quote's id when it is at least 16, her build knows its curve and her trusted program decides every gate up to it ([08-opening.md](08-opening.md)). The program the Base must name is `Trust::program_for(id)`, which is one program for every id from 24 up, and she and the hub refuse a Base that names another. A reference hub quotes the highest BN254 id whose rules its program decides (24 for the reference's programs, lower for a program that decides fewer rules), or 26 in its place when told to, under the mock program alone.

### The program of each id

The program in the Base is the one the hub proves with ([11-statement.md](11-statement.md)). The reference names it by the graph id (`Trust::program_for`), on signet and Mutinynet, under SP1's public Groth16 setup:

| Graph ids | `program` |
| --- | --- |
| 16 to 19 | `00bfbfeff03201b7ef6a3af651b73b58de7f138b6e9c3bbf4234e4bf1968bb5a` |
| 20 | `008569027fa35b1ef3e1153371b470b35df11ab9d0ec2073b48086c1e6234854` |
| 21 | `00a4c02f89eb761676603b3767ac50b7c65cd503b7c9c2077ad2a23f44828324` |
| 22 | `00959fd81f8585437868783b726f684b2751d1703cf773a2facff59a938adad8` |
| 23 | `00a51b6997b1c83ef38f4183053d494663a65e68ac12bf287ea1c25887ab1a30` |
| 24 and 26 | `00f6c4be28cf82dc4d7ef7c9cd3005d331277046b4a693b142a05f633a5d0554` |

SP1's public setup is on BN254, so no contract of graph 26 opens under it: the reference hub and wallet open graph 26 under the mock authority alone.

On regtest the reference opens under a mock authority in which any proof verifies: its `program` is 32 bytes of `0x0b` and its `setup` 32 bytes of `0x0d`; a contract under it is for tests only. The reference opens no contract on mainnet.
