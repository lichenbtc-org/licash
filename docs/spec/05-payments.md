# Payments

This chapter specifies how notes are spent at a hub and how the result reaches the payee: the proposal and its witness, the offer and its grant, the owners' authorization, the release and its unlock, the payment object and what the payee checks, inquiries, and dust donations. It needs [01-primitives.md](01-primitives.md) (notation, hashes, signatures), [02-notes.md](02-notes.md) (addresses, outputs, the mask) and [04-hub-api.md](04-hub-api.md) (transport, problems, fees); the proofs themselves are [03-note-proofs.md](03-note-proofs.md)'s and the lock parts of a proposal are [06-locks.md](06-locks.md)'s. Test vectors for this chapter are in [vectors/05-payments.json](vectors/05-payments.json), in the format of [vectors/README.md](vectors/README.md).

## Overview

**Reference:** `docs/protocol.md` (Payment), `crates/licash/src/spend.rs` (`Proposal`), `crates/licash/src/authorization.rs` (`Grant`, `SignedProposal`), `crates/licash-hub/src/lib.rs` (`Hub::offer_held`, `Hub::release`)

A payment has three parties: the payer, who owns the notes spent; the hub, which retires them; and the payee, who is given the new notes. The payer builds a proposal (the notes spent, the notes made, a public fee) and a witness that proves it balanced. The hub checks the witness and answers a grant: for each output, an issuance sealed under a point $`T = tG`$ whose scalar $`t`$ (the unlock) only the hub knows. The payer verifies every seal, and each input's owner signs the proposal and the grant. The hub then retires the inputs, issues the outputs and answers $`t`$. Whoever holds $`t`$ and the signed proposal opens the outputs.

```text
Payer                        Hub                          Payee
  | proposal S, witness W     |                             |
  |== offer(S, W, holds?) ===>| check limits, fee, W, holds |
  |<== grant (T, seals) ======| keep the grant              |
  | verify every seal         |                             |
  | each input's owner signs  |                             |
  | (id(S), grant)            |                             |
  |== release(signed, W) ====>| verify, retire inputs,      |
  |<== unlock t ==============| issue outputs, keep t       |
  | payment(hub, keyset,      | signed, unlock, note?)      |
  |===========================+============================>| verify, open outputs,
  |                           |                             | keep notes
```

What stays recoverable if the hub stops:

| Hub stops | State | What stays recoverable |
| --- | --- | --- |
| Before the offer is answered | Nothing is recorded. | Every input is unspent and the payer's. |
| After the grant, before the payer signs | The hub holds a grant and has retired nothing. | Every input is unspent and the payer's. Nothing was signed. |
| After the payer signed, before the release is answered | The payer holds a signed proposal the hub may release at any time. | The inputs are retired only if the hub released. The payer SHOULD keep them reserved until the hub releases or an inquiry shows an input spent otherwise, and repeats the release if its answer was lost. |
| After the release | The inputs are retired and the outputs issued; the unlock is kept by the hub. | The outputs open only with the unlock. While the hub answers, a repeated release answers the same unlock ([Release](#release)). The spend is evidence against a claim of its inputs, cited with its unlock, which the hub publishes ([10-recovery.md](10-recovery.md)). |
| After the payee holds the payment | The payee has the notes. | They are notes of the hub like any other: spent at the hub, or recovered on Bitcoin by a holder with a contract ([07-contract.md](07-contract.md)). |

If the payer stops before handing over the payment, it can build the same payment again from the signed proposal and the unlock; the payment object carries no expiry.

## The proposal

**Reference:** `crates/licash/src/spend.rs` (`Proposal`, `Output`, `ProposalId`, `body_id`, `MAX_INPUTS`, `MAX_OUTPUTS`, `LEGACY_MAX_OUTPUTS`, `MAX_BODY_BYTES`), `crates/licash/src/address.rs` (`index`, `REFUND_INDEX`)

A proposal is the unsigned body of a spend. Its bytes are the commitment the proposal id is hashed from, and they are what a payer sends and a signed proposal carries. Integers are big-endian.

### Bytes

| Field | Size | Value |
| --- | --- | --- |
| `tag` | 10 | `LICASH-SP\x03` |
| `keyset` | 32 | The id of the hub's keyset the notes are under ([02-notes.md](02-notes.md)). |
| `eph` | 33 | Point $`A`$, the payer's ephemeral key for this proposal: a valid point, not the identity. |
| `input_count` | 4 | `u32`, from 1 to 64. |
| `inputs` | 64 each | $`P \mathbin{\Vert} Q`$, the identity of each input note: its owner key and its hold key, x-only. |
| `output_count` | 4 | `u32`, from 1 to the output limit. |
| `outputs` | 41 each | $`C \mathbin{\Vert} \mathrm{BE64}(\mathit{masked})`$: the output's commitment (a point) and its amount masked for the payee. |
| `fee` | 8 | `u64`, the public fee in msat of the payment branch, below $`2^{48}`$. |
| `lock_kind` | 1 | `0` for a spend without a lock. |

A plain spend is $`92 + 64 \times \mathit{inputs} + 41 \times \mathit{outputs}`$ bytes. A spend with a lock continues after `lock_kind` and is [06-locks.md](06-locks.md)'s: `lock_kind` is `1` (hash lock), `2` (transaction lock), `3` (point lock) or `4` (signature lock), followed by the lock's terms (73, 77, 74 or 105 bytes), a second list of outputs written as `output_count` and `outputs` (the refund branch), and $`\mathrm{BE64}(\text{refund fee})`$. The two lists of outputs and the two fees are the proposal's two branches, the payment first. A body is at most $`75 + 4 + 64 \times 64 + 2 \times (4 + 64 \times 41 + 8) + 1 + 77 = 9525`$ bytes, and at most 5585 bytes for the contracts that read 16 outputs a branch ([07-contract.md](07-contract.md)). A signature lock's terms are 105 bytes, and one whose body exceeds 9525 is refused ([06-locks.md](06-locks.md#the-lock-proposal)).

A reader MUST refuse a body that is truncated, that continues past its last field, or whose tag differs, and one that breaks any rule below.

### Inputs

An input is the identity $`P \mathbin{\Vert} Q`$ of a note the payer holds. Both keys MUST be valid x-only keys. An identity MUST NOT appear twice. The order of inputs is part of the body: input $`i`$ is shown at index $`i`$ in the witness and the owner of input $`i`$ signs at signature position $`i`$. The hub retires notes by this identity.

### Outputs

An output is $`C \mathbin{\Vert} \mathrm{BE64}(\mathit{masked})`$. $`C`$ is the commitment of the note made, a valid point that MUST NOT be the identity; no commitment may appear twice in a proposal, in either branch. $`\mathit{masked}`$ is the amount XOR the pad the payer and the payee share ([02-notes.md](02-notes.md)), so the payee reads the amount from the proposal alone and no one else does. The order of outputs is part of the body: the output at $`\mathit{position}`$ of a branch has the issuance index $`\mathit{position}`$ in the payment branch and $`2^{31} + \mathit{position}`$ in the refund branch, which its proofs and its keys are derived at. A payer SHOULD put its outputs in random order, so that their order tells nothing of whose they are.

### Fee and limits

The public fee is the difference between the value of the inputs and the value of the outputs: the witness proves that for each branch the inputs equal the outputs plus the branch's fee. A fee MUST be below $`2^{48}`$ msat. What a hub asks is its advertised fees ([04-hub-api.md](04-hub-api.md)): a spend owes $`\mathtt{spend.base\_msat} + \mathit{output\_msat} \times \mathit{outputs}`$.

| Limit | Value |
| --- | --- |
| Inputs of a proposal | 1 to 64 |
| Outputs of a branch | 1 to 64 |
| Outputs of a branch a hub accepts | 16, unless its info advertises `max_outputs` (at most 64); contracts before graph 20 read 16 |

A payer MUST NOT make a branch of more outputs than the hub accepts. The payer draws $`A`$ anew for each proposal: reusing it repeats the outputs, and a hub issues each commitment once.

### Binding

A plain proposal has no network field and no hub URL. What binds a spend to one hub is its keyset: the body names the keyset by id, which commits to the hub's credential keys and its admission key ([02-notes.md](02-notes.md)); the witness shows each input as a note whose MAC only that keyset's secrets make, so a note of another keyset does not verify; and the grant names the keyset and the proposal. Every proof and signature of the spend takes the proposal id as its context, and the id hashes the whole body, keyset included, so a witness, a grant or a signature is of one proposal under one keyset. Nothing else binds: no byte of a plain proposal names a Bitcoin network, and a payment's `hub` is a hint the payee does not identify the hub by. A hub's keyset ids come from its seed and the keyset's index alone, so two hubs run on one seed share keyset ids and accept one another's spends. The chain a lock's terms are read on is in the lock's terms ([06-locks.md](06-locks.md)).

### Proposal id

The proposal id is $`\mathrm{TH}(\texttt{"licash/source-proposal/v3"}, \mathit{body})`$ where $`\mathit{body}`$ is the bytes above, 32 bytes. In JSON it is `hex(32)`.

## The witness

**Reference:** `crates/licash/src/spend.rs` (`SpendWitness`), `crates/licash/src/value.rs` (`RANGE_PROOF_BYTES`, `SHOWN_BYTES`)

The witness is what the hub checks before it grants, and it is not part of the proposal or its id. It is $`\mathit{shown} \mathbin{\Vert} \mathit{range} \mathbin{\Vert} \mathit{balance}`$ with no counts, which the proposal gives.

| Field | Size | Value |
| --- | --- | --- |
| `shown` | 292 each | One for each input in body order: the input note shown, its MAC re-randomized and its amount committed. Input $`i`$ is shown at index $`i`$. |
| `range` | 6289 each | One for each output, the payment branch's then the refund's, in body order: the output's amount is in range. The proof of an output is at its issuance index. |
| `balance` | 96 each | One for each branch, the payment's then the refund's: the branch's inputs equal its outputs and its fee. The payment's is branch number 0, the refund's 1. |

A plain spend's witness is $`292 \times \mathit{inputs} + 6289 \times \mathit{outputs} + 96`$ bytes. A reader MUST refuse a witness of any other length. Every proof takes the proposal id as its context. The proofs and their transcripts are [03-note-proofs.md](03-note-proofs.md)'s.

The hub verifies that the witness has a `shown` for each input, a `range` for each output and a `balance` for each branch, that each input shown is a note it issued under the keyset, that each output is in range, and that each branch balances. Only the hub can verify a witness: a `shown` is checked with the keyset's secrets ([03-note-proofs.md](03-note-proofs.md#showing-a-credential)), which no payer or payee holds. Any failure answers `invalid`. The hub need not keep the witness after it answers: no dispute reads it.

## Offer

**Reference:** `crates/licash-api/src/lib.rs` (`Offer`, `Offered`), `crates/licash/src/offer.rs`, `crates/licash-hub/src/lib.rs` (`Hub::offer_held`, `MAX_OFFERS`, `UNRELEASED_FOR`), `apps/hub/src/lib.rs` (`offer`)

`POST /v1/offer` asks the hub for a grant on a proposal. Problems are [04-hub-api.md](04-hub-api.md)'s.

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `proposal` | `hex` | yes | The proposal's bytes. |
| `witness` | `hex` | yes | The witness's bytes. |
| `holds` | array of `hex(64)` | no | One hold-key signature for each input, in input order. Absent or `null` means none. |

The answer is `{"grant": hex}`, the bytes of the grant ([The grant](#the-grant)).

### Hold signatures

A note is known to its payer, so a hub that counts grants per note could be made to refuse a payee's notes by offering them repeatedly. A hold signature is the offer of the note's owner: $`Q`$ signs $`\mathrm{TH}(\texttt{"licash/offer/v1"}, \mathit{id}, P \mathbin{\Vert} Q)`$ as a BIP340 signature over that 32-byte digest ([01-primitives.md](01-primitives.md)), with $`\mathit{id}`$ the proposal id, for each input in turn. No hold or spend authorization is this signature, so offering never voids a note. The hub never requires holds. A payer who holds the hold keys SHOULD send them: the hub counts such offers apart, and answers `spent` for them when an input is spent by another proposal.

### Checks of an offer

The hub checks in this order and answers the first that fails:

| # | Check | Problem |
| --- | --- | --- |
| 1 | The body decodes as JSON and the proposal decodes by every rule of [The proposal](#the-proposal). | `invalid` |
| 2 | The proposal's keyset is one of the hub's. | `unknown_keyset` |
| 3 | `holds`, if present, has one entry for each input. | `invalid` |
| 4 | The witness decodes at the length the proposal gives, and each hold is 64 bytes. | `invalid` |
| 5 | The proposal has no lock. | `timed` |
| 6 | Each branch has at most the outputs the hub accepts. | `invalid` |
| 7 | The fee is at least what the hub asks for the outputs, or the proposal is a dust donation ([Dust donations](#dust-donations)). | `fee` |
| 8 | The witness verifies ([The witness](#the-witness)). | `invalid` |
| 9 | Each hold verifies for its input. | `invalid` |
| 10 | With holds only: no input is spent by another proposal. | `spent` |
| 11 | The proposal was not offered already: otherwise the stored grant is answered here (an offer with holds is answered it only if no input is claimed on Bitcoin or spent by another proposal, and is otherwise refused at check 13). | none |
| 12 | A note's offers are not used up, unless the proposal was offered before. The hub checks it again as the grant is recorded. | `invalid` |
| 13 | With holds only, once more as the grant is recorded: no input is spent by another proposal or claimed on Bitcoin. | `spent` |
| 14 | No output's commitment was issued or reserved before, under any keyset. | `reissued` |

An offer without holds never reads whether a note is spent: its answer (the grant, `fee`, `reissued` or `invalid` once the offers are used up) is that of an unspent note, so that no one learns the state of notes by offering them. Its release is what is refused. A hub MUST answer such an offer as if no note were spent.

**Reference default:** a hub makes at most 8 grants for each note, counting offers with holds and without apart, and counted for the life of the process (a restart forgets them, and a released spend's notes are no longer counted).

### Offering again

A proposal offered again, by its id, gets the grant already made, byte for byte, as long as the hub keeps it. A hub keeps the grant of a released spend, since a repeated release is checked against it. A payer MUST be ready for a grant that was forgotten: a release of it then answers `unknown_offer`, and the payer offers again, verifies the new grant (its unlock key and seals differ) and signs again. **Reference default:** an unreleased grant is kept one day, and for good if a double spend of it was refused.

## The grant

**Reference:** `crates/licash/src/authorization.rs` (`Grant`, `GrantHead`, `PreparedGrant`, `Packet`), `crates/licash/src/value.rs` (`Sealed`, `SEALED_BYTES`)

A grant is the hub's offer to issue the outputs of one proposal once its owners authorize it.

| Field | Size | Value |
| --- | --- | --- |
| `tag` | 10 | `LICASH-GR\x04` |
| `keyset` | 32 | The keyset id. |
| `proposal` | 32 | The proposal id. |
| `unlock_key` | 33 | Point $`T = tG`$. |
| `packet_count` | 4 | `u32`, at least 1, the number of outputs of the proposal. |
| `packets` | 194 each | $`U \mathbin{\Vert} \tilde{V} \mathbin{\Vert} \pi_{\mathrm{seal}}`$ for each output, in output order: two points and a 128-byte seal proof. |

A grant is $`111 + 194 \times \mathit{outputs}`$ bytes. A reader MUST refuse truncated bytes, trailing bytes and another tag. Nothing signs a grant: each packet's proof is of knowledge of the hub's secrets.

### Sealing

The hub picks the unlock $`t`$, a nonzero scalar that is unpredictable to everyone else and used for this grant alone, and $`T = tG`$. For each output $`i`$ of the payment branch, packet $`i`$ is the hub's answer for the output's commitment $`C`$, in the context of the proposal id at index $`i`$: $`\tilde{V} = V' + tU`$, where $`V'`$ is the issuance of the note, with the proof $`\pi_{\mathrm{seal}}`$ ([03-note-proofs.md](03-note-proofs.md)). Before $`t`$ is released a packet says nothing of its note, and releasing $`t`$ is exactly one issuance for each packet. **Reference default:** $`t`$ is derived from a hub secret, the keyset, the proposal id and a random salt kept with the grant, so that the hub does not store it.

### The head and its commitment

What the owners sign of a grant is its head: $`\mathit{unlock\_key} \mathbin{\Vert} \mathit{rest}`$, 65 bytes, with $`\mathit{rest} = \mathrm{TH}(\texttt{"licash/grant/v3"}, \text{grant bytes})`$. Its commitment is $`\mathrm{TH}(\texttt{"licash/grant-commitment/v3"}, \mathit{head})`$. Whoever holds a signature over the commitment and the scalar of `unlock_key` knows that the grant its signer verified is open, without reading a packet ([10-recovery.md](10-recovery.md)).

### What the payer verifies

Before it signs, the payer MUST verify, with the keyset it authenticated for the hub (from the info it trusts), that:

1. The grant's keyset is that keyset and the proposal's.
2. The grant's proposal is the id of the proposal.
3. The proposal has no lock.
4. The grant has one packet for each output of the proposal.
5. `unlock_key` is a valid point and not the identity.
6. For each output $`i`$ in order, packet $`i`$ verifies as the sealed issuance of the output's commitment under `unlock_key`, in the context of the proposal id at index $`i`$.

This is all the payer need check. A packet that fails to verify never opens, whoever is asked to. After the release the payer MUST verify that the unlock is a nonzero scalar $`t`$ with $`tG`$ equal to `unlock_key`.

## Authorization

**Reference:** `crates/licash/src/authorization.rs` (`plain_digest`, `granted_digest`, `Authorization`, `SignedProposal`)

The owner of each input signs one 32-byte digest with BIP340 Schnorr, under the input's owner key $`P`$ ([01-primitives.md](01-primitives.md)). All inputs sign the same digest.

| Authorization | Byte | Digest |
| --- | --- | --- |
| Plain | `0` | $`\mathrm{TH}(\texttt{"licash/authorize-plain/v2"}, \mathit{id})`$ |
| Granted | `1` | $`\mathrm{TH}(\texttt{"licash/authorize-grant/v3"}, \mathit{id}, \mathit{commitment})`$ |

$`\mathit{id}`$ is the 32-byte proposal id and $`\mathit{commitment}`$ the 32-byte commitment of the grant's head ([The grant](#the-grant)). A granted authorization is the owner's word that the grant verified and opens whole under the unlock: nobody checks it for her afterwards, and a statement cites a granted spend by this signature and the unlock alone. A plain authorization names no grant and is for a spend with a lock ([06-locks.md](06-locks.md)); a spend without a lock is released only with a grant. A signed proposal that is plain and has no lock still decodes and verifies as bytes: it is the release that refuses it (check 6 of [Checks of a release](#checks-of-a-release)). A grant of a proposal with a lock is invalid.

### Signed proposal

| Field | Size | Value |
| --- | --- | --- |
| `tag` | 10 | `LICASH-SS\x03` |
| `proposal` | $`4 + \mathrm{len}`$ | $`\mathrm{blob}(\text{proposal bytes})`$. |
| `authorization` | 1 | `0` or `1`. Another value is refused. |
| `grant` | $`4 + \mathrm{len}`$ | $`\mathrm{blob}(\text{grant bytes})`$, only if `authorization` is `1`. |
| `signature_count` | 4 | `u32`, equal to the number of inputs. |
| `signatures` | 64 each | The BIP340 signature of each input's owner key, in input order. |

A granted signed proposal is $`23 + \mathrm{len}(\mathit{proposal}) + \mathrm{len}(\mathit{grant}) + 64 \times \mathit{inputs}`$ bytes, and a plain one $`19 + \mathrm{len}(\mathit{proposal}) + 64 \times \mathit{inputs}`$. A reader MUST refuse truncated or trailing bytes, another tag, a count that differs from the inputs, a proposal or grant that does not decode, a keyset that is not the expected one, a grant that is not of this proposal and keyset with one packet for each output, and a signature that does not verify. Decoding does not verify the packets: the owners did.

## Release

**Reference:** `crates/licash-api/src/lib.rs` (`Release`, `Released`), `crates/licash-api/src/inbox.rs` (`Release`, `Released`), `crates/licash-hub/src/lib.rs` (`Hub::release`, `retire`), `crates/licash-hub/src/citable.rs`, `apps/hub/src/lib.rs` (`release`)

`POST /v1/release` asks for the unlock of the grant that a signed proposal authorizes.

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `keyset` | `hex(32)` | yes | The keyset id the proposal names. |
| `signed` | `hex` | yes | The signed proposal's bytes. |
| `witness` | `hex` | yes | The witness's bytes, as at the offer. |
| `keep` | object | no | Asks the hub to keep the payment for its payee ([15-delivery.md](15-delivery.md)). |

The answer is:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `unlock` | `hex(32)` | yes | The scalar $`t`$. |
| `kept` | boolean | no | `true` if the hub kept the payment as asked; left out when `false`. |

The unlock is answered whether or not the hub keeps the payment.

### Checks of a release

| # | Check | Problem |
| --- | --- | --- |
| 1 | The body decodes; `keyset` is 32 bytes. | `invalid` |
| 2 | The keyset is one of the hub's. | `unknown_keyset` |
| 3 | The signed proposal decodes and verifies under that keyset ([Signed proposal](#signed-proposal)). | `invalid` |
| 4 | The witness decodes at the length the proposal gives. | `invalid` |
| 5 | The hub made a grant for this proposal id and still has it. | `unknown_offer` |
| 6 | The signed proposal's authorization is granted and its grant is exactly the one the hub made. | `invalid` |
| 7 | The hub's unlock for the grant opens `unlock_key`. | `invalid` |
| 8 | The witness verifies ([The witness](#the-witness)). | `invalid` |
| 9 | If the spend was released already, the hub answers its unlock here and writes nothing. | none |
| 10 | The spend can be cited as evidence: its evidence encodes in at most 64,000 bytes and reads back, and the signatures void the first input. | `invalid` |
| 11 | In one atomic step: no input is claimed on Bitcoin or already retired by another proposal. | `spent` |
| 12 | In the same step: no output's commitment was issued before, under any keyset. | `reissued` |

A hub that keeps payments also refuses `invalid` a `keep` that does not decode, after check 4 and before check 5 ([15-delivery.md](15-delivery.md)); a hub that keeps none ignores `keep`.

The hub records, in that step and before it answers: each input's identity as retired by this proposal at its position, each output's commitment as issued, the signed proposal, the unlock, and the spend's fee as the hub's income (a fee of 0 is not recorded). It MUST commit all of this durably before the unlock is answered. A release refused `spent` because another proposal retired an input leaves the grant answerable and is noted once as a double spend. The release writes nothing else; in particular it asks no price beyond the fee the proposal already carries, which the hub checked at the offer. Other chapters take a release as the payment for a service and require a fee above what the spend owes by the service's price ([08-opening.md](08-opening.md), [17-backups.md](17-backups.md)). A spend pays for one service: a hub MUST refuse a release as the payment for a service, answering `taken` and releasing nothing, once the spend was taken as payment for another, and records which in the same step that releases it, or in the one that answers a spend released already.

### Idempotence

A release of a spend already released answers the same unlock, whatever else it would admit once checks 1 to 8 pass, and writes nothing, unless it is the payment for a service the spend did not pay for ([Release](#release)). A payer that did not hear the answer repeats the release. A payer whose release is answered `spent` SHOULD ask an inquiry ([Inquiries](#inquiries)): if the evidence shows this very spend with its unlock, the release was made and that is its unlock; if it shows an input spent otherwise, the payment cannot be released.

## The payment

**Reference:** `crates/licash-api/src/lib.rs` (`Payment`), `crates/licash-wallet/src/lib.rs` (`Wallet::receive`, `open_payment`, `opened_outputs`, `keep`), `crates/licash/src/address.rs` (`ScanKey::receive`)

The payment is what the payer hands the payee after the release. It is safe to send in the clear: only an output's owner can open it. The witness stays with the hub, since the payee relies on the unlock.

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `hub` | string | yes | The hub's URL. The payee identifies the hub by `keyset`, not by this. |
| `keyset` | `hex(32)` | yes | The keyset id the spend names. |
| `signed` | `hex` | yes | The signed proposal's bytes, granted. |
| `unlock` | `hex(32)` | yes | The scalar $`t`$. |
| `note` | `hex` | no | A note for the payee, sealed under the receipt secret ([15-delivery.md](15-delivery.md)). One that does not open says nothing, and the payment stands without it. |

### What the payee checks

The payee MUST check, in this order, before it counts any note as its own:

1. The keyset is the id of a keyset of a hub the payee has chosen to trust. A payee takes no hub's notes unasked. A payment under a keyset the payee does not know is not taken, whatever hub it names. **Reference default:** the reference wallet keeps the keysets a hub first proved for good ([04-hub-api.md](04-hub-api.md#the-hub-identity)), so asking the hub's info again never makes such a payment one it takes.
2. The signed proposal decodes and verifies under that keyset ([Signed proposal](#signed-proposal)): the proposal, the grant bound to its id and keyset with one packet for each output, and every owner signature.
3. The authorization is granted.
4. The unlock is a nonzero scalar $`t`$ with $`tG`$ equal to the grant's `unlock_key`.
5. Which outputs are the payee's. With its scan key and the proposal's `eph`, the payee derives the receipt secret ([02-notes.md](02-notes.md)); for each output of the payment branch at $`\mathit{position}`$ it unmasks the amount under the secret at index $`\mathit{position}`$, derives the commitment its address would have at that amount and position, and recognizes the output only if that commitment is exactly the output's. An output whose mask is wrong, or whose amount is out of range, is not received. The reference wallet also ignores an output of amount 0.
6. Each recognized output opens: the packet at its position, opened with $`t`$, is the issuance of a note with the derived opening, in the context of the proposal id at index $`\mathit{position}`$, under the keyset. A recognized output that does not open refuses the payment.
7. The payee holds none of the notes' identities $`P \mathbin{\Vert} Q`$ from another payment. The hub retires an identity once, so a note whose identity is held already MUST NOT be counted; the rest of the payment is.
8. The payment was not taken before, by its proposal id. A note already kept under this proposal id is not counted again.

A payment of which no note is counted, because it pays the payee nothing, because every recognized note was held already (check 7) or because it was taken before (check 8), is refused as such. The payee does not check the witness, the inputs' state or the balance: the grant the payer verified, the owners' signatures and the unlock $`t`$, which the hub releases only after retiring the inputs, are what it relies on. How a payment travels is [15-delivery.md](15-delivery.md)'s.

## Inquiries

**Reference:** `crates/licash/src/inquiry.rs`, `crates/licash-api/src/lib.rs` (`Inquire`, `Inquired`, `Evidenced`), `crates/licash-hub/src/evidence.rs` (`Hub::inquire`), `crates/licash-wallet/src/inquiry.rs`

`POST /v1/inquire` asks what the hub holds against notes. Only the holder of a note's hold key can ask about it, so no one learns the state of another's notes; the hub learns that one party holds all the notes of a request.

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `keyset` | `hex(32)` | yes | The keyset id of every note asked. |
| `at` | number | yes | When it was signed, a `u64` of unix seconds. |
| `notes` | array | yes | At most 256 entries of the next table. |

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `note` | `hex(64)` | yes | The note's identity $`P \mathbin{\Vert} Q`$. |
| `signature` | `hex(64)` | yes | $`Q`$'s BIP340 signature of $`\mathrm{TH}(\texttt{"licash/inquiry/v1"}, \mathit{keyset}, \mathrm{BE64}(\mathit{at}), P \mathbin{\Vert} Q)`$, with $`\mathit{keyset}`$ the 32-byte id. |

The tag is its own, so no spend, hold or offer signature is an inquiry signature and asking can never void a note. The hub refuses the whole request if `at` differs from its clock by more than 600 seconds in either direction (a difference of exactly 600 is accepted), if there are more than 256 notes, if a note or signature is malformed, or if a signature does not verify: `invalid`. An unknown keyset answers `unknown_keyset`. The hub checks in this order: the count, the widths of every field, the keyset, then the time and the signature of each note in the order asked. An empty `notes` is answered with an empty `evidence`.

The answer is `{"evidence": [hex, ...]}`: one entry for each note asked, in the order asked. An entry holds the evidence the hub keeps against the note, in this order: each owner-signed spend that retired it, with its unlock if the spend is granted, each lock another claim showed it given up by, each early release of a lock that gave it up ([06-locks.md](06-locks.md)), and each claim of it on Bitcoin or for a cooperative close, as its hold key signed it. A note nothing is held against has an entry with no evidence, and that does not show it unspent. The encodings, and what each piece shows, are [10-recovery.md](10-recovery.md)'s.

A wallet checks, for each hub it asks:

1. It asks in groups of at most 256 notes of one keyset, signing with `at` its current time.
2. The answer has one entry for each note asked, and each entry decodes under the keyset.
3. Each piece of evidence is verified against the note it answers ([10-recovery.md](10-recovery.md)). A piece that does not verify is ignored. A note is dropped as spent only on a piece that verifies, never on the hub's word.

A wallet that signs several notes into one payment, or splits them for a lock, asks the hub about them first, as it does before a lock ([06-locks.md](06-locks.md)): a release carries the signature of each input and a hub may keep it. A note proved spent by another proposal is dropped and the notes are chosen again once; a second proof or an inquiry that fails ends the payment with nothing signed. A payment of one note is not asked about. Joining notes at a close asks too; a refresh of known notes and a dust donation do not. What remains is as for a lock: a hub hostile already when the payment is signed, which answers the inquiry with nothing and later cites the release, and two copies of a wallet that pay between one's inquiry and the other's release, can still cost the other inputs of a payment refused as spent in a recovery claim.

## Dust donations

**Reference:** `crates/licash-hub/src/lib.rs` (`Hub::is_dust_donation`), `crates/licash-hub/src/locks.rs` (`Hub::pays_hub`), `crates/licash-api/src/lib.rs` (`FEATURE_DUST_DONATIONS`, `DUST_DONATION_MOST`), `crates/licash-wallet/src/dust.rs`

A dust donation is an ordinary spend of notes too small to pay out, given whole to the hub as its fee. A hub that takes them lists `dust-donations` in its info `features`; a payer SHOULD send one only to such a hub.

A hub takes a spend below its fee as a donation exactly when all of these hold:

1. It has no lock.
2. Its fee is above 0 and below what the hub asks for its outputs.
3. It has exactly one output.
4. The output is the hub's own: the hub, receiving with the scan key of the address in its info and the proposal's `eph` ([02-notes.md](02-notes.md#receiving)), unmasks the output to amount 0 at position 0, and its commitment is the one that address derives there.

The witness then proves that the inputs equal the fee, so all their value is the fee. The offer and the release are those of any spend, and the fee counts as the hub's income. A spend with a lock is answered `timed`; a spend below the fee that fails rules 3 or 4, or whose fee is 0, is answered `fee`, naming what was due and what was paid. The hub makes this test only for a spend whose fee is below what it asks, after the lock and output-limit checks and before it verifies the witness (checks 5 to 8 of the [Offer](#offer)). **Reference default:** a wallet donates only a whole balance at a hub that is at most 10 sat (`DUST_DONATION_MOST`) and no more than the hub's fee for a payment, in at most 8 spends of at most 64 notes of one keyset each.
