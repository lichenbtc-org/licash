# Note proofs

This chapter specifies every proof of the value-note scheme: the transcript they share and, for each proof, its statement, its prover, its bytes and its verification equations, so that an independent implementation produces proofs the reference verifies and verifies the reference's proofs. Read [01-primitives.md](01-primitives.md) first for the group, $`H`$, points, scalars and $`\mathrm{THs}`$, and [02-notes.md](02-notes.md) for keysets, the commitment $`C`$ and the note's bytes. Where each proof travels inside a spend or a grant is [05-payments.md](05-payments.md)'s. Test vectors for this chapter are in [vectors/03-note-proofs.json](vectors/03-note-proofs.json), in the format of [vectors/README.md](vectors/README.md).

## Overview

**Reference:** `crates/licash/src/value.rs` (`IssuerKey`, `Keyset`, `Issued`, `Sealed`, `Shown`, `RangeProof`, `PublicProof`, `BalanceProof`), `crates/licash/src/crypto.rs` (`random_scalar`), `docs/value-notes.md`

The scheme is µCMZ (Figure 9 of [ePrint 2024/1552](https://eprint.iacr.org/2024/1552)), an algebraic MAC on the attributes $`(v, m)`$, with Fiat-Shamir proofs in $`(e, s)`$ form: a proof carries its challenge $`e`$ and its responses, and a verifier recomputes the commitments of the proof from them and checks that they hash to $`e`$. This chapter keeps the symbols of [02-notes.md](02-notes.md): $`v`$, $`m`$, $`s`$, $`C`$, $`P`$, $`Q`$, $`X_0`$, $`X_r`$, $`X_v`$, $`X_m`$, and the hub's secrets $`x_0`$, $`x_r`$, $`x_v`$, $`x_m`$.

The hub issues a credential on a commitment $`C`$ without opening it. With a nonce $`u`$ it answers $`U = u \cdot G`$ and $`V' = x_0 \cdot U + u \cdot (C + X_r)`$. The note's MAC is $`(U, V)`$ with $`V = V' - s \cdot U = (x_0 + x_r + v \cdot x_v + m \cdot x_m) \cdot U`$. To spend, the owner shows a re-randomized MAC the hub checks with its secrets, proves the amounts of the outputs in range and proves each branch balanced. Below, $`C''`$ stands for $`C + X_r`$.

| Proof | Bytes | Shows | Made by | Verified by | Travels |
| --- | --- | --- | --- | --- | --- |
| Issuance $`\pi_{\mathrm{is}}`$ | 96 | $`V'`$ is the hub's MAC on $`C`$ under $`U`$. | Hub | The owner, and anyone who checks the note ([02-notes.md](02-notes.md)) | In the issuance of a note ([Issuance](#issuance)): a lock's settlement and refund answers ([06-locks.md](06-locks.md)), and the note's bytes. |
| Seal $`\pi_{\mathrm{seal}}`$ | 128 | The same, sealed under $`T = t \cdot G`$: releasing $`t`$ opens it. | Hub | The payer, before she signs | In a grant, one per output ([05-payments.md](05-payments.md)); after the unlock is released, in the note's bytes. |
| Public amount $`\pi_{\mathrm{pub}}`$ | 96 | $`C`$ commits to a stated amount $`v`$. | The party who derived $`C`$ | Hub | The request of a note whose amount the hub knows, such as the funded notes of a hub's own lock ([06-locks.md](06-locks.md)). |
| Range $`\pi_{\mathrm{range}}`$ | 6289 | $`C`$ commits to $`v`$ with $`0 \le v < 2^{48}`$. | Payer | Hub | The witness of a spend, one per output ([05-payments.md](05-payments.md)). |
| Show $`\pi_{\mathrm{show}}`$ | 160 | A credential on the note named by $`P \mathbin{\Vert} Q`$, with the amount hidden, and the amount committed in $`D`$. | Payer | Hub, with its secrets | The witness of a spend, one per input. |
| Balance $`\pi_{\mathrm{bal}}`$ | 96 | In a branch, the amounts of the inputs equal the amounts of the outputs plus the public fee. | Payer | Hub | The witness of a spend, one per branch. |

**Proof randomness.** Each time a prover generates a proof, it draws fresh, independent random scalars from a cryptographically secure source. The reference samples each draw uniformly from the nonzero scalars using the operating system's random number generator. This applies to the hub's proof scalars $`a`$ and $`b`$ (and $`k`$ for a seal) and to the payer's draws in the range proof, including those for the simulated branches. The hub derives the issuance nonce $`u`$ deterministically as specified in [Issuance](#issuance).

## The transcript

**Reference:** `crates/licash/src/value.rs` (`Transcript`, `public_context`, `own_lock_context`), `crates/licash/src/spend.rs` (`SpendWitness`), `crates/licash/src/authorization.rs` (`PreparedGrant::derive`, `Grant::verify`), `crates/licash/src/address.rs` (`index`)

Every proof hashes its challenge from one buffer:

```math
\begin{aligned}
\mathit{buf} &= \text{value keyset id} \mathbin{\Vert} \mathit{ctx} \mathbin{\Vert} \mathrm{LE32}(\mathit{index}) \mathbin{\Vert} \mathit{body} \\
e &= \mathrm{THs}(\mathit{tag}, \mathit{buf})
\end{aligned}
```

$`\mathrm{THs}`$ is that of [01-primitives.md](01-primitives.md): $`\mathrm{SHA256}(\mathit{tag} \mathbin{\Vert} \mathit{buf})`$ reduced modulo $`n`$. The challenge of a proof is its $`e`$, and it is zero only with negligible probability, which no check refuses on its own.

| Part | Size | Value |
| --- | --- | --- |
| `value keyset id` | 32 | The id of the value keyset, $`\mathrm{TH}(\texttt{"licash/value/keyset"}, \texttt{0x01} \mathbin{\Vert} \texttt{0x30}, X_0, X_r, X_v, X_m)`$ ([02-notes.md](02-notes.md)). Never the note keyset id. |
| `ctx` | 32 | The context the caller names, below. |
| `index` | 4 | $`\mathrm{LE32}`$, little-endian. In a balance proof it holds the branch number. |
| `body` | varies | The statement values and prover commitments hashed to derive the challenge, in the order specified for each proof. |

For example, the [issuance](#issuance) body is $`C \mathbin{\Vert} U \mathbin{\Vert} V' \mathbin{\Vert} A_1 \mathbin{\Vert} A_2 \mathbin{\Vert} A_3`$. The proof carries $`(e, s_x, s_u)`$. The verifier uses these scalars and the statement to reconstruct the three commitments, then hashes the transcript to check $`e`$.

Inside $`\mathit{body}`$, a point is its 33 bytes (the identity as 33 zero bytes, as in [01-primitives.md](01-primitives.md)), a scalar is its 32 bytes big-endian, and the one kind of integer, a `u64`, is 8 bytes little-endian ($`\mathrm{LE64}`$): the amount of a public proof and the counts and the fee of a balance proof. Points that are not in the statement, the commitments $`A`$ of the proof, are the points the verifier recomputes, written the same way.

| Proof | Tag |
| --- | --- |
| Issuance | `licash/value/is` |
| Seal | `licash/value/seal` |
| Public amount | `licash/value/public` |
| Range | `licash/value/range` |
| Show | `licash/value/show` |
| Balance | `licash/value/balance` |

The string `licash/value/public` is also the tag of the hash that makes the context of a public amount ([The public context](#the-public-context)): there it is $`\mathrm{TH}`$, with other inputs, and not the challenge of a proof.

### Contexts and indexes

$`\mathrm{id}(S)`$ is the 32-byte id of the proposal of a spend, defined in [05-payments.md](05-payments.md). An output's issuance index $`j`$ is the index of [02-notes.md](02-notes.md): its position $`k`$ in the branch, plus $`2^{31}`$ in the refund branch of a timed lock; a position of $`2^{31}`$ or more is refused. The branch number is 0 for the payment and 1 for the refund.

| Use | $`\mathit{ctx}`$ | $`\mathit{index}`$ |
| --- | --- | --- |
| Seal of an output of a granted spend, and its opened issuance | $`\mathrm{id}(S)`$ | $`j`$ (the payment branch: the output's position). |
| Issuance of an output of a lock, at settlement or refund; this includes the funded notes of a contract, which a hub issues through its own lock ([08-opening.md](08-opening.md)) | The $`\mathrm{id}`$ of the lock's proposal. | $`j`$ of the branch the output is in (for a funded note, its position in the lock's payment list). |
| Public amount proof of an output of a hub's own lock | A public context ([below](#the-public-context)). | The output's position in the lock's payment list. |
| Range proof of an output of a spend | $`\mathrm{id}(S)`$ | $`j`$. |
| Show of an input of a spend | $`\mathrm{id}(S)`$ | The input's position in the body of the spend, from 0. |
| Balance proof of a branch | $`\mathrm{id}(S)`$ | The branch number. |

A proof is bound to its ctx, its index and its keyset: it verifies for no other. A witness is therefore of one spend and a grant of one proposal.

### The public context

For a request whose outputs have public amounts, $`\mathit{ctx} = \mathrm{TH}(\texttt{"licash/value/public"}, \mathit{purpose} \mathbin{\Vert} \texttt{0x00} \mathbin{\Vert} \mathit{id})`$, where $`\mathit{purpose}`$ is the ASCII bytes of a name and $`\mathrm{id}`$ the bytes of the request the proofs answer, and the `0x00` is one byte. The reference function takes any $`\mathit{purpose}`$ and any $`\mathrm{id}`$. The one use in the reference is the public amount proof of the outputs of a hub's own lock: $`\mathit{purpose}`$ is `lock` (4 bytes) and $`\mathrm{id}`$ is the 32-byte hash of the lock (the SHA256 of its preimage), and the index of each output is its position in the lock's payment list. The wallet that asks and the hub that verifies compute the same context from the lock's hash alone. The public context is for the public amount proof only: the issuance of those outputs, when the lock settles, is under the lock's proposal $`\mathrm{id}`$ ([Contexts and indexes](#contexts-and-indexes)).

## Issuance

**Reference:** `crates/licash/src/value.rs` (`IssuerKey::issue`, `IssuerKey::nonce`, `IssueProof`, `issue_challenge`, `issue_check`, `Issued`, `Note::mac`)

**Statement.** $`\pi_{\mathrm{is}} = \mathrm{PK}\{(x_0, u) : U = u \cdot G \land X_0 = x_0 \cdot H \land V' = x_0 \cdot U + u \cdot C''\}`$: the same $`x_0`$ is that of the keyset's $`X_0`$, and $`V'`$ is built on the $`u`$ of $`U`$ and the commitment $`C`$.

**Hub's computation.** On a commitment $`C`$, a context $`\mathit{ctx}`$ and an index, the hub:

1. Refuses a $`C`$ that is not a point or is the identity.
2. Derives the nonzero nonce $`u`$ deterministically. Under a given value keyset, the same $`(\mathit{ctx}, \mathit{index}, C)`$ MUST always give the same $`u`$. The reference derives $`u = \mathrm{THs}(\texttt{"licash/value/u"}, u_{\mathrm{key}}, \text{value keyset id}, \mathit{ctx}, \mathrm{LE32}(\mathit{index}), C)`$ ([02-notes.md](02-notes.md#how-a-hub-derives-its-secrets)), with $`C`$ as 33 bytes, and refuses $`u = 0`$. The hub keeps $`u`$ secret.
3. Computes $`U = u \cdot G`$, $`C'' = C + X_r`$ and $`V' = x_0 \cdot U + u \cdot C''`$.

For the same issuance, $`U`$ and $`V'`$ stay the same. A newly generated proof normally differs because the hub draws fresh scalars. When the hub returns a stored answer, such as a [grant requested again](05-payments.md#offering-again), it sends the original proof byte for byte.

**Prover.** The hub draws $`a`$ and $`b`$, nonzero and uniformly random, and computes:

| Commitment | Value |
| --- | --- |
| $`A_1`$ | $`b \cdot G`$ |
| $`A_2`$ | $`a \cdot H`$ |
| $`A_3`$ | $`a \cdot U + b \cdot C''`$ |

Then $`e = \mathrm{THs}(\texttt{"licash/value/is"}, \mathit{buf})`$, with the body $`C \mathbin{\Vert} U \mathbin{\Vert} V' \mathbin{\Vert} A_1 \mathbin{\Vert} A_2 \mathbin{\Vert} A_3`$ (the three commitments in this order), and $`s_x = a + e \cdot x_0`$, $`s_u = b + e \cdot u`$, both modulo $`n`$.

**Bytes.** 96 bytes, scalars big-endian:

| Field | Size | Value |
| --- | --- | --- |
| $`e`$ | 32 | scalar |
| $`s_x`$ | 32 | scalar |
| $`s_u`$ | 32 | scalar |

**Verification.** Given $`C`$, $`U`$, $`V'`$ and $`(e, s_x, s_u)`$, a verifier computes $`C'' = C + X_r`$ and

```math
\begin{aligned}
A_1 &= s_u \cdot G - e \cdot U \\
A_2 &= s_x \cdot H - e \cdot X_0 \\
A_3 &= s_x \cdot U + s_u \cdot C'' - e \cdot V'
\end{aligned}
```

and accepts exactly when $`\mathrm{THs}(\texttt{"licash/value/is"}, \mathit{buf})`$ over the body $`C \mathbin{\Vert} U \mathbin{\Vert} V' \mathbin{\Vert} A_1 \mathbin{\Vert} A_2 \mathbin{\Vert} A_3`$ equals $`e`$. A verifier MUST refuse: a scalar of the proof that is $`\ge n`$; a $`U`$ that is the identity; a point that does not decode ([01-primitives.md](01-primitives.md)); any difference of the challenge. The reference does not refuse a zero scalar or an identity $`V'`$ on its own account: the equations fail for them.

### The credential the owner keeps

The owner holds the issuance as `Issued` of [02-notes.md](02-notes.md), kind `0x00`:

| Field | Size | Value |
| --- | --- | --- |
| `kind` | 1 | `0x00` |
| $`U`$ | 33 | point |
| $`V'`$ | 33 | point |
| $`\pi_{\mathrm{is}}`$ | 96 | The proof above. |

Total: 163 bytes. A reader MUST refuse a first byte that is neither `0x00` nor `0x01`, and a length other than that of the kind: 163 for `0x00`, and for `0x01` the 227 of [the opened seal](#the-opened-seal).

The owner MUST NOT rely on an issuance until it verifies for the commitment she computes herself from her own opening, $`C = v \cdot X_v + m \cdot X_m + s \cdot G`$, under the value keyset she expects, the $`\mathit{ctx}`$ and the index of the output: never for a $`C`$ the hub states. A hub that issued another commitment, or the right one at another index or in another context, fails this check. Her note's MAC is $`(U, V' - s \cdot U)`$.

## Sealed issuance

**Reference:** `crates/licash/src/value.rs` (`IssuerKey::seal`, `SealProof`, `seal_challenge`, `seal_check`, `Sealed`, `SEALED_BYTES`, `Issued`)

A granted spend seals each output under one unlock key $`T = t \cdot G`$, so that the payer verifies every output before she signs and the issuance opens only when $`t`$ is released ([05-payments.md](05-payments.md)).

**Statement.** $`\pi_{\mathrm{seal}} = \mathrm{PK}\{(x_0, u, t) : U = u \cdot G \land X_0 = x_0 \cdot H \land T = t \cdot G \land \tilde{V} = x_0 \cdot U + u \cdot C'' + t \cdot U\}`$: the answer is the issuance of $`C`$ with $`V'`$ offset by $`t \cdot U`$.

**Hub's computation.** On $`C`$, $`\mathit{ctx}`$, the index and the unlock $`t`$, which MUST be nonzero, the hub derives $`u`$, $`U`$ and $`V'`$ exactly as for a plain issuance (the same $`u`$ for the same $`(\mathit{ctx}, \mathit{index}, C)`$), then $`\tilde{V} = V' + t \cdot U`$.

**Prover.** The hub draws $`a`$, $`b`$ and $`k`$, nonzero and uniformly random:

| Commitment | Value |
| --- | --- |
| $`A_1`$ | $`b \cdot G`$ |
| $`A_2`$ | $`a \cdot H`$ |
| $`A_3`$ | $`k \cdot G`$ |
| $`A_4`$ | $`(a + k) \cdot U + b \cdot C''`$ |

Then $`e = \mathrm{THs}(\texttt{"licash/value/seal"}, \mathit{buf})`$ with the body $`C \mathbin{\Vert} U \mathbin{\Vert} \tilde{V} \mathbin{\Vert} T \mathbin{\Vert} A_1 \mathbin{\Vert} A_2 \mathbin{\Vert} A_3 \mathbin{\Vert} A_4`$, and $`s_x = a + e \cdot x_0`$, $`s_u = b + e \cdot u`$, $`s_t = k + e \cdot t`$.

**Bytes.** The seal proof is 128 bytes, $`e \mathbin{\Vert} s_x \mathbin{\Vert} s_u \mathbin{\Vert} s_t`$, each scalar 32 bytes big-endian. It follows the two points in [the sealed answer](#the-sealed-answer).

**Verification.** Given $`C`$, $`U`$, $`\tilde{V}`$, $`T`$ and $`(e, s_x, s_u, s_t)`$:

```math
\begin{aligned}
A_1 &= s_u \cdot G - e \cdot U \\
A_2 &= s_x \cdot H - e \cdot X_0 \\
A_3 &= s_t \cdot G - e \cdot T \\
A_4 &= (s_x + s_t) \cdot U + s_u \cdot C'' - e \cdot \tilde{V}
\end{aligned}
```

The verifier accepts exactly when the challenge over the body above equals $`e`$. It MUST refuse a scalar $`\ge n`$, a $`T`$ that is the identity, a $`U`$ that is the identity and a point that does not decode.

### The sealed answer

The hub's answer for one output, which a grant carries as a packet, is 194 bytes:

| Field | Size | Value |
| --- | --- | --- |
| $`U`$ | 33 | point |
| $`\tilde{V}`$ | 33 | point |
| $`e`$ | 32 | scalar |
| $`s_x`$ | 32 | scalar |
| $`s_u`$ | 32 | scalar |
| $`s_t`$ | 32 | scalar |

A reader MUST refuse bytes whose length is not 194. $`T`$ is not in it: the verifier takes $`T`$ from the grant ([05-payments.md](05-payments.md)).

### Before `t` is known

A payer verifies each packet with the commitment $`C`$ of the output she put in her proposal, $`\mathit{ctx} = \mathrm{id}(S)`$ of that proposal, $`\mathit{index} = j`$ and the grant's $`T`$, which MUST NOT be the identity. This proves that whoever releases $`t`$ with $`t \cdot G = T`$ releases the issuance of that $`C`$. The packet verifies as sealed only: with $`\tilde{V}`$ in the place of $`V'`$, it does not verify as an issuance, and a note holding it does not show.

### The opened seal

Once $`t`$ is released, a holder keeps the packet with $`t`$ as `Issued` of kind `0x01`, 227 bytes:

| Field | Size | Value |
| --- | --- | --- |
| `kind` | 1 | `0x01` |
| $`U`$ | 33 | point |
| $`\tilde{V}`$ | 33 | point |
| $`t`$ | 32 | scalar |
| $`\pi_{\mathrm{seal}}`$ | 128 | $`e \mathbin{\Vert} s_x \mathbin{\Vert} s_u \mathbin{\Vert} s_t`$, as above. |

Total: 227 bytes. Anyone verifies it from the note alone: with $`C`$ computed from the opening, $`T = t \cdot G`$, and the seal verification above. A $`t`$ that is $`\ge n`$ or zero (so that $`T`$ is the identity) is refused. The note's $`V'`$ is $`\tilde{V} - t \cdot U`$, so its MAC is $`(U, V' - s \cdot U)`$ as for a plain issuance. A $`t`$ that is not the grant's does not verify.

## The public amount proof

**Reference:** `crates/licash/src/value.rs` (`public_prove`, `public_verify`, `PublicProof`, `public_challenge`)

**Statement.** $`\pi_{\mathrm{pub}} = \mathrm{PK}\{(m, s) : C - v \cdot X_v = m \cdot X_m + s \cdot G\}`$ for a public $`v`$: the prover knows the attribute $`m`$ and the blinding $`s`$ of $`C`$, whose amount is $`v`$.

**Witness.** $`m`$ and $`s`$ of the opening of $`C`$.

**Prover.** Draw $`a`$ and $`b`$, nonzero and uniformly random. $`A = a \cdot X_m + b \cdot G`$. $`e = \mathrm{THs}(\texttt{"licash/value/public"}, \mathit{buf})`$, with the body $`\mathrm{LE64}(v) \mathbin{\Vert} C \mathbin{\Vert} A`$. $`s_m = a + e \cdot m`$, $`s_s = b + e \cdot s`$. The prover does not check that $`v < 2^{48}`$.

**Bytes.** 96 bytes:

| Field | Size | Value |
| --- | --- | --- |
| $`e`$ | 32 | scalar |
| $`s_m`$ | 32 | scalar |
| $`s_s`$ | 32 | scalar |

**Verification.** Given $`v`$, $`C`$ and $`(e, s_m, s_s)`$: $`Y = C - v \cdot X_v`$, $`A = s_m \cdot X_m + s_s \cdot G - e \cdot Y`$, accept exactly when the challenge over $`\mathrm{LE64}(v) \mathbin{\Vert} C \mathbin{\Vert} A`$ equals $`e`$. A verifier MUST refuse a scalar $`\ge n`$ and a $`C`$ that does not decode. The proof does not bound $`v`$: a verifier that accepts public amounts MUST bound them itself, as a hub does for the outputs of its own lock (an amount of 1 msat to $`2^{48} - 1`$ msat, [06-locks.md](06-locks.md)).

## The range proof

**Reference:** `crates/licash/src/value.rs` (`range_prove`, `range_prove_bits`, `range_verify`, `RangeProof`, `RANGE_PROOF_BYTES`, `range_challenge`, `RANGE_BITS`, `VERSION`)

**Statement.** $`C`$ commits to an amount $`v`$ with $`0 \le v < 2^{48}`$. With $`v = \sum 2^i \cdot b_i`$ for $`i`$ in $`0..47`$ and bit commitments $`B_i = b_i \cdot X_v + \rho_i \cdot G`$, the proof is that each $`B_i`$ opens to 0 or 1, and $`\mathrm{PK}\{(m, s') : C - \sum 2^i \cdot B_i = m \cdot X_m + s' \cdot G\}`$ (the link). All 49 proofs are the AND of their sigma protocols under one challenge $`e`$.

**Witness.** The opening of $`C`$: $`v`$, $`m`$ and $`s`$. A prover MUST refuse $`v \ge 2^{48}`$.

**Prover.**

1. Draw 48 scalars $`\rho_i`$, nonzero and uniformly random, and compute $`B_i = b_i \cdot X_v + \rho_i \cdot G`$.
2. For each bit $`i`$, one branch of the OR-proof is real and the other simulated. Branch 0 proves $`B_i = \rho_i \cdot G`$ (the bit is 0), branch 1 proves $`B_i - X_v = \rho_i \cdot G`$ (the bit is 1). Draw the nonce $`k_i`$ and, for the simulated branch, the challenge $`e_{\mathrm{fake}}`$ and the response $`s_{\mathrm{fake}}`$. The real branch has the commitment $`k_i \cdot G`$; the simulated branch has $`s_{\mathrm{fake}} \cdot G - e_{\mathrm{fake}} \cdot T`$, where $`T`$ is $`B_i`$ for branch 0 and $`B_i - X_v`$ for branch 1. The commitments are $`A_{i,0}`$ for branch 0 and $`A_{i,1}`$ for branch 1.
3. Draw $`\alpha`$ and $`\beta`$, and the link commitment $`A_{\mathrm{link}} = \alpha \cdot X_m + \beta \cdot G`$.
4. $`e = \mathrm{THs}(\texttt{"licash/value/range"}, \mathit{buf})`$ with the body $`C \mathbin{\Vert} B_0 \mathbin{\Vert} \ldots \mathbin{\Vert} B_{47} \mathbin{\Vert} A_{0,0} \mathbin{\Vert} A_{0,1} \mathbin{\Vert} A_{1,0} \mathbin{\Vert} A_{1,1} \mathbin{\Vert} \ldots \mathbin{\Vert} A_{47,0} \mathbin{\Vert} A_{47,1} \mathbin{\Vert} A_{\mathrm{link}}`$: the 48 bit commitments, then the 96 branch commitments by bit then by branch, then the link commitment, each as 33 bytes.
5. For bit $`i`$: $`e_{\mathrm{real}} = e - e_{\mathrm{fake}}`$, $`s_{\mathrm{real}} = k_i + e_{\mathrm{real}} \cdot \rho_i`$. If $`b_i = 0`$, then $`e_0 = e_{\mathrm{real}}`$, $`s_0 = s_{\mathrm{real}}`$ and $`s_1 = s_{\mathrm{fake}}`$; if $`b_i = 1`$, then $`e_0 = e_{\mathrm{fake}}`$, $`s_0 = s_{\mathrm{fake}}`$ and $`s_1 = s_{\mathrm{real}}`$. The bit's $`e_1`$ is not sent: it is $`e - e_0`$.
6. The link: $`s_m = \alpha + e \cdot m`$ and $`s_s = \beta + e \cdot (s - \sum 2^i \cdot \rho_i)`$, modulo $`n`$.

**Bytes.** The proof is 6289 bytes, $`1 + 96 + 48 \times 129`$:

| Field | Size | Value |
| --- | --- | --- |
| `version` | 1 | `0x01` |
| $`e`$ | 32 | scalar, the challenge |
| $`s_m`$ | 32 | scalar |
| $`s_s`$ | 32 | scalar |
| `bits` | $`48 \times 129`$ | For $`i = 0`$ to `47`, the least significant bit first: $`B_i \mathbin{\Vert} e_0 \mathbin{\Vert} s_0 \mathbin{\Vert} s_1`$ ($`33 + 32 + 32 + 32`$). |

A reader MUST refuse bytes whose length is not 6289 and a first byte other than `0x01`. The version byte allows another range proof to replace this one under a new keyset. In JSON, a range proof is `hex(6289)`.

**Verification.** Given $`C`$ and a proof, a verifier decodes $`e`$, $`s_m`$, $`s_s`$ and, for each bit, $`B_i`$, $`e_0`$, $`s_0`$ and $`s_1`$, refusing a scalar $`\ge n`$ and a point that does not decode. Then:

```math
\begin{aligned}
e_{1,i} &= e - e_{0,i} \\
A_{i,0} &= s_{0,i} \cdot G - e_{0,i} \cdot B_i \\
A_{i,1} &= s_{1,i} \cdot G - e_{1,i} \cdot (B_i - X_v) \\
Y &= C - \sum 2^i \cdot B_i \\
A_{\mathrm{link}} &= s_s \cdot G + s_m \cdot X_m - e \cdot Y
\end{aligned}
```

It accepts exactly when the challenge over the body of the prover's step 4, recomputed from these points, equals $`e`$. The bit commitments in the body are the bytes of the proof as received.

## Showing a credential

**Reference:** `crates/licash/src/value.rs` (`show`, `Shown`, `ShowProof`, `show_challenge`, `SHOWN_BYTES`, `note_m`)

The MAC of a note, shown as it is, would let the hub match it to the issuance it answered. The payer shows a re-randomized MAC with the amount hidden and $`m`$ public: the hub recomputes $`m`$ from the identity $`P \mathbin{\Vert} Q`$ the spend names, so the MAC it checks is the one on the identity it records.

**Witness.** The note: $`v`$, $`s`$, $`m`$, and the issuance $`(U, V')`$ (for the opened seal, $`V' = \tilde{V} - t \cdot U`$). $`U`$ MUST NOT be the identity.

**Randomization.** The payer draws four nonzero random scalars $`r`$, $`r'`$, $`r_v`$ and $`\rho`$, and $`V = V' - s \cdot U`$:

| Value | Formula | Sent |
| --- | --- | --- |
| $`U^*`$ | $`r \cdot U`$ | yes |
| $`C_V`$ | $`r \cdot V + r' \cdot H`$ | yes |
| $`C_v`$ | $`v \cdot U^* + r_v \cdot G`$ | yes |
| $`D`$ | $`v \cdot X_v + \rho \cdot G`$ | yes |
| $`Z`$ | $`r_v \cdot X_v - r' \cdot H`$ | no |

$`(U^*, r \cdot V)`$ is a MAC on the same $`(v, m)`$ and nothing links it to $`(U, V)`$. $`C_V`$ and $`C_v`$ hide $`r \cdot V`$ and $`v`$. $`D`$ commits to the same $`v`$ on $`X_v`$, the base the commitments of outputs use, for the balance proof. $`\rho`$ goes to the balance proof of the branches ([below](#the-balance-proof)).

**Statement.** $`\pi_{\mathrm{show}} = \mathrm{PK}\{(v, r_v, r', \rho) : Z = r_v \cdot X_v - r' \cdot H \land C_v = v \cdot U^* + r_v \cdot G \land D = v \cdot X_v + \rho \cdot G\}`$, with the same $`v`$ in the second and third relations. $`Z`$ is hashed into the challenge and not sent: the hub computes it with its own secrets, and for a valid MAC it equals the payer's $`Z`$.

**Prover.** Draw $`a_v`$, $`a_{\mathrm{rv}}`$, $`a_{\mathrm{rp}}`$ and $`a_{\rho}`$, nonzero and uniformly random:

| Commitment | Value |
| --- | --- |
| $`A_1`$ | $`a_{\mathrm{rv}} \cdot X_v - a_{\mathrm{rp}} \cdot H`$ |
| $`A_2`$ | $`a_v \cdot U^* + a_{\mathrm{rv}} \cdot G`$ |
| $`A_3`$ | $`a_v \cdot X_v + a_{\rho} \cdot G`$ |

$`e = \mathrm{THs}(\texttt{"licash/value/show"}, \mathit{buf})`$ with the body $`m \mathbin{\Vert} Z \mathbin{\Vert} U^* \mathbin{\Vert} C_V \mathbin{\Vert} C_v \mathbin{\Vert} D \mathbin{\Vert} A_1 \mathbin{\Vert} A_2 \mathbin{\Vert} A_3`$, where $`m = \mathrm{THs}(\texttt{"licash/value/m"}, P, Q)`$ ([02-notes.md](02-notes.md)) is 32 bytes big-endian and $`Z`$ 33 bytes. The responses are $`s_v = a_v + e \cdot v`$, $`s_{\mathrm{rv}} = a_{\mathrm{rv}} + e \cdot r_v`$, $`s_{\mathrm{rp}} = a_{\mathrm{rp}} + e \cdot r'`$ and $`s_{\rho} = a_{\rho} + e \cdot \rho`$. The amount $`v`$ is the `u64` read as a scalar.

**Bytes.** A shown credential is 292 bytes:

| Field | Size | Value |
| --- | --- | --- |
| $`U^*`$ | 33 | point |
| $`C_V`$ | 33 | point |
| $`C_v`$ | 33 | point |
| $`D`$ | 33 | point |
| $`e`$ | 32 | scalar |
| $`s_v`$ | 32 | scalar |
| $`s_{\mathrm{rv}}`$ | 32 | scalar |
| $`s_{\mathrm{rp}}`$ | 32 | scalar |
| $`s_{\rho}`$ | 32 | scalar |

A reader MUST refuse bytes whose length is not 292.

**Verification.** The hub holds $`x_0`$, $`x_r`$, $`x_v`$ and $`x_m`$. It recomputes $`m`$ from the $`P \mathbin{\Vert} Q`$ the spend names for that input, never from the payer. Then:

```math
\begin{aligned}
Z &= (x_0 + x_r + m \cdot x_m) \cdot U^* + x_v \cdot C_v - C_V \\
A_1 &= s_{\mathrm{rv}} \cdot X_v - s_{\mathrm{rp}} \cdot H - e \cdot Z \\
A_2 &= s_v \cdot U^* + s_{\mathrm{rv}} \cdot G - e \cdot C_v \\
A_3 &= s_v \cdot X_v + s_{\rho} \cdot G - e \cdot D
\end{aligned}
```

and it accepts exactly when the challenge over the body above, with its own $`m`$ and $`Z`$, equals $`e`$. It returns $`D`$ for the balance proof. A hub MUST refuse a $`U^*`$ that is the identity, a point that does not decode, a scalar $`\ge n`$ and a difference of the challenge. For a valid MAC, $`Z = r_v \cdot X_v - r' \cdot H`$, because $`r \cdot V = (x_0 + x_r + v \cdot x_v + m \cdot x_m) \cdot U^*`$; a note of another amount, another $`P \mathbin{\Vert} Q`$ or another keyset gives another $`Z`$ and the proof fails.

The amount of a shown note is not checked against any bound here: that its $`v < 2^{48}`$ is what the range proof of the output that issued it and the issuance's check keep.

### What identifies a note as spent

Nothing in a shown credential does. $`U^*`$ is fresh for each show and the hub does not record it, and the proof reveals no part of the issuance. The hub records a note as spent by its identity $`P \mathbin{\Vert} Q`$, which the spend names and the show is checked against ([02-notes.md](02-notes.md), [05-payments.md](05-payments.md)). A second spend of the same $`P \mathbin{\Vert} Q`$ is the same note.

## The balance proof

**Reference:** `crates/licash/src/value.rs` (`balance_prove`, `balance_verify`, `BalanceProof`, `balance_challenge`, `check_counts`, `MAX_INPUTS`, `MAX_OUTPUTS`)

**Statement.** In one branch, with the shown inputs' commitments $`D_k`$ for $`k`$ in $`0..K-1`$, the outputs' commitments $`C_j`$ for $`j`$ in $`0..J-1`$ and the public fee $`f`$ in msat: $`\pi_{\mathrm{bal}} = \mathrm{PK}\{(a, b) : \sum D_k - \sum C_j - f \cdot X_v = a \cdot G + b \cdot X_m\}`$. The left side is $`(\sum v_k - \sum v_j - f) \cdot X_v + (\sum \rho_k - \sum s_j) \cdot G - (\sum m_j) \cdot X_m`$, and the prover knows no discrete-log relation among $`G`$, $`X_v`$ and $`X_m`$, so she has the proof only when $`\sum v_k = \sum v_j + f`$. The fee has no blinding: it enters as $`f \cdot X_v`$. Each output's range proof keeps $`v_j < 2^{48}`$, so no sum of at most 64 amounts wraps modulo $`n`$.

A spend has one branch (the payment) or two (a timed lock's payment and refund), each balanced against the same inputs: the list of $`D_k`$ is the same for every branch, one per input, in the order of the body of the spend, the $`D`$ that the verification of its show returned. The outputs $`C_j`$ are those of the branch in the order of the body, and $`f`$ is the branch's fee.

**Witness.** $`a = \sum \rho_k - \sum s_j`$ (the $`\rho_k`$ are those of the shows of the inputs, $`s_j`$ the blindings of the outputs) and $`b = -\sum m_j`$, modulo $`n`$. The proof exists only if the amounts balance.

**Prover.** Draw $`\alpha`$ and $`\beta`$, nonzero and uniformly random. $`A = \alpha \cdot G + \beta \cdot X_m`$. $`e = \mathrm{THs}(\texttt{"licash/value/balance"}, \mathit{buf})`$, where the $`\mathit{index}`$ of $`\mathit{buf}`$ is the branch number and the body is:

| Part | Size | Value |
| --- | --- | --- |
| $`K`$ | 8 | $`\mathrm{LE64}`$, the number of inputs. |
| $`D_k`$ | 33 each | The $`K`$ points, in order. |
| $`J`$ | 8 | $`\mathrm{LE64}`$, the number of outputs. |
| $`C_j`$ | 33 each | The $`J`$ points, in order. |
| $`f`$ | 8 | $`\mathrm{LE64}`$, the fee in msat. |
| $`A`$ | 33 | The commitment. |

$`s_a = \alpha + e \cdot a`$ and $`s_b = \beta + e \cdot b`$.

**Bytes.** 96 bytes:

| Field | Size | Value |
| --- | --- | --- |
| $`e`$ | 32 | scalar |
| $`s_a`$ | 32 | scalar |
| $`s_b`$ | 32 | scalar |

**Verification.** A verifier MUST refuse $`K > 64`$ or $`J > 64`$ before anything else. Then $`Y = \sum D_k - \sum C_j - f \cdot X_v`$, $`A = s_a \cdot G + s_b \cdot X_m - e \cdot Y`$, and it accepts exactly when the challenge over the body above equals $`e`$. It MUST refuse a scalar $`\ge n`$ and a point that does not decode. The counts are part of the hash: a list that is shorter, longer or in another order is another statement. The balance proof itself sets no minimum, so it also verifies for no input, no output and no fee, where the equation holds trivially. No spend has such a branch: a proposal has 1 to 64 inputs and 1 to 64 outputs in each branch ([05-payments.md](05-payments.md#fee-and-limits)).

### What the witness of a spend runs

**Reference:** `crates/licash/src/spend.rs` (`SpendWitness::prove`, `SpendWitness::verify`)

The hub checks a spend's witness in this order, and the reference answers the first failure: the number of shows, of range proofs and of balance proofs lines up with the spend's inputs, outputs and branches; each input's show in order, with $`m`$ recomputed from that input's $`P \mathbin{\Vert} Q`$; then, for each branch in order (payment, then refund), the range proof of each of its outputs against that output's $`C`$, then the branch's balance proof against the list of $`D`$ and the outputs' $`C`$. The bytes of the witness are in [05-payments.md](05-payments.md).

## Sizes and limits

**Reference:** `crates/licash/src/value.rs` (`RANGE_BITS`, `MAX_INPUTS`, `MAX_OUTPUTS`, `LEGACY_MAX_OUTPUTS`, `RANGE_PROOF_BYTES`, `SHOWN_BYTES`, `ISSUED_PLAIN_BYTES`, `ISSUED_SEALED_BYTES`, `SEALED_BYTES`, `wire_serde`), `crates/licash-api/src/lib.rs` (`Issued`, `Offered`), `crates/licash-api/src/swaps/private.rs` (`Proof`), `crates/licash/tests/value.rs` (`sizes`)

| Item | Bytes | Layout |
| --- | --- | --- |
| Scalar | 32 | Big-endian, below $`n`$. |
| Point | 33 | Compressed, or 33 zero bytes for the identity. |
| Issuance proof $`\pi_{\mathrm{is}}`$ | 96 | $`e \mathbin{\Vert} s_x \mathbin{\Vert} s_u`$ |
| Seal proof $`\pi_{\mathrm{seal}}`$ | 128 | $`e \mathbin{\Vert} s_x \mathbin{\Vert} s_u \mathbin{\Vert} s_t`$ |
| Public amount proof | 96 | $`e \mathbin{\Vert} s_m \mathbin{\Vert} s_s`$ |
| Show proof $`\pi_{\mathrm{show}}`$ | 160 | $`e \mathbin{\Vert} s_v \mathbin{\Vert} s_{\mathrm{rv}} \mathbin{\Vert} s_{\mathrm{rp}} \mathbin{\Vert} s_{\rho}`$ |
| Balance proof | 96 | $`e \mathbin{\Vert} s_a \mathbin{\Vert} s_b`$ |
| Range proof | 6289 | $`\texttt{0x01} \mathbin{\Vert} e \mathbin{\Vert} s_m \mathbin{\Vert} s_s \mathbin{\Vert} 48 \times (B \mathbin{\Vert} e_0 \mathbin{\Vert} s_0 \mathbin{\Vert} s_1)`$; $`1 + 96 + 48 \times 129`$. |
| Plain issuance (`Issued`, kind `0x00`) | 163 | $`\texttt{0x00} \mathbin{\Vert} U \mathbin{\Vert} V' \mathbin{\Vert} \pi_{\mathrm{is}}`$; $`1 + 33 + 33 + 96`$. |
| Opened seal (`Issued`, kind `0x01`) | 227 | $`\texttt{0x01} \mathbin{\Vert} U \mathbin{\Vert} \tilde{V} \mathbin{\Vert} t \mathbin{\Vert} \pi_{\mathrm{seal}}`$; $`1 + 33 + 33 + 32 + 128`$. |
| Sealed answer, a packet of a grant | 194 | $`U \mathbin{\Vert} \tilde{V} \mathbin{\Vert} \pi_{\mathrm{seal}}`$; $`33 + 33 + 128`$. |
| Shown credential | 292 | $`U^* \mathbin{\Vert} C_V \mathbin{\Vert} C_v \mathbin{\Vert} D \mathbin{\Vert} \pi_{\mathrm{show}}`$; $`4 \times 33 + 160`$. |

| Limit | Value |
| --- | --- |
| Bits of an amount | 48: $`0 \le v < 2^{48}`$ msat. |
| Version byte of a range proof | `0x01` |
| Inputs of a balance proof (and of a branch) | At most 64. |
| Outputs of a balance proof (and of a branch) | At most 64. A hub accepts 16 always and more only as far as it states (`max_outputs`, [04-hub-api.md](04-hub-api.md#versions-and-features)). |
| Output position | Below $`2^{31}`$. |
| Fee in a balance proof | A `u64` in msat. |
| Kind byte of an issuance | `0x00` or `0x01` only. |

A reader of any structure of this chapter MUST refuse bytes shorter or longer than its length: there is no length field, and no byte continues past the last. That a point decodes, that a scalar is below $`n`$ and that a proof verifies are checked where the proof is used, as the sections above say. The contracts of earlier graphs read a smaller maximum of 16 outputs a branch (`LEGACY_MAX_OUTPUTS`). The balance proof itself accepts up to 64.

### JSON forms

The byte layouts above are the encoding of every structure of this chapter. Where JSON carries one, an implementation MUST write it as `hex(N)` of those bytes ([01-primitives.md](01-primitives.md#bytes-in-json)) and MUST refuse any other form, with one exception, the balance proof of a confidential split below.

| Structure | Where JSON carries it | Form |
| --- | --- | --- |
| Plain issuance | Each item of `issuances` in the answers of a lock ([06-locks.md](06-locks.md)) | `hex(163)`, kind byte `0x00` included |
| Range proof | Each item of `ranges` in the proof of a confidential split ([13-swaps-onchain.md](13-swaps-onchain.md#confidential-splits-private-ptlc-v1)) | `hex(6289)` |
| Balance proof | `balance` in the same proof | An object of three scalars, `{"e": hex(32), "s_a": hex(32), "s_b": hex(32)}` |

A hub MUST answer `issuances` with plain issuances only. The holder builds an opened seal itself, from the sealed answer and the unlock key $`t`$. The reference wallet also reads an opened seal (`hex(227)`) in `issuances`, and counts the note only if its proof verifies.

In a spend, the shown credentials, range proofs, balance proofs and sealed answers lie inside the bytes of `witness` and `grant` ([05-payments.md](05-payments.md)), and have no JSON form of their own there.
