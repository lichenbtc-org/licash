# Value notes

A note carries any amount, hidden from the hub in a commitment that the hub
signs with an algebraic MAC: µCMZ, Figure 9 of [ePrint 2024/1552][ucmz]. It
replaces the notes of fixed denominations, their one key per denomination
and the unlink step. This page states how licash uses the scheme, not why
it is secure; the code is `crates/licash/src/value.rs`, and its bytes and
transcripts are specified in [spec/02-notes.md](spec/02-notes.md) and
[spec/03-note-proofs.md](spec/03-note-proofs.md).

This is a reset, as the move to SP1 was: a hub, wallet or contract of a
build before value notes is played by that build until it ends. A store of
such a build is refused, untouched, with a message naming the build that
reads it. A wallet can instead keep its on-chain coins and give up the rest
([releases.md](releases.md#upgrading-from-before-value-notes)).

## Notation

- secp256k1 of order $n$ and generator $G$.
- $H$ is `hash_to_curve("licash/value/H")` ([RFC 9380][rfc9380],
  expand_message_xmd with SHA-256, DST `LICASH-VALUE-H\x01`): its discrete
  log is unknown, and a test pins its bytes.
- $\mathrm{TaggedHash}(\mathit{tag}, \dots)$ is SHA-256 of the tag followed by the parts, and $H_s(\mathit{tag}, \dots)$ is the same reduced mod $n$.
- $\mathrm{PK}\lbrace\dots\rbrace$ is a Schnorr proof of knowledge made
  non-interactive by Fiat-Shamir ([Transcripts](#transcripts)).

## Keys

A hub's keyset is the secret $(x_0, x_r, x_v, x_m)$, derived from its
seed, and the public parameters

```math
X_0 = x_0 H \qquad X_r = x_r G \qquad X_v = x_v G \qquad X_m = x_m G
```

none of them the identity. The value keyset id is the tagged hash
(`licash/value/keyset`) of the version byte, the range width and the four
points: what $u$ and the proofs' transcripts hash. The note keyset id,
`TaggedHash(licash/keyset/v4, value keyset id, issuer key)` with the hub's
x-only admission key, is what a contract's terms, a spend and a grant name:
below, "keyset id" alone is that one. A wallet keeps one keyset per hub.

The MAC of the attributes $(v, m)$ is $(U, V)$ with $U \neq 0$ and

```math
V = (x_0 + x_r + v\,x_v + m\,x_m)\,U
```

## A note

- $v$: its amount in msat, $0 \le v < 2^{48}$.
- $P, Q$: its owner and hold keys ([BIP340][bip340], x-only), derived by
  the payer from the payee's address (`note.rs`, `address.rs`).
- $m = H_s(\texttt{licash/value/m}, P \Vert Q)$.
- $s$: its blinding, derived from the [ECDH shared secret](#output-amount) and the output index.

Its commitment is

```math
C = v\,X_v + m\,X_m + s\,G
```

and $P \Vert Q$ (64 bytes) is its identity: what the hub records spent, and
what a claim, a spend and a second claim name it by. A wallet refuses an
output whose $P \Vert Q$ it ever held.

## Issuance

The hub MACs a commitment without opening it. In a spend the payer sends
each output's $C$ with a [range proof](#range-proof). For a public amount
(a deposit, a mint, a contract's funded note) she sends $C$ and $v$ with

```math
\mathrm{PK}\{(m, s) : C - v\,X_v = m\,X_m + s\,G\}
```

The hub derives
$u = H_s(\texttt{licash/value/u}, \text{seed key} \Vert \text{value keyset id} \Vert \mathrm{id}(S) \Vert j \Vert C)$,
never random and never reused for another $C$, and with $C'' = C + X_r$
answers

```math
U = u\,G, \qquad V' = x_0\,U + u\,C''
```

```math
\pi_{\mathrm{is}} = \mathrm{PK}\{(x_0, u) : U = u\,G \land X_0 = x_0 H \land V' = x_0\,U + u\,C''\}
```

Issued, the note keeps $(U, V')$ and the hub's issuance proof. Its MAC is
$(U, V' - sU)$: $u C'' = (x_r + v x_v + m x_m + s) U$, so $V' = V + sU$.

A spend is granted when the hub answers it before the payer signs, so that it cannot record her spend and withhold the payee's notes. The hub draws a secret unlock $t$ for the grant, derived from a hub secret, the keyset id, $\mathrm{id}(S)$ and a fresh random salt, and seals every output under the same $T = tG$: it answers $\tilde V = V' + tU$ and

```math
\pi_{\mathrm{seal}} = \mathrm{PK}\{(x_0, u, t) : U = u\,G \land X_0 = x_0 H \land T = t\,G \land \tilde V = x_0\,U + u\,C'' + t\,U\}
```

The grant is the keyset id, $\mathrm{id}(S)$, $T$ and each output's $(U, \tilde V, \pi_{\mathrm{seal}})$, in order. Its head is $(T, h)$ with $h = \mathrm{TaggedHash}(\texttt{licash/grant/v3}, \text{grant bytes})$ (`Grant::head`), and the payer [signs](#spend) the head. Her signature then holds only for the seals she verified, and whoever checks a released $t$ against it needs only $T$, not the seals.

Releasing $t$ opens every output: $V' = \tilde V - tU$. Both proofs are
statistically sound ($X_0$, $U$, $T$ fix the witnesses), so anyone holding
the keyset, the opening and $(U, V')$, or $(U, \tilde V, T, t)$, can check
that the note was issued. That is what a claim publishes.

## Output amount

The payee's address includes the public scan key $B_v = b_v G$. For each spend $S$ the payer draws a fresh scalar $a$ and includes the ephemeral public key $A = aG$ in $S$. The payer computes $aB_v$ and the payee computes $b_v A$ with her private scan key $b_v$. Since $aB_v = b_v A$, both derive the same ECDH secret without transmitting it.

```math
\mathit{shared} = \mathrm{TaggedHash}(\texttt{licash/ecdh}, \mathrm{xcoord}(aB_v))
```

Both use $\mathit{shared}$ and the output index $j$ (`address::index`) to derive the note's public keys $P,Q$, blinding $s$ and amount mask. The output carries

```math
\mathit{enc} = v \oplus \mathrm{first}_8\big(\mathrm{TaggedHash}(\texttt{licash/value/amount}, \mathit{shared} \Vert j)\big)
```

The index and amount are big-endian, four and eight bytes respectively (in $u$ and in the transcripts the index is four bytes little-endian). The payee unmasks $v$, derives the note at $j$ with it, and accepts the output only if the derived commitment is the output's $C$. $\mathit{enc}$ is in $S$, so the payer cannot tell two payees two amounts for one spend.

## Range proof

The payer writes $v = \sum_{i<48} 2^i b_i$, commits to each bit as
$B_i = b_i X_v + \rho_i G$, proves each $B_i$ opens to 0 or 1 with a
[Cramer, Damgård, Schoenmakers][cds] OR-proof, and proves

```math
\mathrm{PK}\{(m, s') : C - \textstyle\sum_i 2^i B_i = m\,X_m + s'\,G\}
```

The 49 proofs are the AND of their sigma protocols under one challenge
$e$ (the composition [Borromean signatures][borromean] also use): bit $i$
sends $B_i, e_{i,0}, s_{i,0}, s_{i,1}$ and the verifier takes
$e_{i,1} = e - e_{i,0}$. That is 6,289 bytes an output. A base-3
decomposition (31 digits of 193 bytes, bounding $v < 3^{31}$) would be
about 3% smaller; base 4 saves almost nothing.

The bytes start with a version byte, so that another range proof (such as
ePrint 2024/1552's designated-verifier one, Example 7.8) can replace it
under a new keyset.

## Spend

A spend consumes input notes and creates outputs for the hub to issue. The hub accepts it only if, for each input,

- the note is one the hub issued: the payer shows its MAC without revealing which note it is ([Showing an input](#showing-an-input));
- the note is unspent: the spend names it by its identity $P \Vert Q$, which the hub looks up in its spend log and records once it accepts;
- its owner authorizes the spend with a signature under $P$ ([Authorization](#authorization));

and if, in each branch, the inputs' amounts equal the outputs' plus the branch's public fee, with every output in range ([Balance](#balance)). The hub sees no amount but the fee, so the first and the last are proofs about committed values.

$S$ names the keyset id, the payer's ephemeral key, each input's
$P \Vert Q$, each output's $C$ and $\mathit{enc}$ (41 bytes), each branch's
public fee in msat, and the lock's terms and refund outputs.
$\mathrm{id}(S)$ hashes those bytes and nothing else: the proofs below are
its witness, never hashed by the statement nor published.

### Showing an input

The note's MAC $(U, V)$, with $V = V' - sU$, proves that the hub issued it, but shown as it is, the hub would match it to the issuance it answered. The payer instead shows a randomized MAC with $v$ hidden and $m$ public. The hub recomputes $m$ from $P \Vert Q$, so the MAC it checks is the one on the identity it records spent. With $r, r', r_v, \rho$ random:

```math
U^* = r\,U \qquad C_V = r\,(V' - s\,U) + r' H \qquad C_v = v\,U^* + r_v G \qquad D = v\,X_v + \rho\,G
```

- $(U^*, rV)$ is a MAC on the same $(v, m)$, since $V$ is a multiple of $U$, and nothing links it to $(U, V)$. The hub refuses $U^* = 0$.
- $C_V$ hides $rV$, and $C_v$ hides $v$ on the base $U^*$: the two values the hub needs to check the MAC, without seeing either.
- $D$ commits to the same $v$ on $X_v$, the base the outputs' commitments use, for the [balance](#balance).

The hub computes, with its secret key,

```math
Z = (x_0 + x_r + m\,x_m)\,U^* + x_v C_v - C_V = (x_0 + x_r + v\,x_v + m\,x_m)\,U^* - r V + r_v X_v - r' H
```

For a valid MAC $rV = (x_0 + x_r + v x_v + m x_m) U^*$, so $Z = r_v X_v - r'H$, which the payer computes without the key. She proves

```math
\mathrm{PK}\{(v, r_v, r', \rho) : Z = r_v X_v - r' H \land C_v = v\,U^* + r_v G \land D = v\,X_v + \rho\,G\}
```

with $Z$ hashed into the challenge and not sent: the hub verifies against its own $Z$. The first two relations together say that $C_V - r'H = (x_0 + x_r + v x_v + m x_m) U^*$, a MAC on $(v, m)$ that only the holder of the key can make. The third carries that same $v$ into $D$.

### Balance

A spend has one branch, and a lock two: its payment and its refund, each balanced against the same inputs. With $f$ the branch's fee, inputs $k$ and outputs $j$, where $C_j = v_j X_v + m_j X_m + s_j G$:

```math
\textstyle\sum_k D_k - \sum_j C_j - f\,X_v = \big(\sum_k v_k - \sum_j v_j - f\big)\,X_v + \big(\sum_k \rho_k - \sum_j s_j\big)\,G - \big(\sum_j m_j\big)\,X_m
```

The payer proves

```math
\mathrm{PK}\{(a, b) : \textstyle\sum_k D_k - \sum_j C_j - f\,X_v = a\,G + b\,X_m\}
```

with $a = \sum_k \rho_k - \sum_j s_j$ and $b = -\sum_j m_j$. She can only if the coefficient of $X_v$ is zero, that is $\sum_k v_k = \sum_j v_j + f$, since she knows no discrete log relation between $G$, $X_v$ and $X_m$. The fee is public, so it enters as $f X_v$, a commitment with no blinding.

Each output's [range proof](#range-proof) keeps $v_j < 2^{48}$, as issuance kept each input's, so no sum of at most 64 amounts wraps around mod $n$. Without it, an output committing to $n - 1$, which is $-1$ mod $n$, would let another output exceed the inputs by one.

### Authorization

A shown MAC proves that the note was issued, not that its holder may spend it. Only the owner of the one-time key $P$ can authorize spending the note, so each input's owner signs under its $P$ (BIP340) the digest

```math
\mathrm{TaggedHash}(\texttt{licash/authorize-plain/v2}, \mathrm{id}(S))
```

or, for a granted spend with head $(T, h)$ ([Issuance](#issuance)),

```math
\mathrm{TaggedHash}\big(\texttt{licash/authorize-grant/v3}, \mathrm{id}(S) \Vert \mathrm{TaggedHash}(\texttt{licash/grant-commitment/v3}, T \Vert h)\big)
```

Locks are not granted.

An output's position $j$ in its branch is the index its keys and blinding
are derived at, and its issuance index is `address::index(branch, j)`,
refund outputs from $2^{31}$: the order of outputs is part of $S$. A
branch is numbered 0 (payment) or 1 (the lock's refund) in its balance
proof, and input $i$ is shown at index $i$.

`MAX_INPUTS = 64` and `MAX_OUTPUTS = 64` (16 before graph 20: a hub takes
more than 16 only while no contract of an earlier graph lives, and says so
in `Info::max_outputs`). A note holds at most $2^{48} - 1$ msat (about
2,814 BTC, far above a contract's cap).

The hub checks the witness before it grants or records a spend, and need
not keep it: no dispute reads it.

## Public and hidden amounts

An amount is the coefficient of $X_v$ in a commitment, and every check is a relation between commitments. A public amount enters the same relations, with the verifier supplying its term:

- A public-amount [issuance](#issuance) sends $v$ with $C$ and a proof that $C - v X_v = m X_m + s G$ for some $(m, s)$ she knows, in place of a range proof. The note is then like any other: its MAC and presentation have the same form, and since the hub saw neither $m$ nor $s$, the $P \Vert Q$ that a later spend names does not point back to $C$. Such a note is spent with hidden-amount notes in one balance.
- The fee is public in $S$ and enters the balance as $f X_v$.
- A claim publishes the amount and blinding of each note it claims, and a cooperative close sends them to the hub, after paying the notes to itself into one of exactly the claim ([What it assumes](#what-it-assumes)).

## Transcripts

Every challenge is
$H_s(\mathit{tag}, \text{value keyset id}, \mathit{context}, \mathit{index}, \mathit{body})$,
with one tag per relation (`licash/value/is`, `/seal`, `/public`,
`/range`, `/show`, `/balance`), as context $\mathrm{id}(S)$ (a public
context for a hub's own lock) and as index the proof's position in the
spend (the branch, for a balance), four bytes little-endian. The body is the
statement's points and public values (the amount of a public proof, the
counts and fee of a balance, $m$ and $Z$ of a show), then the commitments.
Proofs are in $(e, s)$ form: the verifier recomputes the commitments.

## Recovery

A claim item publishes $P \Vert Q$, $v$ and $s$ (105 bytes with its tag);
a pending item also its source, branch, position and preimage, a funded
item its position. Its kind says what makes $v$ the note's:

- Settled: the filing's witness carries the issuance (the issuing spend's
  id and output index, or a public-issuance domain) and
  $(U, V', \pi_{\mathrm{is}})$ or the opened seal
  $(\tilde V, T, t, \pi_{\mathrm{seal}})$. The statement recomputes $C$,
  rejects $U = 0$, checks the proof and the hold signature, and counts $v$.
- Pending: it counts only if its recomputed $C$ is the commitment of
  output `index` of `branch` in the proposal the statement holds for its
  source.
- Funded: its recomputed $C$ is the Base's committed output at `index`.

The statement does not see a spend's input values, so it caps what an
uncertified source gives back: the items counted from a branch of a spend
$S$ no certificate vouches for (fallbacks of a Plain source, a lock's pay
or refund outputs) are worth together at most the values of $S$'s inputs
the claim shows, less that branch's fee. A Plain source's inputs are items
of the claim (those not found invalid). A lock of her own notes has none
as items (they would count twice), so its filing carries the issued notes
of its inputs, in body order, verified as the filing is read. A certified
source rests on the issuer's signature and has no cap.

A funded note is a public-amount issuance: the Base names each funded
output as $C \Vert v$ (41 bytes) and commits to the list. The statement
checks that the amounts sum exactly to her deposit and that a funded item
opens its output's $C$ at that amount.

A spend cited as evidence needs no input note: whoever signed a spend of
$P \Vert Q$ gave that identity up. A second claim and a spend void a
claimed note by its identity, so two notes of one identity and two amounts
void each other.

## Fees

`base + output fee × outputs` per branch, public in $S$. There is no fee
in proportion to the amount, nor a note paid to the hub: the hub's income
is a counter.

## What it assumes

The credential is statistically anonymous: nothing the hub sees at
issuance links to the presentation. A claim is the exception, forced or in a cooperative close, whose filing the holder sends the hub: an item opens $C$, so the hub can find the output that issued each claimed note, and with it the note's amount and when she received it (the payer's spend stays unlinked to its inputs). Spends reveal no such link. So before a cooperative close the wallet pays its notes at the hub to itself, one note of exactly the claim and the change, unless the claim is already one note such a payment made whose sibling the hub never saw opened, or the hub's spend fee is above 10 sat or 1% of the claim. The claim then opens that note alone: the hub finds the payment, not the notes it spent, and learns how many there were and that it made change, not how much. A later close pays that change to itself again before claiming it.

Commitments bind, and forgery, range and balance soundness hold, under the
discrete logarithm assumption on secp256k1 (MAC unforgeability in the
algebraic group model under 3-DL, [ePrint 2024/1552][ucmz], Theorem 5.1).
The hub knows the logarithms of $X_v$ and $X_m$, which lets it open its own
commitments two ways and nothing more: the holder's evidence is her
signatures and openings.

[ucmz]: https://eprint.iacr.org/2024/1552
[rfc9380]: https://www.rfc-editor.org/rfc/rfc9380
[bip340]: https://github.com/bitcoin/bips/blob/master/bip-0340.mediawiki
[cds]: https://link.springer.com/chapter/10.1007/3-540-48658-5_19
[borromean]: https://github.com/Blockstream/borromean_paper
