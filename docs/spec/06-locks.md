# Locks

This chapter covers the lock: a spend of notes with a Pay branch and a Refund branch, decided by a preimage of a hash, a scalar of a point, a signature, or a Bitcoin transaction. It specifies the four kinds, their terms, the hub's lock terms, every lock route of the hub, the certificate the hub signs, the signed receipts that point and signature locks carry, the early release of a lock, timing across hubs, and what a wallet checks. Read [01-primitives.md](01-primitives.md) and [02-notes.md](02-notes.md) first; the general bytes of a proposal, its witness and its owner signatures are in [05-payments.md](05-payments.md), the info document and the problem format in [04-hub-api.md](04-hub-api.md), and the checkpoint and the records read from Bitcoin in [11-statement.md](11-statement.md). Test vectors for this chapter are in [vectors/06-locks.json](vectors/06-locks.json), in the format of [vectors/README.md](vectors/README.md).

## Overview

**Reference:** `crates/licash/src/spend.rs` (`LockTerms`, `TimedLock`, `Proposal`), `crates/licash-hub/src/locks.rs` (`Hub::lock`, `Hub::settle`, `Hub::refund`), `crates/licash-hub/src/txlocks.rs` (`Hub::lock_tx`, `Hub::decide`), `docs/protocol.md`

A lock is a spend whose outputs are in two branches that spend the same inputs. The Pay branch pays the payee, the Refund branch returns the value to the payer. The hub retires the inputs when it admits the lock, reserves the outputs of both branches, signs a certificate, and later issues the outputs of exactly one branch. What decides the branch is the kind of the lock.

| Kind | Name in the API | Pay when | Refund when | Gate |
| --- | --- | --- | --- | --- |
| Hash | `hash` (never written, see [Lock state](#lock-state-get-v1lockid)) | The preimage $`z`$ with $`\mathrm{SHA256}(z) = h`$ is shown to the hub while its scan's tip is below `expiry`, or is published on Bitcoin in the activation window, or (of a lock whose every Pay output is the hub's own) is shown at any time | The hub's scan reached $`\mathit{expiry} + \mathit{depth}`$ with no activation in the window, or every Pay output is released | None |
| Point | `point` | A scalar $`t`$ with $`t \cdot G = T`$ is shown or published, as above | As a hash lock | Feature `point-locks`, graph 21 |
| Signature | `signature` | A BIP340 signature by the terms' key over the digest that names this lock's proposal id is shown or published, as above | As a hash lock | Feature `signature-locks`, graph 22 |
| Transaction | `tx` | The transaction $`X`$ is buried at the lock's depth in the window between `start` and `expiry`, or neither $`X`$ nor a conflict of it is by $`\mathit{expiry} + \mathit{depth}`$ | A conflict of $`X`$ is buried in the window | Feature `tx-locks`, graph 20 |

Hash, point and signature locks share every rule below except their terms, their certificate tag and the check of what pays: where a section says "secret" it means the preimage of a hash lock or the scalar of a point lock, and a signature lock is paid by a signature in its place, as [Signature terms](#signature-terms), [Activation on Bitcoin](#activation-on-bitcoin) and [POST /v1/lock/accept](#post-v1lockaccept) say. A transaction lock is never refunded by expiry alone, and no secret or signature pays it. A point lock and a signature lock are how a payment returns the payee's signed receipt ([Signed receipts](#signed-receipts)).

The hub owes one branch only. The states of a hash, point or signature lock, as the hub holds them:

```text
LOCK (POST /v1/lock)  owner signatures, witness, known checkpoint, synced scan,
  |                   expiry in window, depth >= hub's, fee on each branch => certificate
  |
  +- secret shown (settle), or signature shown (accept), while the scan's tip is
  |  below expiry, or an activation of it scanned in (checkpoint height, expiry) ==> PAY once
  +- every Pay output is the hub's own, secret shown (settle) ========> PAY once
  +- scan reaches expiry + depth, no such activation (refund) =======> REFUND once
  +- the owners of every Pay output released them (refund/released) => REFUND once

  PAY and REFUND exclude each other: once the hub issued one branch, the other
  is answered `settled`.
```

A transaction lock:

```text
LOCK (POST /v1/lock with transaction)
  |
  +- X buried at depth, in a block strictly between start and expiry => PAY once
  +- a conflict of X, buried the same way ============================> REFUND once
  +- neither by expiry + depth (judged on a fully scanned chain) =====> PAY once
                                         (decide: never REFUND by expiry)
```

What each party holds:

| State | Payer | Payee | Hub |
| --- | --- | --- | --- |
| Before | The input notes. | Nothing. | Nothing. |
| Locked | No spendable note: the inputs are retired at the hub. The signed proposal, the witness, the certificate, and the openings of both branches. | Learns the proposal and its Pay outputs from the lock's state. Holds no note. | The record of the lock, the certificate, the inputs retired, the commitments of both branches reserved and issued to nobody. |
| Paid | The change it put in the Pay branch, if any. Nothing of the Refund branch. | The notes of the Pay outputs, opened from the issuances. | The issuances of the Pay branch stored. The Refund commitments stay reserved and are never issued. |
| Refunded | The notes of the Refund outputs. | Nothing. | The issuances of the Refund branch stored. The Pay commitments stay reserved and are never issued. |

The hub's fee is the public fee of the branch it issues: the Pay branch's `fee` on Pay, the Refund branch's fee on Refund.

## The lock proposal

**Reference:** `crates/licash/src/spend.rs` (`Proposal`, `TimedLock`, `Proposal::commitment_bytes`, `Proposal::from_commitment_bytes`, `SpendWitness`, `MAX_OUTPUTS`, `MAX_INPUTS`)

A lock is a proposal ([05-payments.md](05-payments.md)) with the lock part present. Its Pay branch is the proposal's own outputs and fee. Its Refund branch is the outputs and the fee of the lock part. Both branches spend all the proposal's inputs. The commitment bytes of a proposal end with the lock part, written after the Pay branch's fee:

| Field | Size | Value |
| --- | --- | --- |
| `kind` | 1 | `u8`: `0` no lock (this part ends here), `1` hash lock, `2` transaction lock, `3` point lock, `4` signature lock. Any other value is refused. |
| `terms` | 73, 77, 74 or 105 | The terms of the kind ([Terms](#terms)): 73 for kind 1, 77 for kind 2, 74 for kind 3, 105 for kind 4. |
| `refund_count` | 4 | `u32`, the number of Refund outputs, 1 to 64. |
| `refund_outputs` | 41 each | Each $`C \mathbin{\Vert} \mathrm{BE64}(\text{masked amount})`$, as the Pay outputs are written. |
| `refund_fee` | 8 | `u64`, the Refund branch's public fee in msat, below $`2^{48}`$. |

Nothing follows the lock part. A reader MUST refuse bytes that are shorter than the terms or the outputs need, a count of zero or one larger than the bytes that remain allow, and trailing bytes.

The lock's identifier is its proposal id ([05-payments.md](05-payments.md)): $`\mathrm{TH}(\texttt{"licash/source-proposal/v3"}, \text{commitment bytes})`$, 32 bytes, written `hex(32)` wherever a route names a lock (`lock` in a body, `{id}` in a path, read in either case). The lock part is bound into the proposal id with the rest of the commitment bytes, so the terms, the Refund outputs and the Refund fee are signed by every owner of an input with the Pay branch ([05-payments.md](05-payments.md)). The hub admits only a lock that is plainly authorized: a lock with a grant is refused (`not_a_lock`).

Structure rules on top of the proposal's own:

- Each branch has 1 to 64 outputs. A hub takes more than 16 outputs in a branch only while its info says it (`max_outputs`, [04-hub-api.md](04-hub-api.md)); more than it takes is refused.
- No output commitment is the identity, and no commitment occurs twice in the whole proposal, in either branch. A Refund output equal to a Pay output is refused.
- Each branch's public fee is below $`2^{48}`$ msat.
- The inputs are 1 to 64 distinct identities.
- The commitment bytes of a signature lock are at most 9,525 bytes, the body limit of the contracts ([05-payments.md](05-payments.md)), which its 105-byte terms can exceed when both branches have 64 outputs: such a proposal is refused (`invalid`).

Both branches balance. The witness ([05-payments.md](05-payments.md), [03-note-proofs.md](03-note-proofs.md)) shows each input at its input position, proves each output in range at its issuance index, and carries one balance proof per branch: the sum of the inputs equals the sum of the branch's outputs plus the branch's fee. The proofs' context is the proposal id. The issuance index of the output at position $`k`$ is $`k`$ in the Pay branch and $`2^{31} + k`$ in the Refund branch ([02-notes.md](02-notes.md)); the balance proof of the Pay branch is numbered 0 and that of the Refund branch 1. The witness lists the Pay branch's proofs before the Refund branch's: it is the input shows, then the range proofs of the Pay outputs and of the Refund outputs, then the two balance proofs, $`292 \times \mathit{inputs} + 6289 \times (\text{Pay outputs} + \text{Refund outputs}) + 192`$ bytes, and a reader MUST refuse any other length.

The fee on each branch is public and flat. The hub requires $`\mathit{paid} \ge \mathit{due}`$ on each branch, with $`\mathit{due} = \mathit{base} + \mathit{output\_msat} \times \mathit{outputs}`$ (saturating) read from its info: the Pay branch against `fees.lock` and the number of Pay outputs, the Refund branch against `fees.refund` and the number of Refund outputs ([04-hub-api.md](04-hub-api.md)). A branch paying more than due is admitted.

## Terms

**Reference:** `crates/licash/src/spend.rs` (`TimedTerms`, `PointTerms`, `SignatureTerms`, `TxTerms`, `Horizon`, `ChainProfile`, `lock_hash`), `crates/licash/src/chain.rs` (`Checkpoint::commitment`)

Every integer is big-endian. `profile` is the network tag of [01-primitives.md](01-primitives.md): `0x00`, `0x01`, `0x03` or `0x04`, any other value is refused. `checkpoint` is the commitment of a header checkpoint ([11-statement.md](11-statement.md)), not its bytes. A reader MUST refuse bytes of any other length than the kind's, and MUST refuse the terms that a rule below refuses.

### Hash terms

73 bytes. The reference and the domain tags call a hash lock a timed lock (`TimedTerms`, `licash/timed-lock-terms/v1`, `licash/timed-lock-admission/v1`): the two names are one kind.

| Field | Size | Value |
| --- | --- | --- |
| `profile` | 1 | The network the lock is read on. |
| `checkpoint` | 32 | The checkpoint commitment the lock is anchored to. |
| `expiry` | 4 | `u32`: the height the activation must be before. |
| `depth` | 4 | `u32`: the depth the lock is decided at. |
| `hash` | 32 | $`\mathrm{SHA256}(z)`$ for a 32-byte preimage $`z`$. |

A secret $`z`$ pays the terms when $`\mathrm{SHA256}(z) = \mathit{hash}`$.

### Point terms

74 bytes.

| Field | Size | Value |
| --- | --- | --- |
| `profile` | 1 | As above. |
| `checkpoint` | 32 | As above. |
| `expiry` | 4 | As above. |
| `depth` | 4 | As above. |
| `point` | 33 | The point $`T`$. |

$`T`$ MUST decode as a point of [01-primitives.md](01-primitives.md) (a compressed point with prefix `0x02` or `0x03` on the curve) and MUST NOT be the identity (the 33 zero bytes are refused). A 32-byte secret pays the terms when it is a scalar below $`n`$, nonzero, and $`t \cdot G = T`$ (as 33 bytes, compared byte for byte). A scalar of $`n`$ or more, and zero, never pay a point lock.

### Signature terms

105 bytes.

| Field | Size | Value |
| --- | --- | --- |
| `profile` | 1 | As above. |
| `checkpoint` | 32 | As above. |
| `expiry` | 4 | As above. |
| `depth` | 4 | As above. |
| `key` | 32 | The x-only key $`K`$ whose signature pays. |
| `commitment` | 32 | An opaque application commitment. For [signed receipts](#signed-receipts) this commits to the order. The hub sees the bytes and leaves their meaning to the parties. |

$`K`$ MUST be the x-only key of a point on the curve (the point with that x-coordinate and even y, [01-primitives.md](01-primitives.md)). The digest the key signs to pay a lock whose proposal id is $`\mathit{id}`$ is:

```math
\mathit{digest} = \mathrm{TH}(\texttt{"licash/signature-lock-accept/v1"}, \mathit{id}, \mathit{commitment})
```

with $`\mathit{id}`$ and $`\mathit{commitment}`$ 32 bytes each. A 64-byte signature pays the terms of the lock whose proposal id is $`\mathit{id}`$ when it is a BIP340 signature of $`\mathit{digest}`$ under $`K`$ ([01-primitives.md](01-primitives.md)). A signature is not unique: another valid BIP340 signature of the same digest, with another nonce, pays the same lock, and whichever the hub is shown or an activation publishes is the lock's. The id is in the digest, so a signature pays the one lock it signs and no other, even of the same terms. No 32-byte secret pays a signature lock, and no signature pays a hash, point or transaction lock.

#### Choosing the signer

The Pay and Refund outputs are fixed when the payer makes the proposal. The key $`K`$ controls approval of Pay. It can belong to the recipient, a third party such as an arbitrator or oracle, or a group producing one BIP340 signature. The hub checks the same digest in each case. An oracle must sign this particular proposal. An existing signature over an event alone cannot pay it.

The parties agree on the signer, application commitment, hub, amount, recipient and deadline before locking. They should use a fresh commitment for each agreement. Reusing the same key or commitment makes locks linkable. The signer checks the certified proposal id and terms against the agreement. A signer without the recipient's scan secret cannot independently read the recipient's amount from the lock. The recipient checks its own outputs and confirms the id to the signer before approval. Anyone who obtains the signature can submit it. The signer should give it to the payee in time to settle or [activate on Bitcoin](#activation-on-bitcoin). A signature proves the designated key's approval. Calling it the recipient's receipt also requires the recipient and order checks in [Offers](#offers).

For example, Alice locks a payment to Bob, refundable to Alice. The parties have two choices at setup.

| Key in the lock | Who can authorize Pay to Bob? | Who can obtain an early Refund to Alice? |
| --- | --- | --- |
| Carol's key | Carol. Alice and Bob alone cannot pay Bob from this lock. | Bob releases his Pay outputs. Alice releases any Pay change. |
| A 2-of-3 threshold key of Alice, Bob and Carol | Any pair, including Alice and Bob without Carol. Even Alice and Carol together can only approve the agreed Pay outputs. | The same Pay output owners must release. A threshold signature does not authorize Refund. |

If nobody approves or releases, the ordinary refund is available after expiry at depth without activation. [Early release](#releasing-a-lock-early) requires a cooperating hub, and Bob gives up his claim when he releases. A successful refund prevents any later approval from paying the lock.

**Reference wallet:** Alice calls `Wallet::lock_signature` with Bob's address, the amount, $`K`$, the commitment and an optional expiry height. She passes the hub URL and lock id to Bob and the signer. `Wallet::signature_terms` returns the checked id and terms even for a signer who receives no output. Bob checks `Wallet::incoming`. The signer signs `terms.digest(&id)` and Bob calls `Wallet::claim_signature` with the exact amount and signature. Alice follows the lock with `Wallet::follow_lock` and can read the approval with `Wallet::signature_for_lock`, including after public disclosure. `Wallet::signed_receipt` returns no receipt for a generic approval. The [wallet tests](../../crates/licash-wallet/tests/receipts.rs) exercise both arrangements, including a test-only dealer setup with `frost-secp256k1-tr` for 2-of-3. Key setup and signing rounds are outside the hub protocol.

### Transaction terms

77 bytes.

| Field | Size | Value |
| --- | --- | --- |
| `profile` | 1 | As above. |
| `checkpoint` | 32 | As above. |
| `start` | 4 | `u32`: an inclusion must be in a block of a height above it. |
| `expiry` | 4 | `u32`: an inclusion must be in a block of a height below it. |
| `depth` | 4 | `u32`: the depth the inclusion is buried at. |
| `txid` | 32 | The id of $`X`$: $`\mathrm{SHA256}(\mathrm{SHA256}(b))`$ of its serialization without witnesses $`b`$, the digest bytes as they are, not reversed. |

No secret pays a transaction lock.

### Validity

A reader MUST refuse terms where:

- `expiry` or `depth` is zero.
- $`\mathit{expiry} + \mathit{depth}`$ exceeds $`2^{32} - 1`$.
- of a transaction lock, $`\mathit{start} \ge \mathit{expiry}`$.
- `profile` is not a tag of [01-primitives.md](01-primitives.md).
- of a point lock, $`T`$ is not a valid non-identity point.
- of a signature lock, $`K`$ is not the x-coordinate of a point on the curve.

### Digests

The root of the terms is a hash of their bytes (the 73, 74, 77 or 105 bytes above, without the `kind` byte) under a tag of their kind:

| Kind | Root |
| --- | --- |
| Hash | $`\mathrm{TH}(\texttt{"licash/timed-lock-terms/v1"}, \mathit{terms})`$ |
| Point | $`\mathrm{TH}(\texttt{"licash/point-lock-terms/v1"}, \mathit{terms})`$ |
| Signature | $`\mathrm{TH}(\texttt{"licash/signature-lock-terms/v1"}, \mathit{terms})`$ |
| Transaction | $`\mathrm{TH}(\texttt{"licash/tx-lock-terms/v1"}, \mathit{terms})`$ |

The root is what the certificate signs ([The certificate](#the-certificate)).

## The hub's lock terms

**Reference:** `crates/licash-api/src/lib.rs` (`Locks`, `Locks::latest_expiry`, `Locks::tx_depth`, `Locks::forced`, `FEATURE_TX_LOCKS`, `FEATURE_POINT_LOCKS`, `FEATURE_SIGNATURE_LOCKS`, `FEATURE_REFUND_RELEASED`), `crates/licash-hub/src/locks.rs` (`Hub::admit_window`), `crates/licash-hub/src/lib.rs` (`Hub::advertise`, `Reads`), `apps/contracts/src/hub/outputs.rs` (`allowed`)

The hub's info ([04-hub-api.md](04-hub-api.md)) carries `locks`, an object, as of the hub's scan of Bitcoin. It is `null` while the hub follows no chain, and then the hub admits no lock. A reader MUST read an absent `locks` as `null`.

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `checkpoint` | `hex` | yes | A header checkpoint as [11-statement.md](11-statement.md) writes it: the hub's newest, which new locks should name. |
| `height` | `u32` | yes | The height the hub's scan has reached. |
| `window` | `u32` | yes | Blocks: a lock's expiry, depth and `reaction` fit within `window` of the height the hub admits it at. |
| `reaction` | `u32` | yes | Blocks the hub needs to produce and confirm a response. |
| `min_depth` | `u32` | yes | The least depth of a hash, point or signature lock. |
| `max_headers` | `u32` | yes | Every lock is decided within this many blocks of its checkpoint. |
| `tx_min_depth` | `u32` | no | The least depth of a transaction lock. Left out when a hub does not say it. |

The depth a transaction lock is buried at is at least $`\max(\mathit{tx\_min\_depth}, 1)`$, where `tx_min_depth` is `min_depth` when absent. The depth of a hash, point or signature lock is at least $`\max(\mathit{min\_depth}, 1)`$.

The info's `features` ([04-hub-api.md](04-hub-api.md)) name what a hub reads:

| Feature | The hub names it when |
| --- | --- |
| `tx-locks` | Every contract of the hub that is not ended is of a graph that reads transaction locks (graph 20 or later) and the hub quotes one. A hub that does not name it MUST refuse a transaction lock. |
| `point-locks` | Every contract of the hub that is not ended is of graph 21 or later and the hub quotes one. A hub that does not name it MUST refuse a point lock. |
| `signature-locks` | The hub quotes graph 22 or later, whatever the graphs of its live contracts: that graph's statement reads a signature lock, a Pay signature in a response's evidence and its disclosure of two slots ([10-recovery.md](10-recovery.md)). A hub that does not name it MUST refuse a signature lock (`unavailable`). |
| `refund-released` | The hub answers `POST /v1/refund/released`. |
| `lock-void` | The hub answers `POST /v1/lock/void`. |

A lock admitted while a feature was named is served whatever is read later. A wallet makes a lock of a kind only at a hub naming its feature, asks for an early refund only of a hub naming `refund-released`, and voids a refused lock request only at a hub naming `lock-void`.

### Acceptable expiry, depth and start

Let $`\mathit{now}`$ be the height the hub's scan has reached when it admits the lock (at least `locks.height` of an earlier info), $`h_c`$ the height of the checkpoint the terms name, and `reaction`, `window`, `max_headers` the hub's. The hub admits a lock when all hold:

1. The terms' `checkpoint` is one the hub added, not only its newest, and the checkpoint's network is the terms' `profile`.
2. $`\mathit{depth} \ge \mathit{min\_depth}`$, for a transaction lock $`\mathit{depth} \ge \mathit{tx\_min\_depth}`$.
3. The hub's scan is synced to the chain's tip as its backend says ([Making a lock](#making-a-lock-post-v1lock)).
4. Of a transaction lock, $`\mathit{start} \ge \mathit{now}`$.
5. $`\mathit{expiry} > \mathit{now}`$, and $`\mathit{expiry} + \mathit{depth} + \mathit{reaction} \le \mathit{now} + \mathit{window}`$. Neither sum may overflow a `u32`: a lock is refused when $`\mathit{expiry} + \mathit{depth} + \mathit{reaction}`$ or $`\mathit{now} + \mathit{window}`$ does.
6. $`\mathit{expiry} + \mathit{depth} + \mathit{reaction} \le h_c + \mathit{max\_headers}`$.

A wallet derives the latest expiry the hub admits for a lock of `depth`, from the info, as:

```math
\mathrm{latest\_expiry}(\mathit{depth}) = \min(\mathit{height} + \mathit{window}, \mathit{checkpoint\_height} + \mathit{max\_headers}) - (\mathit{depth} + \mathit{reaction})
```

where $`\mathit{checkpoint\_height}`$ is the height of the checkpoint of `locks.checkpoint`, every sum saturating at $`2^{32} - 1`$ and the difference at zero. A lock expires at a height in $`(\mathit{height}, \mathrm{latest\_expiry}(\mathit{depth})]`$. A lock that names an older checkpoint than `locks.checkpoint` is bound by that checkpoint's height in rule 6, so its latest expiry is lower.

**Reference wallet:** `expiry` is an absolute block height. For an explicit choice the wallet rejects a height outside the hub's range or one whose refund at depth would miss the wallet's contract horizon. Without a choice it uses the latest height within both limits for a generic lock. Receipt orders also cap the default at one network day from the hub's height. For example, at height 900,000 with a 144-block window, depth 3 and reaction 6, the latest expiry is 900,135 if the checkpoint and contracts allow it. An expiry of 900,060 gives a refund height of 900,063 absent activation. Leave time for the payee's [claim margins](#before-revealing-a-secret), including time to go online and collect signatures.

The wallet's `invoice` and static-address `preview` actions accept `expiry`. The caller passes the reviewed height unchanged to `send` even if a block arrives in between. A supplied invoice already commits to its expiry. Preview it without an override and pass that height to `pay`.

`window` is the most blocks a lock lives from its admission, and the hub's response window as a swap provider reads it. $`\mathit{forced}`$ is the blocks the hub's terms add to the lead of a payer that did not issue the lock ([Timing across hubs](#timing-across-hubs)):

```math
\mathit{forced} = \max(\mathit{min\_depth}, 1) + \mathit{reaction} + \mathit{window} \quad \text{(saturating)}
```

**Reference default:** `window` 144, `reaction` 6, `min_depth` 3, `tx_min_depth` 6, `max_headers` 4032 blocks, a checkpoint buried by 6 blocks before locks may name it, and a scan that counts as synced for 120 seconds after it last reached its backend's tip. These are the operator's: a wallet reads them from the info.

## Making a lock (POST /v1/lock)

**Reference:** `crates/licash-api/src/lib.rs` (`Lock`, `Locked`), `crates/licash-hub/src/locks.rs` (`Hub::lock`, `Hub::admit_window`, `Hub::record`, `Hub::reserve`, `Hub::check_fees`), `crates/licash-hub/src/txlocks.rs` (`Hub::lock_tx`, `watched`), `crates/licash-hub/src/citable.rs` (`Citable::check`), `apps/hub/src/lib.rs` (`lock`)

The request body is a JSON object.

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `keyset` | `hex(32)` | yes | The id of the note keyset the proposal names. |
| `signed` | `hex` | yes | The signed proposal ([05-payments.md](05-payments.md)): its commitment bytes, a plain authorization, and one owner signature per input. |
| `witness` | `hex` | yes | The proposal's witness, which covers both branches ([05-payments.md](05-payments.md)). |
| `transaction` | `hex` | of a transaction lock only | The transaction $`X`$ serialized without witnesses. |

The answer is `{"certificate": hex}` ([The certificate](#the-certificate)).

A hub that serves a request with `transaction` serves it as a transaction lock; one without, as a hash, point or signature lock.

### Checks of a hash, point or signature lock

The hub makes these checks in this order. Each failure answers a problem ([04-hub-api.md](04-hub-api.md)) with the code shown and nothing is recorded. The status follows from the code as 04-hub-api.md's table gives it: 400 `invalid`, 404 `unknown_keyset` and `unknown_lock`, 503 `unavailable`, and 409 for every other code of this chapter.

| # | Check | Code |
| --- | --- | --- |
| 1 | The body is a JSON object with the fields above and hex of the right length (`keyset` 32 bytes). | `invalid` |
| 2 | The keyset is one the hub issues under. | `unknown_keyset` |
| 3 | `signed` decodes under the keyset and its owner signatures verify (a signature lock whose commitment bytes exceed 9,525 does not decode); the witness decodes with the counts the proposal's shape gives. | `invalid` |
| 4 | The proposal has a lock part. | `not_a_lock` |
| 5 | The terms are not a transaction lock's (the request has no `transaction`). | `not_a_lock` |
| 6 | The authorization is plain. | `not_a_lock` |
| 7 | The proposal id is not that of a lock already admitted. If it is, the hub answers the stored certificate now ([Repeating](#repeating)). If the request was voided ([Voiding a lock request](#voiding-a-lock-request-post-v1lockvoid)), the hub refuses it. | none, `settled` |
| 8 | Of a point lock, the hub names `point-locks`; of a signature lock, `signature-locks`. | `unavailable` |
| 9 | Each branch has no more outputs than the hub takes. | `invalid` |
| 10 | Each branch's fee is at least its due ([The lock proposal](#the-lock-proposal)). | `fee` |
| 11 | The witness verifies: each input is a note the hub issued, each output is in range, each branch balances against its fee. | `invalid` |
| 12 | The spend is one the hub can cite as evidence: its encoding as owner-signed evidence is within the limit its contracts read, reads back, and voids its first input. | `invalid` |
| 13 | The hub's own view: the checkpoint is known and of the terms' network (`checkpoint`), `depth` is at least the hub's least (`timing`), the scan is synced (`unavailable`), the hub has a chain (`unavailable`), the expiry is in the hub's window (`timing`) and the decision height is within the checkpoint's header budget (`timing`). These are rules 1 to 6 of [Acceptable expiry, depth and start](#acceptable-expiry-depth-and-start), checked in that order. | as shown |
| 14 | No output commitment of either branch is issued or reserved already. | `reissued` |
| 15 | No input is spent by another proposal or held by a claim on Bitcoin. | `spent` |

The hub makes checks 13 to 15 and the records atomically: a failure leaves the inputs unretired and the outputs unreserved. On success the hub records the lock, reserves the commitments of both branches, retires the inputs, and signs the certificate. If an activation of the lock's secret was scanned before (at any height), the hub records the secret with the lock. Of a signature lock, the hub records each signature that an activation scanned strictly between the checkpoint's height and `expiry` published and that pays the lock's terms for its proposal id ([Activation on Bitcoin](#activation-on-bitcoin)); one outside that window is not read.

A hub is synced when its scan reached the tip of its backend within the operator's lag (reference default 120 seconds) and the block at that tip is still in the scan. A hub that is not synced MUST NOT admit a lock.

### Checks of a transaction lock

The hub makes these checks in this order, after checks 1 to 3 above:

| # | Check | Code |
| --- | --- | --- |
| 4 | The proposal has a lock part. | `not_a_lock` |
| 5 | The terms are a transaction lock's. | `invalid` |
| 6 | The authorization is plain. | `not_a_lock` |
| 7 | The proposal id is not that of a transaction lock already admitted (else the stored certificate is answered), nor of a request voided. | none, `settled` |
| 8 | The hub names `tx-locks`. | `unavailable` |
| 9 | `transaction` is at most the number of bytes its contracts read (the least `max_transaction_bytes` of the limits of its contracts' Bases, [07-contract.md](07-contract.md)), is not 64 bytes long, parses as a transaction in the canonical form without witnesses (parsing it and serializing it again without witnesses gives the same bytes), has the terms' `txid`, is not a coinbase, and has at least one input. | `invalid` |

Then the checks 9 to 15 of a hash lock follow, in that order and with those codes, with a transaction lock's rules for `depth` (`tx_min_depth`) and `start` ($`\mathit{start} \ge \mathit{now}`$).

A transaction of exactly 64 bytes is refused because no merkle proof can tell it from an inner node. The hub watches the chain from its admission for $`X`$ and for a conflict of it: a transaction other than $`X`$ that spends one of $`X`$'s inputs. The terms' `start` is at or after the hub's scan, so that no block that the hub did not watch can hold a conflict.

### Repeating

The same proposal id is the same lock. A hub that has the lock answers the certificate it signed the first time, byte for byte, after the checks that come before it in the tables above and with none after it: not the witness, not the transaction, not a gate that has closed since. A request that differs in the proposal is another lock.

## The certificate

**Reference:** `crates/licash/src/source.rs` (`Certificate`, `Metadata`, `input_root`, `TAG`, `TX_TAG`, `POINT_TAG`, `SIGNATURE_TAG`, `HEAD_BYTES`)

The certificate is the hub's acknowledgment of the debt of one lock. It is signed by the issuer key of the note keyset ([02-notes.md](02-notes.md)), the key that certifies pending debts.

### Bytes

| Field | Size | Value |
| --- | --- | --- |
| `tag` | 11 | `LICASH-SRC\x03` for a hash lock, `LICASH-SRC\x04` for a transaction lock, `LICASH-SRC\x05` for a point lock, `LICASH-SRC\x06` for a signature lock. |
| `keyset` | 32 | The note keyset id. |
| `source` | 32 | The proposal id of the lock. |
| `count` | 4 | `u32`, the number of inputs, at least 1. |
| `inputs` | 64 each | The identities $`P \mathbin{\Vert} Q`$ of the proposal's inputs, in strictly increasing byte order, not in the proposal's order. |
| `terms` | 73, 77, 74 or 105 | The lock's terms, of the tag's kind. |
| `signature` | 64 | A BIP340 signature by the issuer key. |

The total is $`216 + 64n`$ bytes for a hash lock, $`220 + 64n`$ for a transaction lock, $`217 + 64n`$ for a point lock and $`248 + 64n`$ for a signature lock, with $`n`$ inputs. The bytes between the tag and the signature are the metadata of the lock: they carry no amount, no blinding and no output.

### What the hub signs

The message is a 32-byte digest, signed as [01-primitives.md](01-primitives.md) specifies, under the issuer key:

```math
\mathit{message} = \mathrm{TH}(\mathit{domain}, \text{keyset id}, \text{source id}, \text{input root}, \text{terms root})
```

$`\mathit{domain}`$ is `licash/timed-lock-admission/v1` for a hash lock, `licash/tx-lock-admission/v1` for a transaction lock, `licash/point-lock-admission/v1` for a point lock and `licash/signature-lock-admission/v1` for a signature lock. $`\text{terms root}`$ is the root of [Digests](#digests). The four inputs after the domain are 32 bytes each, as they are. $`\text{input root}`$ is:

```math
\text{input root} = \mathrm{TH}(\texttt{"licash/source-inputs/v3"}, \mathrm{BE32}(n) \mathbin{\Vert} \mathit{input}_1 \mathbin{\Vert} \ldots \mathbin{\Vert} \mathit{input}_n)
```

with the identities of `inputs` in strictly increasing order and $`n \ge 1`$. An earlier format signed $`\mathrm{TH}(\texttt{"licash/lock-admission/v2"}, \text{keyset id}, \text{source id}, \text{input root})`$, without the terms: a signature over that is not a certificate. The domain makes a signature of one kind invalid under another.

### Verifying

Anyone with the note keyset verifies a certificate. A reader MUST, in this order:

1. Read the tag and refuse an unknown one, and refuse a length that is not $`\mathit{fixed} + 64n`$ for the tag's terms size, or $`n = 0`$.
2. Refuse inputs that are not a valid identity.
3. Refuse terms that [Validity](#validity) refuses.
4. Refuse inputs that are not strictly increasing.
5. Refuse a `keyset` that is not the id of the note keyset it expects.
6. Verify the signature under the issuer key of the keyset over the message above.

To match a certificate to a lock it holds, a reader also compares the metadata with the proposal's: the proposal id, the proposal's inputs sorted, and the terms, for a signed proposal whose owner signatures verify. A certificate whose metadata differs from the proposal's is not that proposal's.

### What it is for

A certificate does not show that the input notes were issued, that they were unspent, or that the lock's terms are acceptable: it is the hub's word that it admitted the lock, so that it owes one branch. The payer keeps it as its receipt. The payee, with the proposal and the payer's owner signatures (which the hub shows in the lock's state), shows the lock on Bitcoin without any note of the payer's: the certificate, matched to the proposal and its signatures, authenticates the lock as the hub's debt. The claim that cites it is in [09-claim.md](09-claim.md), and what it is owed in [10-recovery.md](10-recovery.md). The metadata, without tag and signature, is the part of the certificate a claim commits to for each source. Two certificates of one source with different metadata conflict, even if both are signed.

## Activation on Bitcoin

**Reference:** `crates/licash/src/chain.rs` (`activation_script`, `activation_secret`, `signature_activation_script`, `activation_signature`), `crates/licash-hub/src/locks.rs` (`Hub::observe`, `Hub::rewind`, `observe_signature`, `read_signatures`, `activated`, `expired_at_depth`), `crates/licash-hub/src/txlocks.rs` (`observe`, `owed`, `sighting`), `crates/licash/src/recovery.rs` (`tx_lock_owes`)

A secret can be published on Bitcoin, so that the lock is decided by the chain when the hub does not answer.

### The activation output

An activation is an output of any transaction whose script is exactly:

| Field | Size | Value |
| --- | --- | --- |
| `OP_RETURN` | 1 | `0x6a` |
| push | 1 | `0x2b`, a direct push of 43 bytes |
| `magic` | 11 | `LICASH-ACT\x01` |
| `secret` | 32 | The secret. |

A script of any other length or shape is not an activation. A hub scans every output of every transaction of each block, the coinbase included.

A signature lock is activated by a signature in place of a secret. A signature activation is an output of any transaction whose script is exactly:

| Field | Size | Value |
| --- | --- | --- |
| `OP_RETURN` | 1 | `0x6a` |
| push | 1 | `0x4b`, a direct push of 75 bytes |
| `magic` | 11 | `LICASH-ACT\x02` |
| `signature` | 64 | The BIP340 signature, $`R_x \mathbin{\Vert} s`$. |

The script is 77 bytes. A reader takes the signature only from a script of exactly that form, and checks nothing of the 64 bytes when it reads them: whether they pay a lock is decided against the lock's terms. A script with the magic `\x01` is never read as a signature activation, nor one with `\x02` as a secret's, and a push by `OP_PUSHDATA1` is neither. The output is public on Bitcoin: whoever publishes it publishes the signature to every reader of the chain, and the signature then proves the payee's acceptance of the lock it names to anyone who holds the order ([Signed receipts](#signed-receipts)).

### What an activation decides

The hub records each activation it scans: the secret, the transaction and output, and the block's height. It keeps them when a block leaves the best chain: an activation seen on any branch of the chain the hub ever scanned counts.

An activation is of a hash lock when $`\mathrm{SHA256}(\mathit{secret})`$ is its hash, and of a point lock when $`\mathit{secret}`$ is a nonzero scalar below $`n`$ and $`\mathit{secret} \cdot G`$ is its point (a secret that is no such scalar is an activation of hash locks only). A signature activation names no lock: it is of each signature lock whose terms its signature pays for the lock's own proposal id, so that the same 64 bytes never activate two locks. It is in the lock's window when the height of its block $`h`$ satisfies $`\text{checkpoint height} < h < \mathit{expiry}`$. The checkpoint height is that of the checkpoint the terms name; a block at the checkpoint's height or below is not in the window.

- A lock with an activation in its window pays: the hub's `settle` accepts the secret (of a signature lock, `accept` the signature) whatever the scan's height (unless the lock was refunded already), and its `refund` refuses (`activated`). The hub's own `preimage` of the lock's state is not this test: it is set by an activation of the secret at any height, in the window or not, and by one scanned before the lock was admitted ([Lock state](#lock-state-get-v1lockid)).
- A claim on Bitcoin accepts an activation only when its block is buried to the lock's depth on the chain the claim is judged on ([11-statement.md](11-statement.md)).
- Of a signature lock, the hub records every signature activation it scans, on any branch, and for each unpaid lock in whose window it is that the signature pays, keeps the signature as the lock's own (a lock's state then shows it as `acceptance`, [Lock state](#lock-state-get-v1lockid)). A signature lock has no `preimage`: the hub keeps its signature and its settlement apart from a secret, and a hub never reads a signature as a secret nor the other way.
- A lock with no activation in its window is refunded once the scan reaches $`\mathit{expiry} + \mathit{depth}`$. By then an activation in the window is buried to the lock's depth or more.
- The hub reads an activation as soon as it scans it. A refund also needs a scan with every block from the checkpoint to its tip.
- A lock refunded on a release ([Releasing a lock early](#releasing-a-lock-early)) is never paid, and an activation of it is ignored.

The hub MUST NOT refund a lock for which an activation in the window is in its scan. A hub that did refund one, because a block was reorganized into the scan later, owes both branches.

A transaction lock reads no activation. The hub records, for each lock still watched, the block of any transaction in a block with $`\mathit{start} < \mathit{height} < \mathit{expiry}`$ that is $`X`$ (an inclusion) or that spends one of $`X`$'s inputs and is not $`X`$ (a conflict), with the proof the hub cites as evidence ([11-statement.md](11-statement.md)); a transaction that cannot be shown in such a proof within the byte limit the contracts read is not recorded. A record is deleted when its block leaves the best chain, and counts only when its block is buried: a record counts at the scan's height $`\mathit{top}`$ when $`\mathit{top} - \mathit{height} + 1 \ge \mathit{depth}`$. Where more than one record of a kind counts, the one of the lowest height (then block hash) is used.

The branch of a transaction lock is:

| Records that count | Branch |
| --- | --- |
| An inclusion of $`X`$, no conflict | Pay |
| A conflict, no inclusion | Refund |
| Neither, and the height judged is at least $`\mathit{expiry} + \mathit{depth}`$ | Pay |
| Neither, below that | Not decided |
| Both an inclusion and a conflict | Not decided |

The height judged is the scan's tip when every block above `start` up to the tip is in the scan, and zero otherwise, so that a scan with a gap decides nothing by default. A transaction lock is never refunded by expiry alone.

## Signed receipts

**Reference:** `crates/licash/src/receipt.rs` (`Order`, `Invoice`, `ORDER_BYTES`, `INVOICE_BYTES`, `Order::signature_terms`, `Order::accept`, `Order::verify_acceptance`, `Invoice::issue`, `Invoice::point`, `Invoice::complete`, `Invoice::verify_receipt`), `crates/licash/src/crypto.rs` (`schnorr_challenge`), `crates/licash-wallet/src/locks/receipts.rs` (`Proof`, `Wallet::receipt_invoice`, `Wallet::pay_receipt_invoice`, `Wallet::send_for_receipt`, `Wallet::accept_receipt_invoice`, `Wallet::accept_receipt_order`, `Wallet::recover_receipt`, `Wallet::signed_receipt`)

A payer can ask that its payment return the payee's signature: a BIP340 signature, under a key of the payee's spend root, that the payee reveals only by taking the payment. The payer holds it then as a receipt that it can show to anyone who has the order, whether or not the hub cooperates. The signature is of an order, a record of what is bought and from whom, which a lock does not carry: a lock holds only a key or a point and the order's 32-byte commitment. The two kinds of lock that return a signature differ in what the signature names.

| | Order only (an invoice) | A proposal (an offer) |
| --- | --- | --- |
| Who starts | The payee: it issues an invoice. | The payer: it sends an order to a static address. |
| Lock | A point lock to the point $`T`$ of the invoice ([Invoices](#invoices)). | A signature lock whose key and commitment come from the order ([Offers](#offers)). |
| What is signed | The order's commitment alone. | The proposal id of the lock and the order's commitment. |
| What the signature proves | The payee acknowledged this order. It names no lock, no proposal and no payment: whoever holds the invoice completes it, and a second payment of the same order carries the same signature. | The payee accepted this exact proposal. A signature of one lock pays no other lock, and the payee that does not accept signs nothing. |
| What the payee must do | Take any payment that pays $`T`$: revealing the scalar $`s`$ is the signature. | Sign the proposal it is shown, which is a choice: it may ignore it until the lock expires and the payer is refunded. |
| What reaches Bitcoin or the hub | The 32-byte scalar $`s`$, as a point lock's secret ([Activation on Bitcoin](#activation-on-bitcoin)). | The whole 64-byte signature ([Activation on Bitcoin](#activation-on-bitcoin), [10-recovery.md](10-recovery.md#disclosure)). |
| Attribution a wallet shows | `invoice`: "order only". | `offer`: "a proposal". |

### Orders

An order is 223 bytes, fixed, integers big-endian:

| Field | Size | Value |
| --- | --- | --- |
| `tag` | 15 | `licash/order/v1` as ASCII |
| `recipient` | 99 | The payee's address $`B_s \mathbin{\Vert} B_v \mathbin{\Vert} B_h`$ ([02-notes.md](02-notes.md)). |
| `keyset` | 32 | The note keyset id the payment is made under. |
| `profile` | 1 | The network tag ([01-primitives.md](01-primitives.md)). |
| `expiry` | 4 | `u32`: the expiry of the lock that pays it. |
| `amount` | 8 | `u64`, msat: what the Pay branch pays the payee. |
| `reference` | 32 | Fresh random bytes of the writer: no two orders share one. |
| `description` | 32 | An opaque 32-byte digest of the goods or services; the order does not interpret it. |

A reader MUST refuse bytes of another length, tag, or profile. An order is used only when `amount` is above zero and below $`2^{48}`$ and `expiry` is not zero. Its commitment is $`\mathrm{TH}(\texttt{"licash/order/commitment/v1"}, \mathit{order})`$, the 223 bytes with the tag: every field is in it, so no two different orders share one. The `reference` is random so that the commitment, and the key made of it ([Offers](#offers)), cannot be guessed from the other fields.

### Invoices

An invoice is the order with the payee's nonce for its acceptance, 336 bytes:

| Field | Size | Value |
| --- | --- | --- |
| `tag` | 17 | `licash/invoice/v1` as ASCII |
| `order` | 223 | The order, with its own tag. |
| `r_x` | 32 | The x-coordinate $`R_x`$ of the nonce point $`R`$ of the payee's acceptance, with $`R`$ the point of even y. |
| `auth` | 64 | A BIP340 signature by the x-only key of $`B_s`$ of the order's recipient over $`\mathrm{TH}(\texttt{"licash/invoice/auth/v1"}, \mathit{commitment}, R_x)`$. |

The payee draws the acceptance once: it signs $`\mathit{digest} = \mathrm{TH}(\texttt{"licash/invoice/accept/v1"}, \mathit{commitment})`$ with the spend secret $`b_s`$ (BIP340), keeps the signature $`(R_x, s)`$ and publishes only $`R_x`$ and `auth`. `auth` lets a payer know that $`R_x`$ is the payee's own and not an adversary's: a reader of an invoice MUST refuse one whose `auth` does not verify, whose order is not usable, or whose $`R_x`$ is not the x-coordinate of a point.

Anyone computes, with $`P`$ the point of even y of the x-only key of $`B_s`$, $`R`$ as above and $`e`$ the BIP340 challenge of $`(R_x, P_x, \mathit{digest})`$ ([01-primitives.md](01-primitives.md)), the point:

```math
T = R + e \cdot P = s \cdot G
```

The identity is refused. A payer locks its payment to $`T`$ with a point lock ([Point terms](#point-terms)) whose `expiry` is the order's, under the order's keyset, a Pay output to the recipient of the order's `amount`, and the order's network. Whoever claims the payment shows $`s`$, and $`(R_x, s)`$ is then the payee's signature of $`\mathit{digest}`$: a payer checks it as BIP340 under the x-only key of $`B_s`$, that its first 32 bytes are $`R_x`$, and that $`s \cdot G = T`$. A different signature of the same digest, with another nonce, is not this invoice's: the nonce is the invoice's. The signature names the order only. **Reference default:** the payee issues each invoice once, and a payer pays and a payee accepts one lock per invoice (a second is refused locally): the protocol does not force this.

### Offers

The payer sends an order to the payee's static address, so the payee issues nothing first. The order fixes a key of the payee for this order alone:

| Value | Formula |
| --- | --- |
| seed | $`\mathrm{TH}(\texttt{"licash/receipt-key/v1"}, \mathit{commitment})`$ |
| tweak | $`\mathrm{THs}(\texttt{"licash/tweak"}, B_s, \mathit{seed})`$ with $`B_s`$ as 33 bytes, which is $`\mathrm{bound\_tweak}`$ ([02-notes.md](02-notes.md)) |
| $`K`$ | The x-only key of $`B_s + \mathit{tweak} \cdot G`$ |
| secret | $`b_s + \mathit{tweak}`$ |

The payer makes a signature lock ([Signature terms](#signature-terms)) with `key` $`K`$ and `commitment` the order's, under the order's network, keyset and `expiry`, a Pay output to the recipient of the order's `amount`, and the `checkpoint` and `depth` it chooses. The hub sees $`K`$ and the commitment: it cannot tell whose key $`K`$ is, since it is the recipient's key shifted by a hash of a random order, and it cannot test a guess of the recipient. A payee that holds the order checks that $`K`$ is its own for it, and signs $`\mathrm{TH}(\texttt{"licash/signature-lock-accept/v1"}, \mathit{id}, \mathit{commitment})`$ with the secret above, for the lock whose proposal id is $`\mathit{id}`$: that BIP340 signature pays the lock and is the receipt. A verifier with the order and $`\mathit{id}`$ recomputes $`K`$ from `recipient` and the commitment, and checks the signature as BIP340 under $`K`$ over that digest. The `checkpoint` and `depth` are not in the order, so the signature binds the lock whatever they are, through $`\mathit{id}`$.

The payee accepts only a lock it is shown the order of: from the lock alone it knows $`K`$ and the commitment, which hide the order. A payee that accepts MUST check, before it signs, that the lock's terms are exactly those of the order for the lock's `checkpoint` and `depth`, that the proposal is under the order's keyset, that the lock pays it exactly the order's `amount`, and that the lock expires at the order's `expiry`. It signs once per lock and keeps the signature before it reveals it ([Before revealing a secret](#before-revealing-a-secret)).

### What a signature reveals

The signature is revealed in the places where a lock's secret is. The payee reveals it to the hub and so to the payer when it takes the payment ([POST /v1/lock/accept](#post-v1lockaccept)), and on Bitcoin when it publishes an activation ([Activation on Bitcoin](#activation-on-bitcoin)). A hub that holds it reveals it on Bitcoin as well when a payer files a claim of the lock's Refund branch on Bitcoin and the hub cites it against the claim: the hub's disclosure then carries the signature in two slots ([10-recovery.md](10-recovery.md#disclosure)), and the payer, which may have been shown nothing, learns it from there with no help of the hub. What is on Bitcoin, anyone reads. It is bound to the lock it signs by the lock's proposal id, not to the payee: without the order, a reader sees a key it cannot tie to an address and a commitment it cannot open, and with the order it proves that the payee accepted this lock.

An invoice's scalar is revealed in the same places, as a point lock's secret, in one 32-byte slot. It completes the payee's signature for whoever holds the invoice: a reader of Bitcoin alone learns a scalar and no signature.

## Lock state (GET /v1/lock/{id})

**Reference:** `crates/licash-api/src/lib.rs` (`LockState`, `LockKind`, `Settled`, `lock_id`, `LockState::decode`, `LockView::acceptance`), `apps/hub/src/lib.rs` (`lock_state`)

`id` is the proposal id as 64 hexadecimal digits, read in either case. A path that is not 32 bytes of hex answers `invalid`. The id of no lock answers `unknown_lock` (404). The answer is a JSON object:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `proposal` | `hex` | yes | The proposal's commitment bytes ([05-payments.md](05-payments.md)), whose lock part is the lock's terms and Refund branch. |
| `certificate` | `hex` | yes | The certificate ([The certificate](#the-certificate)). |
| `settled` | `"pay"`, `"refund"` or `null` | yes | The branch the hub issued: `null` until it issued one. The reference writes `null`; a reader MUST accept `null` or an absent field. |
| `preimage` | `hex(32)` or `null` | yes | Of a hash lock, a preimage, of a point lock its scalar, once the hub knows one: set when it settles the lock with it and when it scans any activation of it, whether or not the activation is in the lock's window, and when an activation was scanned before the lock was admitted. Always `null` of a transaction lock and of a signature lock. Written `null` when unknown, as `settled` is. |
| `acceptance` | `hex(64)` | no | Of a signature lock only: the signature its terms require of its proposal, once the hub knows one (from `POST /v1/lock/accept` or an activation in the lock's window). Left out while unknown, and for the other kinds. |
| `signatures` | list of `hex(64)` | no | The owner signatures of the proposal, one per input in the proposal's order. Left out when the hub has none. |
| `checkpoint` | `hex` | no | The checkpoint the terms name, as [11-statement.md](11-statement.md) writes it. Present when the hub still has it. |
| `kind` | `"hash"`, `"tx"`, `"point"` or `"signature"` | no | What the Pay waits for. Left out for a hash lock; a reader MUST read an absent `kind` as `hash`. A signature lock's is always `signature`. |
| `decision` | `"pay"` or `"refund"` | no | Of a transaction lock only: the branch issued, else the branch `decide` would issue now. Left out while the lock is undecided, and for the other kinds. |

A `preimage` in the state does not show that the Pay is owed: an activation outside the window is recorded too. What decides is the window ([Activation on Bitcoin](#activation-on-bitcoin)).

A wallet that reads a state MUST check before it relies on it:

1. The proposal decodes, and its id is the one asked for.
2. The `checkpoint`, if present, has the commitment the terms name.
3. The certificate verifies under the keyset of the proposal and names the proposal's id.
4. A `preimage`, if present, pays the terms ([Terms](#terms)).
5. The `kind` is `signature` exactly when the terms are a signature lock's. An `acceptance`, if present, pays the terms for the proposal's id, and a `settled` of `pay` of a signature lock has an `acceptance`. Any other state of a signature lock is invalid (`invalid`: "invalid signature lock acceptance").
6. `signatures`, if present, authenticate the certificate: one per input, each verifying under the owner key of its input over the plain authorization digest of the proposal id, and the certificate's metadata equal to the proposal's.

A state with no `signatures` or no `checkpoint` shows nothing on Bitcoin: a wallet MUST NOT reveal a secret against it ([What a wallet checks](#what-a-wallet-checks)).

## Settling, refunding and deciding

**Reference:** `crates/licash-api/src/lib.rs` (`Settle`, `Accept`, `Refund`, `Decided`, `Issued`, `Code`), `crates/licash-hub/src/locks.rs` (`Hub::settle`, `Hub::settle_signature`, `Hub::refund`, `issue_all`, `expired_at_depth`), `crates/licash-hub/src/txlocks.rs` (`Hub::decide`), `apps/hub/src/lib.rs` (`settle`, `accept_signature`, `refund`, `decide`)

A hub answers each of these with the issuances of one branch, or a problem. An issuance is the plain issuance $`(U, V', \pi_{\mathrm{is}})`$ of [03-note-proofs.md](03-note-proofs.md), 163 bytes, as `hex`. The answer lists them in the order of the branch's outputs: the issuance at index $`i`$ is of the commitment of output $`i`$, issued under the lock's proposal id as context and the output's issuance index ($`i`$ for Pay, $`2^{31} + i`$ for Refund). A hub MUST issue deterministically, so that every time it answers for a lock the issuances are the same bytes. The payee opens each issuance with the opening it derived ([02-notes.md](02-notes.md)) and MUST verify the resulting note before it counts it.

None of these routes reads a signature. The outputs of each branch were fixed when the lock was made, so issuing a branch pays only that branch's payee: whoever asks may ask.

### POST /v1/settle

The body is `{"lock": hex(32), "preimage": hex(32)}`: the lock's id and the secret (the preimage of a hash lock or the scalar of a point lock). The answer is `{"issuances": [hex]}` of the Pay branch.

| # | Check | Code |
| --- | --- | --- |
| 1 | The body decodes, `lock` and `preimage` are 32 bytes. | `invalid` |
| 2 | The id is a lock of the hub's. A transaction lock is not served here. | `unknown_lock` (404), `not_a_lock` for a transaction lock |
| 3 | The secret pays the lock's terms (a hash lock's preimage, a point lock's scalar). | `preimage` |
| 4 | The lock is not refunded. If it is paid, the stored issuances are answered now. | `settled` |
| 5 | Unless every Pay output pays the hub's own address: an activation of the lock in its window is in the hub's scan, or the scan's tip is below `expiry` (else `lock_expired`) and the hub is synced (else `unavailable`). | `lock_expired`, `unavailable` |

A hub that has no chain answers `unavailable`. On success the hub records the secret and that the lock is paid, in one atomic step with the issuances. A lock that pays the hub itself (every Pay output is one the hub's address derived) is settled by the hub whenever it learns the secret, with no check of expiry.

Repeating a request for a paid lock with a secret that pays it answers the same issuances and commits nothing. Check 3 comes before the lock's state: a wrong secret is `preimage` even for a settled lock. No secret pays a signature lock: `settle` of one answers `preimage`.

### POST /v1/lock/accept

The body is `{"lock": hex(32), "signature": hex(64)}`: the lock's id and the signature that pays its terms. The answer is `{"issuances": [hex]}` of the Pay branch. It serves signature locks only, with the checks of `settle` in the same order, check 3 being that the signature pays the terms for this lock's proposal id (`terms.pays(id, signature)`): a signature of another proposal, of another key, of a hash, point or transaction lock's, is `preimage`, as a secret that does not pay is. On success the hub records the signature with the settlement, in one atomic step with the issuances, and shows it as the lock's `acceptance` from then on ([Lock state](#lock-state-get-v1lockid)); it replaces any signature an activation gave it before. Repeating a request for a paid lock with a signature that pays it answers the same issuances and commits nothing, even with another valid signature than the one kept.

### POST /v1/refund

The body is `{"lock": hex(32)}`. The answer is `{"issuances": [hex]}` of the Refund branch.

| # | Check | Code |
| --- | --- | --- |
| 1 | The body decodes. | `invalid` |
| 2 | The id is a lock of the hub's. | `unknown_lock`, `not_a_lock` for a transaction lock |
| 3 | The lock is not paid. If it is refunded, the stored issuances are answered now. | `settled` |
| 4 | The scan's tip is at least $`\mathit{expiry} + \mathit{depth}`$. | `unexpired` |
| 5 | Every block above the checkpoint's height up to the tip is in the scan. | `unavailable` |
| 6 | No activation of the lock's secret, or of a signature that pays its terms for its proposal, is in its window. | `activated` |

A hub whose scan has no tip answers `unavailable`. The hub's reaction is not part of the condition: it is the hub's time to answer. A hub MUST NOT refund before all of these hold, except on a release. Asked again once refunded, the hub answers the stored issuances and commits nothing. A lock of the hub's own notes ([The hub's own locks](#the-hubs-own-locks)) is refunded under the same conditions to the hub itself: the answer is `{"issuances": []}`.

### POST /v1/lock/{id}/decide

For a transaction lock only. The path is as in [Lock state](#lock-state-get-v1lockid), and the request has no body. The answer:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `branch` | `"pay"` or `"refund"` | yes | The branch issued. |
| `issuances` | list of `hex` | yes | The issuances of that branch, as above. |

| # | Check | Code |
| --- | --- | --- |
| 1 | The id is a transaction lock of the hub's. | `unknown_lock`, `not_a_lock` for a hash or point lock |
| 2 | If the lock is settled, the stored branch and issuances are answered now. | none |
| 3 | The lock is decided by the hub's scan ([Activation on Bitcoin](#activation-on-bitcoin)). | `unexpired` |
| 4 | The branch has not changed in the transaction that records it. | `unexpired`, `settled` |

Asked before the lock is decided, the hub answers `unexpired` and records nothing: a wallet retries later. Asked again once decided, it answers the same. The hub does not need a synced scan to answer it.

## Voiding a lock request (POST /v1/lock/void)

**Reference:** `crates/licash-api/src/lib.rs` (`LOCK_VOID`, `FEATURE_LOCK_VOID`, `Code::Admitted`), `crates/licash-hub/src/locks.rs` (`Hub::void_lock`), `crates/licash-hub/src/evidence.rs` (`Hub::spend`), `apps/hub/src/lib.rs` (`lock_void`)

A lock request carries the owners' signatures of the whole proposal, both branches. A hub that refuses it (for its timing, its checkpoint, its fee, a gate that is closed) admits no lock, yet it holds a signed spend of the inputs that it could cite against a claim of them ([10-recovery.md](10-recovery.md)). A wallet that frees the inputs of a refused request would let such a hub keep the request and void the notes later. So a wallet keeps the inputs reserved after any refusal, and asks the hub to void the request: the hub issues the Refund branch the owners signed already, makes no signature of theirs, and retires the inputs by the request it holds.

The body is the same as the body of `POST /v1/lock`, and the answer is `{"issuances": [hex]}` of the Refund branch, as `POST /v1/refund` answers it. A hub that answers it names `lock-void`. A `transaction` in the body is ignored: a transaction lock's request is voided the same, with no look at its transaction.

| # | Check | Code |
| --- | --- | --- |
| 1 | The body decodes and the signed proposal verifies, as checks 1 to 3 of a lock. | `invalid`, `unknown_keyset` |
| 2 | The proposal has a lock part, and its authorization is plain. | `not_a_lock` |
| 3 | The id is not that of a lock the hub admitted (hash, point, signature or transaction, in any state, or its own). | `admitted` |
| 4 | If the request was voided already, the stored issuances are answered now, and nothing is committed. | none |
| 5 | Each branch has no more outputs than the hub takes. | `invalid` |
| 6 | The Refund branch's fee is at least its due ([The lock proposal](#the-lock-proposal)). The Pay branch's fee is not checked. | `fee` |
| 7 | The witness verifies, as check 11 of a lock. | `invalid` |
| 8 | The spend is one the hub can cite, as check 12 of a lock. | `invalid` |
| 9 | No output commitment of the Refund branch is issued or reserved already. | `reissued` |
| 10 | No input is spent by another proposal or held by a claim on Bitcoin. | `spent` |

The hub makes checks 3 and 9 to 10 and the records atomically. The hub makes none of check 13 of a lock: not the checkpoint, the timing, the depth, the sync of its scan, nor whether a point lock or a signature lock is read yet. On success the hub records the request as signed, reserves and issues the Refund branch's outputs, retires the inputs, and counts the refund fee as income. It reserves nothing of the Pay branch, which it never issues.

A voided request is never admitted afterwards: `POST /v1/lock` answers it `settled`, and `GET /v1/lock/{id}` of its id, `POST /v1/settle` and `POST /v1/refund` answer `unknown_lock`. A lock the hub admitted is never voided, whatever its state: `admitted`. The two exclude each other in one atomic step, so that no request is both.

Voiding is safe because no payee can be paid by a lock the hub did not certify: a payee's claim of a Pay output rests on the hub's certificate ([The certificate](#the-certificate)), a voided request has none, and the hub issues its Pay branch never. The owners signed the Refund branch with the rest, so issuing it adds no authority that the request did not give: the notes of the Refund outputs are the payer's, and its inputs are retired as the request's owner-signed spend, which the hub cites against any claim of them as it cites a lock's.

A wallet that spends several notes in one lock request asks the hub about them first (`POST /v1/inquire`, [10-recovery.md](10-recovery.md)), as every request carries the signature of each input and a hub may keep it. A note the hub proves spent by another proposal is dropped, the notes are chosen again once, and a second proof or an inquiry that fails ends the lock with nothing signed. A request of one note is not asked about. A wallet whose request was refused and whose void was refused as `spent` asks the hub about the inputs of the request again, and gives the lock up, dropping the notes proved spent and freeing the others, only on the hub's own proof of an input spent by another proposal; a hub that shows none, or fails to answer, leaves the lock as it is. The wallet records which proposal each proof names. From graph id 23 a recovery claims such a lock in part only if one proposal took all its spent inputs, as two that share its inputs void it whole ([10-recovery.md](10-recovery.md)), and otherwise claims its free inputs as notes; of spent inputs with no such record, it claims the lock in part only if one input is spent. What remains: a hub hostile already when the request is signed, which answers the inquiry with nothing and later cites the request, and two copies of a wallet that lock between one's inquiry and the other's lock, can still cost the other inputs of the request in a recovery claim. A rule of the statement may address it later.

## The hub's own locks

**Reference:** `crates/licash-hub/src/locks.rs` (`Hub::lock_own`, `Hub::lock_own_with`, `Hub::lock_signatures`, `Hub::refund`, `Hub::settle`), `crates/licash/src/value.rs` (`own_lock_context`)

A hub that takes a payment outside its ledger (a Lightning receipt, a deposit) pays its payee in notes by locking notes it issues itself under the payment's hash. The hub's own lock has no route: no client posts it. A payee finds it as it finds any lock, by its id, and reads it with `GET /v1/lock/{id}` ([Lock state](#lock-state-get-v1lockid)) and claims it with `POST /v1/settle`. What differs from a lock a payer makes:

- It is a hash lock. The hub makes no point lock and no transaction lock of its own notes, and at most one own lock under a hash: asking again for the same hash gives the same lock, settled or not.
- Its inputs are identities the hub made up, never issued to anyone, and its owner signatures are the hub's own under a plain authorization. It has no witness: nothing hides its amounts. The state shows `signatures`, `checkpoint` and the certificate as for any lock, so that its payee can show the lock on Bitcoin.
- The amount of each Pay output is public to the hub, 1 msat to $`2^{48} - 1`$ msat. Where the lock is made for outputs a payee derived, the hub verifies each amount with the public proof of [03-note-proofs.md](03-note-proofs.md) under the context `own_lock_context(hash)` at the output's position. The output carries the masked amount the payee made for it ([02-notes.md](02-notes.md)); the hub does not check the mask, and a wrong mask only keeps the payee from finding its note. The payee derives its notes from the proposal as for any lock ([Reading a lock as a payee](#reading-a-lock-as-a-payee)).
- Both branches have a fee of zero, and the hub counts no fee on settle or refund.
- The Refund outputs are the hub's own. The hub issues nothing on Refund: `POST /v1/refund` of the lock answers `{"issuances": []}` once the lock expired at depth ([POST /v1/refund](#post-v1refund)), and the state then shows `settled` `"refund"`.
- The hub makes it under the timing rules of [Acceptable expiry, depth and start](#acceptable-expiry-depth-and-start) (the checkpoint, the hub's least depth, a synced scan, the window and the header budget).
- `POST /v1/settle` serves it as it serves any lock whose Pay outputs are not all the hub's: the payee shows the preimage while the hub's scan is below `expiry`, or after an activation in the window. `POST /v1/refund/released` refuses it with `invalid`.

A lock a payer makes whose every Pay output is the hub's address is not an own lock: it is a lock that pays the hub, which the hub settles whenever it learns the secret ([POST /v1/settle](#post-v1settle)) and which a release does not refund.

## Releasing a lock early

**Reference:** `crates/licash/src/release.rs` (`Release`, `OpeningProof`, `covers_pay`), `crates/licash/src/authorization.rs` (`plain_digest`), `crates/licash-api/src/lib.rs` (`RefundReleased`), `crates/licash-hub/src/locks.rs` (`Hub::refund_released`), `crates/licash-wallet/src/locks.rs` (`Wallet::release_incoming`, `Wallet::refund_released`)

The owners of the Pay outputs of a hash, point or signature lock can give them up so the hub refunds the payer before expiry. Each owner signs a release under the output's owner key. This gives up those notes only for this lock's refund. A signature lock needs no approval from $`K`$ for this operation.

### The release

A release is the gift of some of the lock's Pay outputs by one owner. Its bytes:

| Field | Size | Value |
| --- | --- | --- |
| `tag` | 15 | `LICASH-RELEASE\x01` |
| `keyset` | 32 | The note keyset id. |
| `lock` | 32 | The proposal id of the lock. |
| `count` | 4 | `u32`, the number of outputs released, 1 to 64. |
| `entries` | 228 each | Per output: `identity` (64: $`P \mathbin{\Vert} Q`$, two x-only keys), `position` (4, `u32` big-endian), `signature` (64), $`e`$ (32), $`s_v`$ (32), $`s_s`$ (32). |

The total is $`83 + 228n`$ bytes. In JSON a release is `hex`. `position` is the output's position in the lock's Pay branch. Entries are in strictly increasing order of `position`, with no two the same identity. A reader MUST refuse bytes that fail the framing of [01-primitives.md](01-primitives.md), a count above 64 or zero or larger than the bytes that remain allow, an identity whose $`P`$ or $`Q`$ is not a valid x-only key, positions that do not increase, a repeated identity, and $`e`$, $`s_v`$ or $`s_s`$ that is not a scalar below $`n`$.

### What is signed

All the entries of one release sign the same 32-byte digest, each under the owner key $`P`$ of its identity:

```math
\begin{aligned}
\mathit{body} &= \texttt{"LICASH-SP}\backslash\texttt{x03"} \mathbin{\Vert} \text{keyset id} \mathbin{\Vert} \text{33 zero bytes} \mathbin{\Vert} \mathrm{BE32}(n) \mathbin{\Vert} \mathit{identity}_1 \mathbin{\Vert} \ldots \mathbin{\Vert} \mathit{identity}_n \mathbin{\Vert} \text{lock id} \\
\mathrm{id} &= \mathrm{TH}(\texttt{"licash/source-proposal/v3"}, \mathit{body}) \\
\mathit{digest} &= \mathrm{TH}(\texttt{"licash/authorize-plain/v2"}, \mathrm{id})
\end{aligned}
```

with the identities in the entries' order. The body begins as a proposal's does, with 33 zero bytes where its ephemeral key is, so that a statement reads a release as an owner-signed spend of those identities ([10-recovery.md](10-recovery.md)); after the inputs it holds only the lock's id, so that it is not a proposal.

### What shows the output is the lock's

Each entry proves that its identity opens the lock's Pay output at its position, without revealing the amount: knowledge of $`(v, s)`$ with $`C - m \cdot X_m = v \cdot X_v + s \cdot G`$, where $`C`$ is the output's commitment and $`m = \mathrm{THs}(\texttt{"licash/value/m"}, P, Q)`$ ([02-notes.md](02-notes.md)). The prover draws random scalars $`a`$ and $`b`$, and:

```math
\begin{aligned}
R &= a \cdot X_v + b \cdot G \\
e &= \mathrm{THs}(\texttt{"licash/value/release"}, \text{value keyset id}, \text{lock id}, \mathrm{LE32}(\mathit{position}), \mathit{identity}, C, R) \\
s_v &= a + e \cdot v \\
s_s &= b + e \cdot s
\end{aligned}
```

with the value keyset id of [02-notes.md](02-notes.md) (the id of the credential keyset, not the note keyset id that the release's `keyset` and its signed body carry), $`\text{lock id}`$ the 32 bytes of the proposal id, $`\mathit{identity}`$ 64 bytes, $`C`$ and $`R`$ 33 bytes, and $`\mathit{position}`$ little-endian here (it is big-endian in the release's bytes). $`e`$ is the 32-byte hash reduced modulo $`n`$, $`v`$ and $`s`$ are the opening of the output ([02-notes.md](02-notes.md)), and $`R`$ is written in the transcript as 33 bytes. The verifier computes $`Y = C - m \cdot X_m`$, $`R' = s_v \cdot X_v + s_s \cdot G - e \cdot Y`$, and accepts exactly when $`e`$ equals the same hash over `R'`. The proof binds an identity to an output against parties that do not know the discrete logarithms of $`X_v`$ and $`X_m`$: the hub is the verifier, and the statement checks the openings of the items it reads itself.

### Verifying a release

A verifier of a release for a lock $`L`$ MUST check, in this order: the shape above; $`L`$ is a lock of the keyset the release names; the release's `lock` is $`L`$'s id; and, for each entry, `position` is below the number of $`L`$'s Pay outputs, the signature verifies under the identity's owner key over the digest, and the proof verifies against the commitment of the Pay output at `position`. Releases together cover the lock when each verifies, no Pay output is released twice, and every Pay output is released.

### POST /v1/refund/released

The body is `{"lock": hex(32), "releases": [hex]}`, at most 64 releases. The answer is `{"issuances": [hex]}` of the Refund branch. A hub that answers it names `refund-released`.

| # | Check | Code |
| --- | --- | --- |
| 1 | The body decodes, `lock` is 32 bytes, at most 64 releases, each a release as above. | `invalid` |
| 2 | The id is a hash, point or signature lock of the hub's. | `unknown_lock` |
| 3 | The lock is not one of the hub's own notes. | `invalid` |
| 4 | The lock does not pay the hub: not every Pay output is the hub's. | `invalid` |
| 5 | The releases cover the lock's Pay outputs, each verified as above. | `invalid` |
| 6 | Each release, read as owner-signed spend evidence, voids each identity it names ([10-recovery.md](10-recovery.md)). | `invalid` |
| 7 | The lock is not paid. If it is refunded, the stored issuances are answered now. | `settled` |
| 8 | No claim on Bitcoin holds an identity the releases name, by its hold key's signature or as an input of a lock the claim shows ([10-recovery.md](10-recovery.md)). | `spent` |

Check 8 and the refund are one transaction of the ledger: the claim may have been answered already, with no release to cite, and the lock paid on Bitcoin. The hub checks nothing of the lock's timing or its scan here: a lock that is activated or expired and not yet refunded is still refunded on a release. A transaction lock is `unknown_lock` here. On success the hub keeps the releases and issues the Refund branch with no look at its scan, whether or not the lock is activated or expired. A lock refunded on a release is never paid: `POST /v1/settle` answers it `settled`. Asked again once refunded (on a release or by expiry), the hub answers the same issuances and keeps nothing new; checks 1 to 6 run again before it.

### What a release proves later

The hub keeps each release and cites it as evidence against any claim of the notes it gave up, as it cites an owner-signed spend ([10-recovery.md](10-recovery.md)). An owner that released a lock therefore cannot claim its Pay notes on Bitcoin. A release is not bound to a payer: whoever holds the releases that cover the lock may ask the hub, and a release gives up the identities to this lock's refund only.

## Timing across hubs

**Reference:** `crates/licash/src/route.rs` (`Hop`, `forced_span`, `expiries`, `admissible`), `crates/licash-api/src/lib.rs` (`Locks::forced`), `crates/licash-swaps/src/lib.rs` (`Config::hop`, `DETECT`), `docs/protocol.md`

A route moves a payment across hubs with one lock per hub, the recipient's hub first, so that the same secret decides every lock. The party that moves value from the lock at one hub to the lock at the next, a hub or a swap provider, has to learn the secret from the downstream lock and reveal it to claim upstream, before the upstream lock can be refunded. All counts are blocks.

### The terms of a hop

For the lock at hop $`i`$, the parameters of its hub, and of the party that pays upstream after it:

| Term | Meaning |
| --- | --- |
| $`w`$ (`window`) | The hub's response window: the most blocks a lock it admits lives. `locks.window`. |
| `depth` | The lock's activation depth. |
| `reaction` | Blocks the hub needs to produce and confirm its response. `locks.reaction`. |
| `confirm` | Blocks within which a transaction the party broadcasts confirms: an activation upstream, or a refund request and its claim body. |
| `detect` | Blocks to read the secret from Bitcoin. |
| `margin` | Blocks the party needs to act on the secret upstream. |
| `span` | Blocks from a refund request in a block until the hub's disclosure of the secret can no longer count in a contract of graph $`g`$: $`\mathit{response\_window} + \mathit{publication\_window}`$ when $`g \ge 17`$, else $`\mathit{response\_window} + \mathit{contest\_window} + \mathit{assert\_window}`$ ([07-contract.md](07-contract.md)). |

**Reference default:** a swap provider's `detect` is 1, its `confirm` 33 and its `margin` 12, and it adds a grace of 2 blocks to the forced lead.

### The inequality

Let $`e`$ be the expiry of a lock and $`e_{\mathrm{in}}`$ the expiry of the lock upstream of it. A lock at a hub admits only when $`e > \mathit{now}`$ and $`e + \mathit{depth} + \mathit{reaction} \le \mathit{now} + w`$ ([Acceptable expiry, depth and start](#acceptable-expiry-depth-and-start)).

When the party issued the downstream lock itself, or trusts its hub to show it the secret, the lock upstream MUST outlive the downstream one by the party's activation:

```math
e_{\mathrm{in}} \ge e + \mathit{detect} + \mathit{confirm} + \mathit{margin} + 1
```

The party's payee reveals the secret to it before $`e`$, or activates the lock on Bitcoin, so that the party holds the secret and has activated upstream, with margin, by $`e + \mathit{detect} + \mathit{confirm}`$.

When the party paid a lock it did not issue (a swap provider that pays at a hub), the hub can keep the secret, and the party obtains it only by forcing a refund request on Bitcoin that the hub can void only by disclosing the secret in time. A refund is owed only once the lock expired at depth, the hub then has its reaction to answer on its own, and the request confirms within `confirm`. The lock upstream MUST then satisfy:

```math
e_{\mathrm{in}} \ge e + \mathit{depth} + \mathit{reaction} + \mathit{confirm} + \mathit{span} + \mathit{detect} + \mathit{margin} + 1
```

which is [docs/protocol.md](../protocol.md)'s $`e_{\mathrm{in}} > e_{\mathrm{out}} + \text{forced span} + \mathit{confirm} + \mathit{detect} + \mathit{margin}`$, with `depth` and `reaction` in the forced span. The upstream hub's $`w`$ must admit that expiry: $`e_{\mathrm{in}} + \mathit{depth}_{\mathrm{in}} + \mathit{reaction}_{\mathrm{in}} \le \mathit{now} + w_{\mathrm{in}}`$. A party that knows nothing of the contracts protecting its notes at the hub takes `span` as the hub's `window` and `depth` as the hub's least, $`\max(\mathit{min\_depth}, 1)`$, and the lead is then $`\mathit{forced} + \mathit{confirm} + \mathit{detect} + \mathit{margin} + 1`$, $`\mathit{forced}`$ being `locks.forced` of [The hub's lock terms](#the-hubs-lock-terms).

### What each hop checks

`expiries(terminal, route)` computes the expiries of a route of $`m`$ locks, the recipient's lock first: $`e_0 = \mathit{terminal}`$, and $`e_{k+1} = e_k + \mathit{detect}_k + \mathit{confirm}_k + \mathit{margin}_k + 1`$ with the parameters of hop $`k`$. A route is admissible at height $`\mathit{now}`$ when it has one expiry per hop (a route of no hop, with no expiry, is admissible), each hop admits its expiry ($`e_k > \mathit{now}`$ and $`e_k + \mathit{depth}_k + \mathit{reaction}_k \le \mathit{now} + w_k`$, none of the sums overflowing), and each $`e_{k+1} \ge e_k + \mathit{detect}_k + \mathit{confirm}_k + \mathit{margin}_k + 1`$. Each hop MUST check, for the lock it makes at its hub:

- the hub's own admission rules, from its info;
- that the lock upstream of it expires no earlier than the inequality above for the hop that pays it, the forced one when the party did not issue the lock;
- that it will not reveal the secret upstream or downstream later than its margins allow ([What a wallet checks](#what-a-wallet-checks)).

## What a wallet checks

**Reference:** `crates/licash-wallet/src/locks.rs` (`Wallet::prepare_lock`, `Wallet::advance_lock_from`, `Wallet::claim_with`, `Wallet::release_incoming`, `CLAIM_MARGIN`, `PROTECTED_MARGIN`), `crates/licash-wallet/src/txlocks.rs` (`Wallet::lock_tx`, `Wallet::accept_tx_lock`, `Wallet::lock_expiry`, `TxHandover`), `crates/licash-api/src/lib.rs` (`LockState::decode`, `Locked::decode`)

### Before making a lock

A wallet MUST, before it sends a lock:

- Make it only at a hub whose info has `locks` (not `null`), and for a point lock only at a hub naming `point-locks`, for a signature lock only one naming `signature-locks`, for a transaction lock only one naming `tx-locks`.
- Name the checkpoint of `locks.checkpoint`, and the network of that checkpoint as the lock's `profile`.
- Take `depth` as at least $`\max(\mathit{min\_depth}, 1)`$ for a hash, point or signature lock, and at least `locks.tx_depth` for a transaction lock.
- Take $`\mathit{expiry} > \mathtt{locks.height}`$ and $`\mathit{expiry} \le \mathrm{latest\_expiry}(\mathit{depth})`$ ([The hub's lock terms](#the-hubs-lock-terms)). Of a transaction lock, $`\mathit{expiry} > \mathit{start}`$, with `start` at least `locks.height`.
- Give each branch a fee of at least the hub's due, and a branch of no more outputs than the hub takes.
- Build a witness that proves both branches. It SHOULD record the lock before it sends it, so that a lost answer is not a lost lock.
- A wallet that protects its notes at the hub with a contract MUST choose an expiry such that $`\mathit{expiry} + \mathit{depth}`$ is not past the height after which that contract can no longer claim the lock's Refund on Bitcoin.

**Reference default:** the wallet chooses an [expiry within its limits](#acceptable-expiry-depth-and-start). It makes the Refund branch one output to itself and the Pay branch one output to the payee, and one for its change if the notes it spends are worth more than the amount and the fee.

After the hub answers, the wallet MUST check the certificate against the proposal it sent: the keyset, the signature and the metadata ([The certificate](#the-certificate)). A hub that does not answer leaves the lock pending, and the wallet follows it later with `GET /v1/lock/{id}`.

### Following a lock

When the wallet reads the lock's state it MUST check it as [Lock state](#lock-state-get-v1lockid) says. It then acts on `settled` and `preimage`:

- `settled` is `refund`: ask `POST /v1/refund` for the issuances, and keep the Refund notes it opens.
- A secret is known (`preimage` is not `null`, even if `settled` is): ask `POST /v1/settle`. A refusal `lock_expired` means the secret came too late, and the lock is refunded once expired at depth. A state with `settled` `"pay"` and no `preimage` is a hub that failed: the wallet takes it as unavailable.
- Of a signature lock, an `acceptance` is known (a state has none that is not valid, [Lock state](#lock-state-get-v1lockid)), even if `settled` is not: keep it, ask `POST /v1/lock/accept` with it, and keep the Pay notes. A signature lock whose `settled` is `"pay"` with no `acceptance` fails the state's checks, and so is a hub that failed. The payer that keeps the signature has its receipt ([Signed receipts](#signed-receipts)).
- Neither: ask `POST /v1/refund` once the hub's height is at least $`\mathit{expiry} + \mathit{depth}`$. A refusal `unexpired` or `activated` means the hub owes another branch: wait.
- A transaction lock: ask `POST /v1/lock/{id}/decide` once the state's `decision` or `settled` is present; `unexpired` means wait.

The wallet MUST keep the notes of the branch the hub issued, each verified, and nothing of the other.

### Reading a lock as a payee

A payee is told of a lock by its id (by the payer, by a swap provider, or by the hub for a hub's own lock) and the hub it is at. It reads `GET /v1/lock/{id}` at that hub and checks the state as [Lock state](#lock-state-get-v1lockid) says. It then derives from the proposal the Pay outputs that are its own, as it derives the outputs of any spend ([02-notes.md](02-notes.md)), and sums their amounts. A lock with no Pay output of its own pays it nothing, and the wallet refuses to claim it. The `kind` of the state (an absent `kind` is `hash`) says what pays it: a preimage of the terms' hash, or, of a point lock, a scalar $`t`$ with $`t \cdot G = T`$ that the payee holds or learns from the state's `preimage` or from an activation on Bitcoin, or, of a signature lock, a signature that only the payee makes for the order it holds, and that it claims with `POST /v1/lock/accept`. A payee claims by revealing the secret with `POST /v1/settle` under the rules of [Before revealing a secret](#before-revealing-a-secret), then opens each issuance of the answer with the opening it derived, verifies the note ([Settling, refunding and deciding](#settling-refunding-and-deciding)) and keeps it. Before it reveals, what the hub shows it of the lock is the proposal, the certificate, the owner signatures and the checkpoint of the state, which are what it needs to claim the lock on Bitcoin should the hub not issue its notes ([09-claim.md](09-claim.md), [10-recovery.md](10-recovery.md)).

### Before revealing a secret

A wallet that is the payee of a lock reveals its secret to the hub with `POST /v1/settle`, which is also what makes the secret known to the payer and to anyone the hub tells. It MUST NOT reveal it unless it will be paid, and unless it can claim the lock on Bitcoin if the hub keeps its notes. Before it asks the hub to settle, a wallet MUST:

1. Check the secret pays the lock's terms, and that the lock has at least one Pay output the wallet derives ([02-notes.md](02-notes.md)). A payee that expects an amount (a deposit, an invoice) also checks that the Pay outputs it derives sum to at least that amount. Of an order, the Pay outputs it derives sum to exactly the order's `amount`, at the order's `expiry` and keyset and network; of an offer, the lock's terms are those the order gives for the lock's `checkpoint` and `depth` ([Offers](#offers)), and the "secret" is the signature the wallet makes for this lock's proposal id.
2. Check the lock is not refunded (`settled` is not `refund`), and that the wallet has not released it early.
3. Hold a proof of the lock on Bitcoin: the state's `signatures` and `checkpoint`, checked as above. A wallet that has none MUST NOT reveal the secret, unless the secret is public already.
4. Record the lock as owed to it (the proposal, the certificate, the owner signatures, the secret, the checkpoint, the expiry and depth) before it asks the hub, so that it can claim the notes on Bitcoin should the hub not issue them. Of a signature lock the wallet first keeps the signature it made, one per lock, and records the lock as owed with the SHA-256 of the signature in place of a secret: it will never sign another for the lock, and it activates exactly this signature on Bitcoin.
5. Take the height as the highest of the hub's `locks.height`, the chain's height as the wallet knows it of itself, and any height another hub told it, and refuse unless $`\mathit{height} + \mathit{CLAIM\_MARGIN} < \mathit{expiry}`$. A hub whose info has no `locks` counts as at an unbounded height: the wallet refuses.
6. Of a point lock or a signature lock, and of a lock paying a deposit while the wallet knows the chain's height of itself, ask the contracts the wallet keeps at the hub. Where a contract protects notes at the hub and none claims the lock on Bitcoin, refuse. Where one claims it, refuse unless the lock's checkpoint is on the chain as the wallet sees it and $`\mathit{height} + \mathit{PROTECTED\_MARGIN} - 1 < \mathit{expiry}`$, the height being the wallet's own. A contract claims a point lock only of graph 21 or later and a signature lock only of graph 22 or later: one of an earlier graph claims it not, and the wallet then refuses where it protects notes at the hub. Where the wallet keeps no such contracts or none protects notes at the hub, the secret (the scalar of a point lock, the signature of a signature lock too) is revealed on trust in the hub, with the margin of item 5 alone, as the preimage of any other hash lock is.

Items 3 to 6 do not apply to a secret the hub holds already: where the state shows `settled` `"pay"` with a `preimage`, or the wallet recorded the lock as owed before and its first request was lost, the wallet asks again at any height. A secret that is public already, as one read from Bitcoin, is shown with no proof against it and at any height until the hub refuses.

**Reference default:** `CLAIM_MARGIN` is 3 blocks, `PROTECTED_MARGIN` is 15. A hub pays a secret only while the lock has not expired, or after an activation in time, so a secret shown near the expiry can be refused and the hub then refunds the lock: the margins keep a secret from being shown that cannot be paid.

### Before releasing a lock early

A payee wallet MUST, before it hands a release over: refuse if the lock is settled or the wallet claimed it already; refuse if any Pay output of the lock has the identity of a note the wallet ever held, which the release would void; record the release before it returns it; and never claim the lock with a secret after it, nor record it as owed to it (so it is never filed in a recovery). Asked again, it returns the same release, before any of these refusals. A payer that asks `POST /v1/refund/released` adds its own release of the change it has in the Pay branch, MUST check the releases cover every Pay output before it asks, and asks only a hub naming `refund-released`.

### Paying a transaction lock: the handover

A payer of a transaction lock gives each payee what it needs to check the lock and, should the hub fail, to claim it on Bitcoin. The handover is a byte string, integers big-endian:

| Field | Size | Value |
| --- | --- | --- |
| `tag` | 4 | `LCTL` |
| `version` | 1 | `0x01` |
| `hub` | $`2 + \mathrm{len}`$ | `u16` length, then the hub's URL as UTF-8. |
| `keyset` | 32 | The note keyset id. |
| `index` | 4 | `u32`: the payee's position among the Pay outputs. |
| `proposal` | $`4 + \mathrm{len}`$ | `u32` length, then the proposal's commitment bytes. |
| `certificate` | $`4 + \mathrm{len}`$ | `u32` length, then the certificate. |
| `signatures` | $`2 + 64n`$ | `u16` count, then the owner signatures. |
| `anchor` | $`2 + \mathrm{len}`$ | `u16` length, then the checkpoint's bytes. |
| `transaction` | $`4 + \mathrm{len}`$ | `u32` length, then $`X`$ without witnesses. |

A reader MUST refuse bytes that do not start with the tag and the version, that are cut short, that continue past the last field, or whose URL is not valid UTF-8.

A payee MUST, before it relies on a transaction lock: verify the certificate authenticates the proposal with the signatures; check the checkpoint's commitment is the terms' and that the terms' network is its own; check $`X`$ parses as a transaction without witnesses of the terms' `txid` and the `txid` it expects; check the terms' depth is at least what it expects and the expiry at most what it allows; check the lock pays it exactly what it expects in exactly one Pay output at `index`; check the chain has not reached the expiry; check a contract of its own at the hub claims the lock on Bitcoin, its checkpoint is of the chain as it sees it, and $`\mathit{expiry} + \mathit{depth}`$ is not after the height at which its contracts there close; and record the lock as owed before it relies on it. It then asks `POST /v1/lock/{id}/decide` and keeps the Pay notes only if the hub decided Pay.
