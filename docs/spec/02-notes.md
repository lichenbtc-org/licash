# Notes, keys and addresses

This chapter covers what a value note is, the hub's keysets, a wallet's owner keys and address, how a payer derives every output it sends to an address, how the payee finds and opens what it was paid, and the bytes of a note and of a keyset. Read [01-primitives.md](01-primitives.md) first for the group, $`H`$, the encodings of points and scalars, and BIP340 keys; the proofs that make a note issued are in [03-note-proofs.md](03-note-proofs.md). Test vectors for this chapter are in [vectors/02-notes.json](vectors/02-notes.json), in the format of [vectors/README.md](vectors/README.md).

## A note

**Reference:** `crates/licash/src/note.rs` (`Note`, `Message`), `crates/licash/src/value.rs` (`Opening`, `note_m`, `RANGE_BITS`, `public_context`)

A value note is ecash of any amount whose amount the hub never sees. It has these parts:

| Symbol | Meaning | Known to |
| --- | --- | --- |
| $`v`$ | The amount in msat, an integer with $`0 \le v < 2^{48}`$. | Holder |
| $`P`$ | The owner key, an x-only key. A spend of the note is authorized by a BIP340 signature under $`P`$. | Holder, and the hub once the note is spent |
| $`Q`$ | The hold key, an x-only key. It authorizes claims on Bitcoin ([09-claim.md](09-claim.md)). | Holder, and the hub once the note is spent |
| $`m`$ | The attribute $`m = \mathrm{THs}(\texttt{"licash/value/m"}, P, Q)`$, with $`P`$ and $`Q`$ as 32 bytes each. | Holder |
| $`s`$ | The blinding, a scalar. | Holder |
| $`C`$ | The commitment $`C = v \cdot X_v + m \cdot X_m + s \cdot G`$, a point. | Hub, from the payer's spend |
| $`(U, V', \pi_{\mathrm{is}})`$ | The hub's plain credential on $`C`$. The [issuance proof](03-note-proofs.md#issuance) $`\pi_{\mathrm{is}}`$ lets the holder check that the hub issued the credential for this commitment. | Holder, and a claim publishes it |
| $`(U, \tilde{V}, t, \pi_{\mathrm{seal}})`$ | The alternative credential is an [opened seal](03-note-proofs.md#the-opened-seal). The holder uses the released unlock key $`t`$ to check the [seal proof](03-note-proofs.md#sealed-issuance) $`\pi_{\mathrm{seal}}`$ for $`C`$. | Holder, and a claim publishes it |

$`P \mathbin{\Vert} Q`$ (64 bytes) is the identity of the note: the hub records a note as spent by its identity, and spends, claims and inquiries name a note by it. Two notes with one identity void each other, so a wallet MUST NOT count an output whose identity it ever held from another proposal. The identity does not contain the amount.

The credential of a note is under a keyset ([Keysets](#keysets)), a context $`\mathit{ctx}`$ (32 bytes) and an index (a `u32`). For an output of a spend, $`\mathit{ctx}`$ is the spend's id ($`\mathrm{id}(S)`$, [05-payments.md](05-payments.md)) and the index is the output's derivation index ([Paying an address](#paying-an-address)). A note whose amount is public to the hub (an output of a hub's own lock, such as a contract's funded note) is issued the same way, under the id of the lock's proposal; only the proof of its public amount is made under another context, $`\mathrm{TH}(\texttt{"licash/value/public"}, \mathit{purpose} \mathbin{\Vert} \texttt{0x00} \mathbin{\Vert} \mathit{id})`$ with $`\mathit{purpose}`$ the ASCII bytes `lock` and $`\mathit{id}`$ the 32-byte hash of the lock, at the position of the output in the lock's payment list ([The public context](03-note-proofs.md#the-public-context), [06-locks.md](06-locks.md)). The $`\mathit{ctx}`$ and the index travel in the note ([The bytes of a note](#the-bytes-of-a-note)), and a verifier takes them from it.

## Keysets

**Reference:** `crates/licash/src/value.rs` (`Keyset`, `IssuerKey`, `KEYSET_BYTES`, `VERSION`, `RANGE_BITS`), `crates/licash/src/note.rs` (`Keyset`, `IssuerKeys`)

A hub issues notes under a keyset. Two identifiers exist, for two things: the value keyset (the credential keys) and the note keyset (the value keyset plus the issuer key).

### The value keyset

A value keyset is four public keys: $`X_0 = x_0 \cdot H`$, $`X_r = x_r \cdot G`$, $`X_v = x_v \cdot G`$ and $`X_m = x_m \cdot G`$, with secrets $`x_0`$, $`x_r`$, $`x_v`$, $`x_m`$ known to the hub alone. $`H`$ is the point of unknown discrete logarithm of [01-primitives.md](01-primitives.md). None of the four points is the identity.

Its bytes are 132, with no tag:

| Field | Size | Value |
| --- | --- | --- |
| `X0` | 33 | point |
| `Xr` | 33 | point |
| `Xv` | 33 | point |
| `Xm` | 33 | point |

A reader MUST refuse a value keyset of any other length. Each of the four fields MUST [decode](01-primitives.md#points) to a point other than the identity (the 33 zero bytes). JSON never carries a value keyset as a field of its own: it is part of the bytes of [the note keyset](#the-note-keyset).

The value keyset id is 32 bytes: $`\mathrm{TH}(\texttt{"licash/value/keyset"}, \texttt{0x01} \mathbin{\Vert} \texttt{0x30}, X_0, X_r, X_v, X_m)`$. The first part is two bytes, the version `0x01` and the range width in bits `0x30` (48), and each point is its 33 bytes. The id is the one that value proofs hash in their transcripts ([03-note-proofs.md](03-note-proofs.md)), that the issuance nonce $`u`$ hashes and that the note keyset id hashes.

### The issuer key

The issuer key is a BIP340 x-only key of the hub, the admission key: it is the authority for the certified pending claims of a hub ([05-payments.md](05-payments.md), [09-claim.md](09-claim.md)). It is not a credential key and issues no note, but a certificate under it can acknowledge a pending debt of the hub, so the hub MUST keep its secret as safe as the credential secrets. A reader MUST refuse an issuer key that is not a valid x-only key.

### The note keyset

A note keyset is a value keyset and an issuer key. Its id is 32 bytes: $`\mathrm{TH}(\texttt{"licash/keyset/v4"}, \text{value keyset id}, \text{issuer key})`$, the value keyset id above and the issuer key as 32 bytes.

Its bytes are 206:

| Field | Size | Value |
| --- | --- | --- |
| `tag` | 10 | `LICASH-KS\x07` |
| `id` | 32 | The note keyset id. |
| `issuer` | 32 | The issuer key, x-only. |
| `value keyset` | 132 | $`X_0 \mathbin{\Vert} X_r \mathbin{\Vert} X_v \mathbin{\Vert} X_m`$, as above. |

A reader MUST refuse, in this order: bytes whose length is not 206 or whose first 10 bytes are not the tag; a value keyset that is invalid as above; an issuer key that is not a valid x-only key; an `id` that is not the id the reader computes from the other fields. A tag with another version byte is not read as this format. The reference has no JSON object form of a note keyset: where an API carries one, it is the hex of these 206 bytes ([01-primitives.md](01-primitives.md), `hex(206)`).

### Which identifier is used

The note keyset id is the identifier everywhere a keyset is named outside the value proofs: in a proposal, an authorization, a release, a source and an inquiry. The value keyset id appears only inside the transcripts of the proofs of [03-note-proofs.md](03-note-proofs.md), in the issuance nonce and in the note keyset id.

### How a hub derives its secrets

**Reference default:** the hub uses one keyset, at index 0. Other indexes allow the hub to derive distinct keysets from the same seed, but the reference hub does not yet support [key rotation](../hub.md#keysets). The reference wallet accepts a new hub only if it advertises one keyset and pins that keyset so the hub cannot switch the wallet to a keyset that singles it out. Each contract stays bound to the keyset it opened under.

The reference hub derives the keys for keyset index $`i`$ (a `u32`) from a 32-byte seed as follows. The derivation is private to the hub, so another hub may derive its keys any way it likes.

- $`\mathit{path} = \mathrm{BE32}(i)`$.
- $`\mathit{value\_seed} = \mathrm{TH}(\texttt{"licash/issuer/value/v4"}, \mathit{seed}, \mathit{path})`$.
- The admission secret is $`\mathrm{THs}(\texttt{"licash/issuer/admission/v4"}, \mathit{seed}, \mathit{path})`$, replaced by 1 if it is zero. The issuer key is the x-only key of its public point.
- For the secrets $`x_0`$, $`x_r`$, $`x_v`$ and $`x_m`$, the labels are the two ASCII bytes of `x0`, `xr`, `xv` and `xm`, respectively. Each secret is $`\mathrm{THs}(\texttt{"licash/value/key"}, \mathit{value\_seed}, \mathit{label}, \mathit{counter})`$ with $`\mathit{counter}`$ one byte, the first of `0x00` to `0xff` for which the scalar is not zero.
- $`X_0 = x_0 \cdot H`$; $`X_r`$, $`X_v`$ and $`X_m`$ are the secrets times $`G`$.
- $`\mathit{u\_key} = \mathrm{TH}(\texttt{"licash/value/u-key"}, \mathit{value\_seed})`$.

A hub MUST derive the [issuance nonce](03-note-proofs.md#issuance) $`u`$ deterministically, never at random. Under a given value keyset, the same triple $`(\mathit{ctx}, j, C)`$ MUST always give the same $`u`$, where $`\mathit{ctx}`$ is the context, $`j`$ is the output's [issuance index](#paying-an-address) and $`C`$ is the commitment. A hub MUST refuse $`u = 0`$. A note carries $`U = u \cdot G`$, so a reader never needs $`u`$.

**Reference default:** $`u = \mathrm{THs}(\texttt{"licash/value/u"}, \mathit{u\_key}, \text{value keyset id}, \mathit{ctx}, \mathrm{LE32}(j), C)`$, with $`C`$ as 33 bytes. The nonce derivation uses the output's issuance index $`j`$ in little-endian order. The keyset derivation above uses the keyset index $`i`$ in big-endian order.

## Owner keys and the address

**Reference:** `crates/licash/src/address.rs` (`OwnerKeys`, `Address`, `ScanKey`, `ADDRESS_BYTES`), `crates/licash/src/note.rs` (`HoldRoot`)

A wallet has three independent secret scalars, none of them zero, and their public points:

| Root | Secret | Public | Use |
| --- | --- | --- | --- |
| Spend | $`b_s`$ | $`B_s = b_s \cdot G`$ | Signs for the owner key $`P`$ of every note paid to the address. |
| Scan | $`b_v`$ | $`B_v = b_v \cdot G`$ | Recognizes the outputs paid to the address. It cannot spend or claim. |
| Hold | $`b_h`$ | $`B_h = b_h \cdot G`$ | Signs for the hold key $`Q`$ of every note paid to the address. It does not spend. |

**Reference default:** the reference wallet derives its three roots from a 32-byte seed, so that the same wallet can be restored elsewhere: $`b_s = \mathrm{THs}(\texttt{"licash/root/spend/v2"}, \mathit{seed})`$, $`b_v = \mathrm{THs}(\texttt{"licash/root/scan/v2"}, \mathit{seed})`$ and $`b_h = \mathrm{THs}(\texttt{"licash/root/hold/v2"}, \mathit{seed})`$. A wallet MAY draw them any other way. Exporting `b_v` lets another party see the wallet's receipts, and exporting `b_h` delegates the holds of all its notes, current and future, without a way to revoke them.

The address is the three public points, 99 bytes:

| Field | Size | Value |
| --- | --- | --- |
| `B_s` | 33 | point, the spend root |
| `B_v` | 33 | point, the scan key |
| `B_h` | 33 | point, the hold root |

A reader MUST refuse bytes whose length is not 99, and a point in them that does not decode, is not in the compressed form (its first byte is not `0x02` or `0x03`) or is the identity. Nothing in the address shows that its three secrets are independent. In JSON an address is `hex(99)`; the text forms a wallet shows are in [16-codes.md](16-codes.md).

### Aggregate spend and hold keys

A group can control either signing root with [MuSig2 (BIP327)](https://github.com/bitcoin/bips/blob/master/bip-0327.mediawiki). For example, Alice and Bob can jointly control spending, a separate group of three can jointly authorize recovery, and a scan service can find outputs. Each group produces one BIP340 signature per note for its role. The address, proposal, claim size and verification rules stay the same.

1. Agree on the ordered public keys for each role over an authenticated channel. Each participant checks that its own public key occupies the agreed position, recomputes both aggregate roots and checks all three compressed points of the address before accepting funds. Use separate keys for separate roles. The address alone cannot establish who controls a key.
2. The scanner finds an output as in [Receiving](#receiving). The signing groups can use `Derivation::spend_tweak()` and `Derivation::hold_tweak()` respectively. Apply each as a **plain additive tweak** to the corresponding full aggregate point. Check the resulting x-only key against the note's $`P`$ or $`Q`$. Treat the tweaks as private metadata because they can link the note to the address.
3. Each participant checks the proposed operation and the digest for its role. The spend group signs the owner authorization. The hold group signs the claim context for this note. Use a fresh signing session with fresh nonces for each signature. An independent group can also authorize a [signature lock](06-locks.md#choosing-the-signer) under its own key.

MuSig2 requires every member of the chosen group. Plan for each member's availability through recovery deadlines. A policy allowing any two of three members requires a threshold scheme that produces BIP340 signatures. The [aggregate signing tests](../../crates/licash-onchain/tests/aggregate.rs) exercise key setup and signature verification in one process. A deployed wallet also needs authenticated coordination and backups of each participant's keys and group configuration.

## Paying an address

**Reference:** `crates/licash/src/address.rs` (`Ephemeral`, `index`, `REFUND_INDEX`), `crates/licash/src/note.rs` (`Derivation`, `derive_output`, `bound_tweak`, `mask_amount`)

A payer pays the address $`(B_s, B_v, B_h)`$ with the outputs of one proposal ([05-payments.md](05-payments.md)). It computes, for each output, the keys $`P`$ and $`Q`$, the blinding $`s`$, the commitment $`C`$ and the masked amount, and the hub issues $`C`$ without learning any other of them.

1. The payer draws a fresh ephemeral scalar $`a`$, not zero, for the proposal, and puts $`A = a \cdot G`$ (33 bytes) in it. It MUST draw $`a`$ anew for each proposal: a second proposal under the same $`a`$ to one address derives the same outputs again.
2. The payer computes $`\mathtt{shared} = \mathrm{TH}(\texttt{"licash/ecdh"}, x(a \cdot B_v))`$, where $`x`$ gives the 32-byte x coordinate. A reader MUST refuse an invalid or identity point $`A`$. Since $`b_v \cdot A = a \cdot B_v`$, the payee gets the same shared secret by hashing $`x(b_v \cdot A)`$ with the same tag. With a nonzero scan secret $`b_v`$ and a valid non-identity $`A`$, the product cannot be the identity. The reference checks the product as a precaution.
3. Each output has an index $`j`$, a `u32`: for the output at position $`k`$ of the payment branch, $`j = k`$; for the output at position $`k`$ of the refund branch of a timed lock ([06-locks.md](06-locks.md)), $`j = 2^{31} + k`$. A position of $`2^{31}`$ or more is refused. The index is also the output's issuance index.

For the output with index $`j`$ and amount $`v`$ ($`v < 2^{48}`$), the payer uses $`\mathrm{BE32}(j)`$ in the following formulas.

| Value | Formula |
| --- | --- |
| $`\mathtt{seed}`$ | $`\mathrm{TH}(\texttt{"licash/seed"}, \mathtt{shared}, \mathrm{BE32}(j))`$ |
| $`\mathtt{tweak}`$ | $`\mathrm{THs}(\texttt{"licash/tweak"}, B_s, \mathtt{seed})`$, with $`B_s`$ as 33 bytes |
| $`P`$ | The x-only key of $`B_s + \mathtt{tweak} \cdot G`$ |
| $`\mathtt{hold\_tweak}`$ | $`\mathrm{THs}(\texttt{"licash/hold-tweak/v2"}, B_h, B_s, \mathtt{seed})`$, each point as 33 bytes |
| $`Q`$ | The x-only key of $`B_h + \mathtt{hold\_tweak} \cdot G`$ |
| $`s`$ | $`\mathrm{THs}(\texttt{"licash/value/s"}, \mathtt{shared}, \mathrm{BE32}(j))`$ |
| $`m`$ | $`\mathrm{THs}(\texttt{"licash/value/m"}, P, Q)`$ |
| $`C`$ | $`v \cdot X_v + m \cdot X_m + s \cdot G`$, under the keyset's value keys ([The commitment](#the-commitment)) |
| masked amount | $`v \mathbin{\mathrm{XOR}}`$ the first 8 bytes of $`\mathrm{TH}(\texttt{"licash/value/amount"}, \mathtt{shared}, \mathrm{BE32}(j))`$, read as a big-endian `u64` |

The payer MUST refuse an amount of $`2^{48}`$ or more, an identity $`B_s`$ or $`B_h`$, an identity point for $`P`$ or $`Q`$, and $`s = 0`$. The output the payer puts in the proposal is $`C`$ and the masked amount: 41 bytes, $`C \mathbin{\Vert} \mathrm{BE64}(\text{masked amount})`$ ([05-payments.md](05-payments.md)). The mask is the only place the amount is in the proposal, so the payee reads it from the proposal alone, and it is part of the proposal's id. The index is 4 bytes big-endian in $`\mathtt{seed}`$, in $`s`$ and in the mask.

The tweak commits to $`B_s`$ as a taproot tweak commits to its internal key: no other spend root opens the same owner key $`P`$. $`\mathtt{seed}`$ is what a holder keeps to show that $`P`$ is bound to its spend root.

## Receiving

**Reference:** `crates/licash/src/address.rs` (`ScanKey`, `Received`), `crates/licash/src/note.rs` (`Derivation`, `Ownership`, `mask_amount`), `crates/licash/src/authorization.rs` (`SignedProposal::open_granted_output`), `crates/licash-wallet/src/lib.rs` (`insert_note`, `received`)

A payee finds its outputs in a proposal with its scan secret $`b_v`$ and the public $`B_s`$ and $`B_h`$, without a spending secret. With the proposal's ephemeral key $`A`$, it computes $`\mathtt{shared} = \mathrm{TH}(\texttt{"licash/ecdh"}, x(b_v \cdot A))`$. Then for each output of each branch, at position $`k`$ with index $`j`$ ([Paying an address](#paying-an-address)):

1. Unmask the amount: $`v = \text{masked amount} \mathbin{\mathrm{XOR}} \mathrm{first8}(\mathrm{TH}(\texttt{"licash/value/amount"}, \mathtt{shared}, \mathrm{BE32}(j)))`$.
2. Derive $`P`$, $`Q`$, $`s`$ and $`C`$ for $`v`$ and $`j`$ as in [Paying an address](#paying-an-address), under the proposal's keyset. If the derivation is refused ($`v`$ of $`2^{48}`$ or more, for one), the output is not the payee's.
3. The output is the payee's if and only if the derived $`C`$ is exactly the output's $`C`$. A wrong mask, a wrong index or branch, and another payer's key give another $`C`$: the output is not received.

A received output gives the payee $`v`$, $`s`$, $`P`$, $`Q`$ and $`\mathtt{seed}`$. The owner secret is $`b_s + \mathtt{tweak}`$ (mod $`n`$) with $`\mathtt{tweak} = \mathrm{THs}(\texttt{"licash/tweak"}, B_s, \mathtt{seed})`$, and its x-only key MUST be $`P`$. The hold secret is $`b_h + \mathtt{hold\_tweak}`$ (mod $`n`$), and its x-only key MUST be $`Q`$. Either point can have an odd y coordinate: a signer MUST sign as BIP340 does for the x-only key, with the scalar negated if needed. A holder shows that $`P`$ is bound to its spend root by recomputing $`\mathtt{tweak}`$ from $`\mathtt{seed}`$ and $`B_s`$, and checking that the x-only key of $`B_s + \mathtt{tweak} \cdot G`$ is $`P`$. This proves only the owner field, without proving the amount, $`Q`$ or issuance.

Before it counts an output as a note, a payee MUST perform all three checks.

- Check that the derived $`C`$ equals the output's $`C`$.
- Verify the hub's proof under the expected keyset for the derived $`C`$, the proposal's id and the output's index $`j`$. For a plain note, verify the [issuance proof](03-note-proofs.md#issuance) $`\pi_{\mathrm{is}}`$. For an [opened seal](03-note-proofs.md#the-opened-seal), use the [released unlock key](05-payments.md#release) $`t`$ to compute $`T = t \cdot G`$ and verify the [seal proof](03-note-proofs.md#sealed-issuance) $`\pi_{\mathrm{seal}}`$.
- Check that the payee has never held a note with this identity $`P \mathbin{\Vert} Q`$ from another proposal, even if it has since spent that note.

**Reference default:** the reference wallet does not keep an output whose amount is 0, and when one output of a payment has a reused identity it refuses that output only and keeps the others.

## The commitment

**Reference:** `crates/licash/src/value.rs` (`Opening`, `note_m`, `RANGE_BITS`)

The commitment of a note with opening $`(v, P, Q, s)`$ under a value keyset is $`C = v \cdot X_v + m \cdot X_m + s \cdot G`$, with $`m = \mathrm{THs}(\texttt{"licash/value/m"}, P, Q)`$. $`v`$ is an integer and $`s`$ and $`m`$ are scalars. It is the sum of a multiple of $`X_v`$, one of $`X_m`$ and one of $`G`$, and is 33 bytes.

The amount is in range when $`0 \le v < 2^{48}`$ msat (about 2,814 BTC), and every verifier and every wallet MUST refuse a note, an opening or a derivation whose amount is $`2^{48}`$ or more. A hub also learns that $`v`$ is in range for each output of a spend from its range proof ([03-note-proofs.md](03-note-proofs.md)); the bound is what keeps the sum of at most 64 amounts from wrapping modulo $`n`$.

$`m`$ binds $`P \mathbin{\Vert} Q`$ into the commitment, so that the credential on $`C`$ is a credential on the identity. The hub sees $`C`$ when it issues the note and never $`v`$ or $`s`$ until a claim publishes them; it learns $`P \mathbin{\Vert} Q`$ when the note is spent.

## The bytes of a note

**Reference:** `crates/licash/src/note.rs` (`Note`, `Message`, `MESSAGE_BYTES`), `crates/licash/src/value.rs` (`Issued`, `ISSUED_PLAIN_BYTES`, `ISSUED_SEALED_BYTES`)

A holder can encode a note in full or compact form. In both forms, the length of `issued` includes its one-byte kind. Chapter 03 gives the layouts of the [plain issuance](03-note-proofs.md#the-credential-the-owner-keeps) and the [opened seal](03-note-proofs.md#the-opened-seal). Integers are big-endian.

### The note

| Field | Size | Value |
| --- | --- | --- |
| `tag` | 10 | `LICASH-NT\x07` |
| `P` | 32 | The owner key, x-only. |
| `Q` | 32 | The hold key, x-only. |
| `v` | 8 | `u64`, the amount in msat. |
| `s` | 32 | scalar, the blinding. |
| `ctx` | 32 | The context of the issuance. |
| `index` | 4 | `u32`, the index of the issuance. |
| `issued` | 163 or 227 | A plain issuance is `0x00` followed by 162 bytes. An opened seal is `0x01` followed by 226 bytes. |

A note is 313 bytes with a plain issuance and 377 with an opened seal. A reader MUST refuse bytes shorter than a field requires or whose first 10 bytes are not the tag, a $`P`$ or $`Q`$ that is not a valid x-only key, and an `issued` whose kind byte is not `0x00` or `0x01` or whose length is not that of its kind (so bytes that continue past the last field are refused). A reader that relies on the note MUST also verify it under the note keyset it expects, in this order: $`v`$ below $`2^{48}`$; $`s`$ below $`n`$; the issuance valid for the commitment $`C`$ of $`(v, P, Q, s)`$, under $`\mathit{ctx}`$ and $`\mathit{index}`$ ([03-note-proofs.md](03-note-proofs.md)). A note that does not verify under the keyset is refused. The reference has no JSON object form of a note: where a note is written as text, it is the hex of these bytes, `hex(313)` or `hex(377)`.

### The compact note

A wallet keeps a note's $`P \mathbin{\Vert} Q`$, $`v`$ and $`s`$ separately, and a filing carries the rest of the note as the compact note, $`\mathit{ctx} \mathbin{\Vert} \mathit{index} \mathbin{\Vert} \mathit{issued}`$:

| Field | Size | Value |
| --- | --- | --- |
| `ctx` | 32 | The context of the issuance. |
| `index` | 4 | `u32`, the index of the issuance. |
| `issued` | 163 or 227 | The same `issued` field as in the [full note](#the-note), including the kind byte. |

A compact note is 199 bytes with a plain issuance and 263 with an opened seal; a note is its 114-byte head (`tag`, $`P`$, $`Q`$, $`v`$, $`s`$) followed by its compact note. A compact note is read as the note of the $`P \mathbin{\Vert} Q`$, $`v`$ and $`s`$ it is read with, and no other, and the reader MUST verify it as above. It is refused if it is shorter than 36 bytes or its `issued` is invalid. The reference has no JSON form of a compact note.

### The note identity

$`P \mathbin{\Vert} Q`$ is 64 bytes, $`P`$ then $`Q`$; a reader MUST refuse any other length and a key that is not a valid x-only key. In JSON it is `hex(64)`.
