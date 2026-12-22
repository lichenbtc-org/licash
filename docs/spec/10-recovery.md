# Recovery

This chapter covers a recovery as it unfolds on Bitcoin: each step, who takes it, by when, what it publishes, what the other side checks, what each ending pays, and the routes by which a holder asks the hub off chain. Read [07-contract.md](07-contract.md) first for the contract's terms and transactions, [09-claim.md](09-claim.md) for the claim a recovery publishes, and [01-primitives.md](01-primitives.md) for the encodings. The statement the hub proves is in [11-statement.md](11-statement.md). The sections [Evidence](#evidence), [Disclosure](#disclosure) and [What is owed](#what-is-owed) say what the hub's evidence and disclosure are and how a claim's amount owed is computed. Test vectors for this chapter are in [vectors/10-recovery.json](vectors/10-recovery.json) and [vectors/10-recovery-hub.json](vectors/10-recovery-hub.json), in the format of [vectors/README.md](vectors/README.md).

A recovery is the dispute of Lichen's hub-proves graph (`GRAPH_VERSION` 3, see [07-contract.md](07-contract.md)) behind Licash's front: the holder requests an amount $`b`$, the hub responds with what the claim is owed, $`b'`$, and proves it only if the holder contests. The reference builds and opens graph ids from 16 on (`PI1_ALONE_FROM`); what its code still reads of earlier ids is marked as history where it appears ([What is owed](#what-is-owed)). Every such graph carries the claim and the disclosure in a leaf envelope (`LEAF_FROM` is 15), which is the only carrier this chapter describes. Where a rule starts at a later graph id the text says so.

## Overview

**Reference:** `crates/licash-contract/src/graph.rs` (module documentation, `Spec`, `windows`), `crates/licash/src/base.rs` (`GraphTerms`), lichen `crates/babe/src/graph.rs` (`link_leaf`, `terminal_leaf`), lichen `crates/contract/src/graph.rs` (`POST_CSV`)

The dispute is a chain of transactions presigned when the contract opened ([07-contract.md](07-contract.md)). Each step spends the main output (output 0) of the step before it. Every arrow below is a spend of that output, and every terminal pays the contract's funds out for good.

```text
F (contract output)
 └─ request R                                       holder: b, E. Outputs: main 0, anchor 1,
     │                                              slot 2, purse 3 (when it exists)
     ├─ request_timeout (w_H after R)               pays b
     ├─ slot of R                                   publish P (holder) or reclaim
     │                                              (hub, k after R)
     └─ respond X                                   hub: b'. Outputs: main 0, anchor 1,
         │                                          disclose slot 2
         ├─ respond_timeout (w_X after X)           pays b'
         ├─ slot of X                               disclose D (hub)
         └─ contest C                               holder
             ├─ contest_timeout (w_A after C)       pays b and the hub's reserve
             └─ assert A                            hub: pi_1
                 ├─ success (Delta_2 after A)       pays b'
                 └─ challenge_assert H              holder
                     ├─ wrongly_challenged_k (hub)  pays b'
                     └─ failure (Delta_1 after H)   pays b and the hub's reserve
```

The windows are terms of the Base ([07-contract.md](07-contract.md)):

| Symbol | Base term | Counted from |
| --- | --- | --- |
| $`w_H`$ | `response_window` | The block of R. |
| $`k`$ | `publication_window` | The block of R, for the hub's reclaim of the slot. From graph id 17 also the block of X, for the disclosure (see [Deadlines](#deadlines)). |
| $`w_X`$ | `contest_window` | The block of X. |
| $`w_A`$ | `assert_window` | The block of C. |
| $`\Delta_2`$ | `challenge_window` | The block of A. |
| $`\Delta_1`$ | `answer_window` | The block of H. |

The terminals are the contract's own presigned transactions. A terminal waits its window by a relative timelock on its input (BIP 68), so it is valid in a block at height $`\mathit{parent} + \mathit{window}`$ or later, where $`\mathit{parent}`$ is the height of the block of the transaction it spends. The window is counted from the block that confirms the parent and never from a broadcast.

| State | Holder's position | Hub's position |
| --- | --- | --- |
| F confirmed, no R | May request until `request_height`. A contract she never requests ends by the default close at `close_height` ([08-opening.md](08-opening.md)). | Nothing to do. |
| R confirmed, P not yet | Must publish P before $`k`$ blocks pass. Hub silent for $`w_H`$ pays her $`b`$. | Waits for P. May reclaim the slot from block $`h(R) + k`$. Must respond before block $`h(R) + w_H`$. |
| P confirmed | Waits for the response. | Judges the claim (the section "What is owed"). Owed all of $`b`$: stays silent. Owed less: responds with $`b'`$ and discloses. |
| X confirmed | Checks the response ([What the holder checks of a response](#what-the-holder-checks-of-a-response)). Accepted: waits $`w_X`$ for `respond_timeout`. Not borne out: contests before block $`h(X) + w_X`$. | Waits. Its disclosure must be in a block by $`h(X) + k`$ (graph id 17 on). |
| C confirmed | Waits for the assertion. Hub silent for $`w_A`$ pays her $`b`$ and the hub's reserve. | Must assert a proof before block $`h(C) + w_A`$. |
| A confirmed | Checks the proof ([Asking the hub off chain](#asking-the-hub-off-chain)). Proves: leaves it, `success` pays $`b'`$ after $`\Delta_2`$. Does not prove: challenges before block $`h(A) + \Delta_2`$. | Waits. |
| H confirmed | Waits. Hub silent for $`\Delta_1`$ pays her $`b`$ and the hub's reserve. | Must answer with a kept instance before block $`h(H) + \Delta_1`$. |

Every link has a relative timelock on its input as well, so that nothing of the opponent's sits unconfirmed under it: R is valid in a block at height $`h(F) + \mathit{to\_self\_delay}`$ or later (the `request` leaf of F's output 0, `to_self_delay` a Base term), and each of X, C, A, H and the answer (`wrongly_challenged_k`) in a block at height $`h(\mathit{parent}) + 1`$ or later (`POST_CSV` is 1). The publication P and the disclosure D have no timelock, and the reclaim is valid $`k`$ blocks after R. The windows above are the terminals' timelocks, each on the leaf named for the terminal in the output it spends. Confirmation counts for every one of these locks: the block of the parent, not the broadcast.

In this chapter C is the contest. The commitment transaction of a publication, which [07-contract.md](07-contract.md) and [09-claim.md](09-claim.md) call $`C`$ too, is written $`C_m`$.

## Before a recovery

**Reference:** `apps/contracts/src/holder/recovery.rs` (`force_close_with`, `Run::commit`, `RESTORED`), `apps/contracts/src/holder/safety.rs` (`Safety`), `apps/contracts/src/holder/exit.rs` (`planned_force`, `deadlines`, `TIMEOUT_SLACK`, `DAY`), `crates/licash/src/base.rs` (`Base::fundable_at`)

A holder starts a recovery from her contract's records and her coins. Before she signs R she MUST have:

- The opened contract exactly as signed at opening ([08-opening.md](08-opening.md)): the Base, the presigned transactions and signatures of both parties, and her one-time keys for $`b`$ and $`E`$. A recovery reads its windows from the terms she signed, never from the hub's current quote.
- The filing of her claim ([09-claim.md](09-claim.md)) and the digest $`E`$ of its claim, fixed before R is signed. The holder pins the filing, the amount $`b`$ and $`E`$ durably before any signature of R leaves her.
- F confirmed and buried (`funding_depth` blocks deep, a Base term). The reference holder refuses to start a recovery of a contract whose F it does not hold as buried (error "its F is not buried in the chain yet").
- A current backup. Her notes' records are the claim's items, and a note spent after the backup was made is still claimed in the stale filing: spent notes in a filing do not by themselves incur a penalty, only what is still unspent is paid. A recovery started from a restored backup is held until its owner confirms that no other copy started one (see One claim per contract).
- Coins of her own on Bitcoin for fees ([Fees](#fees)). From graph id 18 (`SLIM_FROM`) the holder has no reserve and no purse, and the recovery is started only if her coins pay for it.

**By when.** R MUST be in a block at height at most `request_height` (a Base term). The windows after it are built to end before `close_height`: Base validation requires $`\mathit{request\_height} + w_H + w_X + w_A + \Delta_2 + \Delta_1 \le \mathit{close\_height}`$, and `request_height` above the checkpoint's height. R is valid only from block $`h(F) + \mathit{to\_self\_delay}`$ (the relative timelock of its input), and the reference holder broadcasts it once $`\mathit{tip} + 1 \ge h(F) + \mathit{to\_self\_delay}`$. A party that agrees a Base checks, at the tip it sees, that $`\mathit{tip} + \mathit{funding\_depth} + \mathit{to\_self\_delay} + \mathit{deadline\_margin} \le \mathit{request\_height}`$ (`Base::check`, `fundable_at`: F buried, then R's delay, with the margin to spare); this is a check at opening, not of the Base's bytes. The reference holder refuses to broadcast R at a tip where $`\mathit{tip} + 1 > \mathit{request\_height}`$ (error "past the request deadline"), and refuses to start a recovery once the tip has reached `request_height` (error "its protection ended at block ...").

Every window that follows counts from the block of the step before it, so the last step of a recovery is certain to end by $`\mathit{request\_height} + w_H + w_X + w_A + \Delta_2 + \Delta_1`$ and that is at most `close_height`. A holder who requests late spends the whole sum and no longer has time to challenge a late assertion before the default. **Reference default:** a wallet plans to have R confirmed by $`\mathit{request\_by} = \mathit{request\_height} - (w_H + \mathit{exit\_margin} + \mathit{timeout\_slack})`$, with `timeout_slack` 6 blocks and an `exit_margin` the user chooses. The reference exit keeper pays out notes from the contract's hub three days ($`3 \times 144`$ blocks) before `request_by` and forces the close one day before it.

**One claim per contract.** A holder MUST file one claim per contract. The one-time key on $`E`$ signs one digest: a second signature on another $`E`$ reveals enough of the key that a hub holding it proves the claim owed nothing (graph id 16 on, `two_claims_void`, with the request's other signature carried as `other_e` in the statement's input, [11-statement.md](11-statement.md)). A reorganization may mine a second R of hers in place of the first (same txid, other witness), so a wallet MUST NOT sign a second R of another $`b`$ or $`E`$ for a contract it already signed one for, even if the first has not confirmed. A wallet restored from a backup MUST hold new requests until the owner confirms that no other copy of the wallet started a recovery: the reference refuses the start with the text "Restored backup: check that no other copy started recovery for this contract". It also records any pending R it sees in the node's mempool and refuses a start that would sign another claim.

## The steps

**Reference:** `crates/licash-contract/src/dispute.rs` (`Opening::request`, `publication`, `commitment`, `commitment_from`, `sign_publication`, `contest`, `challenge`; `HubOpening::respond`, `disclosure`, `assert`, `answer`, `reclaim`, `seal`), `crates/licash-contract/src/graph.rs` (`SLOT`, `Spec::slot`, `Spec::disclose`, `PURSE_VOUT`), `crates/licash-contract/src/exit.rs`, `apps/contracts/src/hub/dispute.rs` (`decide`, `reclaim`, `assert`, `answer`, `settle`), `apps/contracts/src/holder/recovery.rs` (`observed`, `answered`, `watch`)

The transactions' construction (inputs, outputs, scripts, presignatures) is [07-contract.md](07-contract.md)'s. This section says what each carries, who may post it, its deadline and what the other side checks. Each presigned link has a fixed txid: its inputs, sequences, outputs and version are presigned, and the one-time signatures on $`b`$, $`E`$ and $`b'`$, the signature on $`\pi_1`$, the revealed secrets and the answer's message $`m`$ are only in its witness, which a txid does not cover, so the txid does not change with the $`b`$, $`b'`$ or $`\pi_1`$ signed. A party recognizes a link by comparing the txid of a transaction that spends the previous main output to the presigned txid of the link it expects. Every output position below is a vout: main 0, anchor 1 (only its poster's payment key spends it, for a fee child), slot 2 (`SLOT_VOUT`, 330 satoshis), purse 3 (`PURSE_VOUT`).

### Request

Posted by the holder. R spends F's output 0 and carries two one-time signatures in its witness: on the 4-byte word that stands for $`b`$ units of the payout ($`b \le \mathit{cap}`$, the word as [07-contract.md](07-contract.md) defines it, signed as its 4 bytes big-endian) under her one-time key for $`b`$, and on the 32-byte digest $`E`$ of her claim ([09-claim.md](09-claim.md)) under her key for $`E`$. The keys are chains of HASH160 (20-byte) digits of base 16: 10 chain ends for $`b`$ (8 message digits and 2 of checksum) and 67 for $`E`$ (64 and 3). The Base binds them as $`\mathrm{TH}(\texttt{"licash/hp/request-keys"}, \mathit{b\_ends} \mathbin{\Vert} \mathit{e\_ends})`$ (`holder_wots`), with each chain end as its 20 bytes in digit order. Its witness holds the signature on $`E`$, then the one on $`b`$, bottom first.

R's outputs are the main output 0, the holder's anchor 1, the claim slot 2, and, when the holder has a reserve (graph ids before 18) and it affords one, her purse at output 3: all her reserve but the dust limit, to her fee script, at most half the hub's reserve. Its deadline is `request_height`, and it is valid from block $`h(F) + \mathit{to\_self\_delay}`$. Its other values are [07-contract.md](07-contract.md)'s.

The hub, on seeing a spend of F's output 0, MUST check that it is the presigned R (by its txid) before it plays the dispute, and reads $`(b, E)`$ from its witness as the payout counts the signed word. A spend by another transaction is the default close, a fold, or an unknown transaction, and starts no dispute. A reorganization may replace R by another R of the same txid that signs another word; then the hub signs nothing new for it (the same $`b`$ and another $`E`$ is answered by its first response, which the statement holds of through her two signatures on $`E`$).

### Publication

Posted by the holder, signed by her claim key. P spends the request's slot (output 2 of R) by the slot's `publish` leaf, a one-signature script under the Base's `claim_key` with no timelock, and carries the claim of [09-claim.md](09-claim.md) as the bytes of an envelope: a leaf script of a commitment coin that P spends beside the slot, whose spend reveals those bytes in its witness and no other. The commitment $`C_m`$ is a transaction of the holder's before P: it spends her purse (R's output 3) or, from graph id 18, coins of her own, and pays a coin of 330 satoshis at output 0 whose script commits to the envelope of the filing, and the rest less its fee at output 1 to her fee script. The graph and the statement fix only that P spends the slot and that its envelope inputs carry the filing ([07-contract.md](07-contract.md), [09-claim.md](09-claim.md)); the rest of this paragraph is how the reference holder builds it. **Reference default:** P has these inputs, in this order: R's slot (output 2, by `publish`), R's anchor (output 1, so that R's fee is paid by P's package), $`C_m`$'s output 0 (by the envelope leaf) and output 1, then any further coins of hers for its fee. Its outputs are, in this order: a fee coin to her fee script for her later terminals ([Fees](#fees)), then her change to an address of her wallet, left out when below the dust limit (330 satoshis). It is signed by the claim key on the slot input over every input and output (`SIGHASH_DEFAULT`) once its inputs and outputs are final, so that no other party can add an input to pin it out of blocks at a lower rate.

The filing MUST NOT exceed the Base's `max_publication_bytes` (and so `max_transaction_bytes`). P MUST be in a block of height at most $`h(R) + k - 1`$ to be safe from the hub's reclaim: the `publish` leaf has no timelock, so P in a later block still wins if the hub's reclaim is not in a block before it. If R is still in the mempool the holder broadcasts R, $`C_m`$ and P as one package (P's fee pays for R). The claim published is the one whose digest $`E`$ she signed in R: the statement checks that the published bytes hash to $`E`$.

What the hub MUST check: that P spends R's slot by the `publish` leaf (any other spender of the slot, the hub's reclaim included, makes her claim read as empty), reads the claim bytes from the witness of that spend through the contract's carrier, and decides on a claim once P is deep enough. **Reference default:** the hub decides once P has `funding_depth` confirmations (a Base term, at least 1) and retires the notes the claim names in its ledger at the same depth, whatever the dispute pays her: she gave them up for it. A hub MUST NOT accept a spend of a note after it has retired it for a claim.

### Reclaim

Posted by the hub. If R's slot is unspent $`k`$ blocks after R, the hub may spend it by the `reclaim` leaf (a signature under the hub's payment key, relative timelock $`k`$), paying the slot's value to its payout script. The slot's spender then carries no claim: the statement reads empty bytes, her claim is owed nothing, and the dispute goes on: the hub responds $`b' = 0`$, as for any claim owed less than $`b`$. It is valid from block $`h(R) + k`$: from that block on, P and the reclaim compete for the slot, and P in an earlier block wins. The hub's reclaim is signed again over every input and output (`SIGHASH_DEFAULT`) with its fee coin, so that none can be added to it ([Fees](#fees)).

The holder, seeing the reclaim, MUST treat her claim as void for this recovery, and she may not publish another: the one-time key on $`E`$ signs one claim ([Before a recovery](#before-a-recovery)).

### Response

Posted by the hub, in a block of height at most $`h(R) + w_H - 1`$. X spends R's output 0 and carries one one-time signature: the hub's one-time key for $`b'`$ (10 chain ends as the holder's key for $`b`$; it is not in the Base, the presigned set binds it, [07-contract.md](07-contract.md)) on the 4-byte word of $`b'`$ units, big-endian, $`b' \le \mathit{cap}`$. X is valid from block $`h(R) + 1`$. X's outputs are the main output 0, the hub's anchor 1 and the disclose slot 2 (330 satoshis, spendable by the `disclose` leaf under the hub's payment key, no timelock). The hub responds only when the claim is owed less than $`b`$; a claim owed all of $`b`$ is left unanswered (see [Endings](#endings)).

What the holder MUST check: that the spender of R's output 0 is the presigned X, and that $`b'`$ is what the payout counts of the word signed. A word beyond the payout's outputs counts as a $`b'`$ above the cap, which concedes ([What the holder checks of a response](#what-the-holder-checks-of-a-response)).

What the hub decides, before it signs: it pins the evidence it responds on and the response durably before it signs (so that it never signs a second $`b'`$ with the one-time key), and responds with $`b'`$ equal to what the claim is owed on that evidence, rounded down to whole $`2^{\mathit{low\_bits}}`$ units by the payout.

### Disclosing

Posted by the hub, in X's disclose slot. D spends X's output 2 by the `disclose` leaf and carries the disclosure bytes (the section "Disclosure") as an envelope in the witness of a fee coin the hub spends beside the slot (the coin is an envelope tree of the hub's payment key). It pays no value out: its one output is an `OP_RETURN` script of the single byte `0x6a` and value 0, the whole coin going to the fee. D is signed over every input and output (`SIGHASH_DEFAULT`). A response whose evidence cites no secret has nothing to disclose and the hub posts no D.

The statement counts D by one rule, and the holder decides by another. From graph id 17 (`DISCLOSE_BY_FROM`) the statement counts a disclosure only in a block of height at most $`h(X) + k`$ (`disclosed_in_time`, counted from X's block, with the Base's `publication_window`): one in a later block is read as no disclosure. Below id 17 a disclosure in any block counts. The holder, whatever the graph, decides at her contest deadline $`h(X) + w_X - 1 - \mathit{deadline\_margin}`$ on what she sees then, so a hub that wants her to leave the response alone needs D in a block before then. The reference hub broadcasts D with X, and again while the contest window lasts and no contest is in a block, to be in a block $`\mathit{deadline\_margin} + 2`$ blocks before the holder's contest becomes due.

What the holder MUST check: that D's witness reveals bytes equal to the encoding of what her computation of the claim says the evidence needs disclosed ([What the holder checks of a response](#what-the-holder-checks-of-a-response)), in a block that counts.

### Contest

Posted by the holder. C spends X's output 0 and carries nothing of hers beyond the presigned signatures; its fee is paid by its fee child ([Fees](#fees)). A holder contests when her check of the response does not bear it out (or cannot be made in time). C is valid from block $`h(X) + 1`$ and MUST be in a block of height at most $`h(X) + w_X - 1`$. **Reference default:** the holder aims for a block `deadline_margin` blocks earlier, $`h(X) + w_X - 1 - \mathit{deadline\_margin}`$, and raises its fee as that nears. A holder who does not contest leaves the response, and `respond_timeout` pays $`b'`$ after $`w_X`$ blocks.

The hub, seeing C, MUST prove the response: it makes the proof of the statement ([11-statement.md](11-statement.md)) from the exit's blocks, its evidence and her request, and asserts it. It MAY wait until X is `work_depth` blocks deep before it proves. A hub that disputes a claim owed whole on request (the test feature below) asserts nothing.

### Assert

Posted by the hub, valid from block $`h(C) + 1`$ and in a block of height at most $`h(C) + w_A - 1`$. A spends C's output 0 and carries the hub's signature of $`\pi_1`$ in its witness. $`\pi_1`$ is the $`A`$ element of a Groth16 proof of the statement: the hub signs the digits of $`\pi_1`$ (`asserted_digits`) with a one-time key of the hub's, a Winternitz key from graph id 18 and a Lamport key before it. A carries $`\pi_1`$ alone: $`\pi_2`$ and $`\pi_3`$ (96 bytes) are not on chain, and the hub hands them to the holder at the proof route ([Asking the hub off chain](#asking-the-hub-off-chain)). The Base requires $`w_A > \mathit{work\_depth} + 1`$, so the window outlasts the work the statement wants on top of X. **Reference default:** the hub aims for $`h(C) + w_A - 1 - \mathit{deadline\_margin}`$, and posts only once X is `work_depth` blocks deep (the statement's work).

What the holder MUST check on seeing A: that its txid is the presigned A, and that the proof verifies: the proof assembled from the $`\pi_1`$ the chain shows and the $`\pi_2`$ and $`\pi_3`$ the hub shows her verifies under the contract's journal and the Base's program and setup ([11-statement.md](11-statement.md)). If she cannot obtain $`\pi_2`$ and $`\pi_3`$ or the proof does not verify, she challenges.

### Challenge

Posted by the holder, valid from block $`h(A) + 1`$ and in a block of height at most $`h(A) + \Delta_2 - 1`$. H spends A's output 0 and reveals the secrets of the digits of $`\pi_1`$ the hub signed, adapting the hub's presignatures (`challenge_wire`): it reveals her garbling's secrets for those digits. She SHOULD NOT challenge an assertion whose proof verifies as the hub shows it: a hub that holds a valid proof answers any challenge of it (any valid $`\pi_2`$ and $`\pi_3`$ decrypt for that $`\pi_1`$), and `wrongly_challenged_k` pays $`b'`$ as `success` does. **Reference default:** she asks the hub for $`\pi_2`$ and $`\pi_3`$ on seeing A, waits until half of the blocks left to her deadline ($`h(A) + \Delta_2 - 1 - \mathit{deadline\_margin}`$) for it to show a proof that verifies, and challenges if it does not. The challenge is large (about 21,000 virtual bytes with its fee child, measured), and the reference holder sets aside a coin of her own for its fee child and tells her before she forces a close if her coins hold none.

The hub, seeing H, MUST answer with a kept instance (`wrongly_challenged_k`, for the index $`k`$ of the instance among the kept ones, not its number among all instances) whose circuit opens on the proof it asserted. The hub checks that H reveals secrets of the digits it signed (`extract` of the revealed secrets from H's witness), then reveals the hashlock preimage of one kept instance that evaluates to the proof.

### Answer

Posted by the hub, valid from block $`h(H) + 1`$ and in a block of height at most $`h(H) + \Delta_1 - 1`$. The answer is `wrongly_challenged_k` for a kept instance $`k`$: the presigned transaction of that instance, with the instance's message $`m`$ as its witness, spending H's output 0. It pays like `success`. **Reference default:** the hub aims for $`h(H) + \Delta_1 - 1 - \mathit{deadline\_margin}`$, trying each kept instance in order until one answers.

What the holder MUST check: nothing beyond the txid: the presigned `wrongly_challenged_k` pays $`b'`$ and a transaction that spends H's output 0 and is not `failure` or a presigned answer is not part of the contract (the reference holder stops following the recovery and reports an unrecognized transaction).

### Terminal

Any party may post a terminal (`request_timeout`, `respond_timeout`, `contest_timeout`, `success`, `failure`) once its window passes, with a fee coin appended to its input list (`SIGHASH_ALL | ANYONECANPAY` presignature, one fee coin of any party's, [Fees](#fees)). Its txid is presigned, and its outputs are fixed. The payouts are in [Endings](#endings).

## Deadlines

**Reference:** `crates/licash-contract/src/graph.rs` (`Windows`, `windows`), `crates/licash/src/base.rs` (`GraphTerms`, `Base::validate`), `crates/licash/src/recovery.rs` (`disclosed_in_time`, `DISCLOSE_BY_FROM`), `apps/contracts/src/hub/dispute.rs` (`respond_deadline`, `assert_deadline`, `disclose_deadline`, `waits`), `apps/contracts/src/holder/recovery.rs` (`answered`, `post_contest`, `post_challenge`, `observed`)

Every window is counted from the confirmation of the transaction it follows. A step's deadline is a block height: the last block in which it may be and still beat the terminal that its window opens. Let $`h(T)`$ be the height of the block of transaction $`T`$.

| Window | Counted from (must confirm first) | The step must be in a block at height at most | The terminal it beats becomes valid at | Enforced by |
| --- | --- | --- | --- | --- |
| Request | F, then `to_self_delay` | `request_height` (R) | The `default`, from `close_height` | Absolute heights: the `default` leaf of F's output (`nLockTime` `close_height`) and the Base's `request_height`; R's own earliest block, $`h(F) + \mathit{to\_self\_delay}`$, is a relative timelock on F's output 0 (leaf `request`) |
| $`k`$, publication | R | $`h(R) + k - 1`$ (P) | `reclaim`, at $`h(R) + k`$ | Relative timelock $`k`$ on the leaf `reclaim` of R's output 2 (the slot); P has none |
| $`w_H`$, response | R | $`h(R) + w_H - 1`$ (X) | `request_timeout`, at $`h(R) + w_H`$ | Relative timelock $`w_H`$ on the leaf `request_timeout` of R's output 0 |
| $`k`$, disclosure (graph id 17 on) | X | $`h(X) + k`$ (D counts only up to it) | None: a later D counts as no disclosure | The statement's rule (an absolute height from X's block); D has no timelock |
| $`w_X`$, contest | X | $`h(X) + w_X - 1`$ (C) | `respond_timeout`, at $`h(X) + w_X`$ | Relative timelock $`w_X`$ on the leaf `respond_timeout` of X's output 0 |
| $`w_A`$, assertion | C | $`h(C) + w_A - 1`$ (A) | `contest_timeout`, at $`h(C) + w_A`$ | Relative timelock $`w_A`$ on the leaf `contest_timeout` of C's output 0 |
| $`\Delta_2`$, challenge | A | $`h(A) + \Delta_2 - 1`$ (H) | `success`, at $`h(A) + \Delta_2`$ | Relative timelock $`\Delta_2`$ on the leaf `success` of A's output 0 |
| $`\Delta_1`$, answer | H | $`h(H) + \Delta_1 - 1`$ (the answer) | `failure`, at $`h(H) + \Delta_1`$ | Relative timelock $`\Delta_1`$ on the leaf `failure` of H's output 0 |

Every link after R (X, C, A, H, the answer) is also valid only from one block after its parent (`POST_CSV`), so its window leaves $`w - 1`$ blocks in which it can be in a block. P and D have no such lock.

Confirmation counts, not broadcast: every relative timelock counts from the block of the output it spends, a step that is only in the mempool when the terminal is valid is not safe from it, and a step and the terminal that spends the same output cannot both be in the chain. A step in the last block before the terminal is valid is in time. **Reference default:** both parties plan to have their transaction in a block `deadline_margin` blocks (a Base term, at least 1) before the last one, and broadcast so that it can be in a block by then: the hub's response by $`h(R) + w_H - 1 - \mathit{deadline\_margin}`$, its assertion by $`h(C) + w_A - 1 - \mathit{deadline\_margin}`$, its answer by $`h(H) + \Delta_1 - 1 - \mathit{deadline\_margin}`$; the holder's contest by $`h(X) + w_X - 1 - \mathit{deadline\_margin}`$ and her challenge by $`h(A) + \Delta_2 - 1 - \mathit{deadline\_margin}`$. The reference hub's disclosure is broadcast at the latest at $`\min(h(X) + w_X - 1 - \mathit{deadline\_margin} - 2, h(X) + k - 1)`$, the second bound only from graph id 17.

The publication window and the disclosure window are the same Base term, `publication_window` ($`k`$), counted from two events: from R for the reclaim (the window the holder publishes in) and, from graph id 17, from X's block for the disclosure (`disclosed_in_time`: the disclosure's height at most $`h(X) + k`$). They are not separate terms. The assertion window $`w_A`$ is counted from the contest C (the `contest_timeout` leaf waits $`w_A`$ blocks on C's output), not from the response.

The Base validation bounds the windows as follows (a Base that fails any of them is refused at opening): `to_self_delay` and `deadline_margin` above 0; $`k > 1`$; $`w_H > k + 1`$; $`w_A > \mathit{work\_depth} + 1`$; $`w_X`$, $`\Delta_2`$ and $`\Delta_1`$ each above 1; `request_height` above the checkpoint's height; $`\mathit{request\_height} + w_H + w_X + w_A + \Delta_2 + \Delta_1 \le \mathit{close\_height}`$; and $`\text{checkpoint height} + \mathit{max\_headers} \ge \mathit{request\_height} + w_H + \mathit{work\_depth}`$, so that a late recovery can still be proven. Lichen's graph also requires $`k`$ above its post lock and $`w_H`$ above $`k`$ plus it, and $`w_X`$ above it (`POST_CSV`, [07-contract.md](07-contract.md)). These are the window rules among those of [What a reader MUST refuse](07-contract.md#what-a-reader-must-refuse), which also bound the close, the reserves and the dust.

A reorganization may take a block out and mine a transaction later or not at all. The holder, seeing a block go that held a step, MUST wait for that step again (it still holds what she signed and posts it as it was); and a party SHOULD NOT treat a terminal or a step as final before it is deep: **Reference default:** the hub treats an end as final after $`\max(\mathit{funding\_depth}, 6)`$ confirmations.

## Endings

**Reference:** `crates/licash-contract/src/graph.rs` (`Spec::links`, `Spec::pay`, `RETURNED`, `REDUCED`, `RETURNING`, `purse`), lichen `crates/contract/src/leaves.rs` (`payout_less_signed`), `apps/contracts/src/holder/recovery.rs` (`paid`, `observed`)

The pool is $`2^{\mathit{bits}} - 1`$ satoshis, or the cap when that is larger, paid out in outputs by the bits of the signed word. Each bit output is spent by the holder's leaf when its bit is set in the word and by the hub's leaf when it is clear, so the holder receives the bits set and the hub the pool less them; the bits below `low_bits` have no output, so a payout of $`b`$ or $`b'`$ is rounded down to whole $`2^{\mathit{low\_bits}}`$ units and the holder loses less than that to rounding ([07-contract.md](07-contract.md) has the payout's outputs, their leaves and the waits of the signer's). Her claim's amount owed is whole satoshis, rounded from the notes' sum in msat (the section "What is owed"). Below, $`r_A`$ and $`r_H`$ are the holder's and the hub's reserves ($`r_A`$ is 0 from graph id 18, and then there is no purse), and the links' costs are what the links before the terminal took of the contract (their floors, anchors, the two slots and the purse), which come out of the hub's reserve. The exact outputs and values are [07-contract.md](07-contract.md)'s.

| Ending | Triggered by | The holder receives | The hub receives |
| --- | --- | --- | --- |
| `request_timeout` | R confirmed and no X in a block by $`h(R) + w_H`$ | The bits of $`b`$, and all of $`r_A`$ (the purse R paid her is refunded of the hub's reserve) | The pool less the bits of $`b`$, and $`r_H`$ less the links' costs, her purse among them |
| `respond_timeout` | X confirmed and no C by $`h(X) + w_X`$ | The bits of $`b'`$, and $`r_A`$ in all ($`r_A`$ less the purse at this payout, the purse having been paid at R) | The pool less the bits of $`b'`$, and $`r_H`$ plus the purse less the links' costs |
| `contest_timeout` | C confirmed and no A by $`h(C) + w_A`$ | The bits of $`b`$, and $`r_A + r_H`$ less the links' costs | The pool less the bits of $`b`$ |
| `success` | A confirmed and no H by $`h(A) + \Delta_2`$ | As `respond_timeout`. | As `respond_timeout`, less the costs of A. |
| `wrongly_challenged_k` | H confirmed and the answer confirmed by $`h(H) + \Delta_1`$ | As `success`: the holder's challenge of a valid proof costs her nothing but fees. | As `success`, less the costs of H. |
| `failure` | H confirmed and no answer by $`h(H) + \Delta_1`$ | As `contest_timeout`. | As `contest_timeout`. |

Cases that follow from the table:

- A hub that never responds, or whose response is not in a block by $`h(R) + w_H - 1`$, pays $`b`$ to the holder. It keeps its reserve less the links' costs, because it only stayed silent (`RETURNING`, graph id 8, which every graph built here has). A claim owed whole is answered by silence: the hub owes $`b`$ anyway.
- A response the holder accepts, or does not contest in time, pays $`b'`$.
- A hub that responds and fails to assert, or to answer a challenge, pays $`b`$ and its reserve to the holder.
- A hub whose assertion verifies pays $`b'`$ after $`\Delta_2`$, or after an answered challenge.
- A claim whose slot the hub reclaimed is owed nothing and the hub responds $`b' = 0`$, which it can prove. The reference holder has no publication to check that response against, so it contests at its deadline; `success` then pays her only her reserve back, and the reference holder leaves that terminal to the hub.
- A contract no request spends is ended by the default close at `close_height` ([08-opening.md](08-opening.md)), which pays each party what it put in and is outside this chapter.

## Evidence

**Reference:** `crates/licash/src/recovery.rs` (`Evidence`, `evidence_to_bytes`, `evidence_from_bytes`, `cite`, `by_signature`, `signed_by`, `spent_by`, `voids_note`, `void`, `MAX_EVIDENCE`), `crates/licash/src/inquiry.rs`, `crates/licash-hub/src/evidence.rs` (`Hub::found`, `Hub::inquire`, `against_timed`, `against_signature`), `crates/licash-hub/src/claims.rs` (`second_claims`, `claims_of`), `crates/licash-hub/src/txlocks.rs` (`against_tx`), `crates/licash-hub/src/citable.rs`, `crates/licash-api/src/lib.rs` (`Evidenced`), `apps/contracts/src/hub/dispute.rs` (`select`, `cited`, `idle`)

Evidence is what the hub holds against a claim: a fact that a note of the claim was already given up, or that a lock's outputs are not owed, which the hub can show with a signature, a secret or a block. The hub produces it from what it saw: the owner-signed spends that retired notes and locks ([05-payments.md](05-payments.md), [06-locks.md](06-locks.md)), the hold signatures of other claims of the same notes, the secrets of locks, and the transactions of transaction locks it watched on Bitcoin. A claim with no evidence against it is owed its amount (less what its own rules leave out, see [What is owed](#what-is-owed)). Evidence only lowers what a claim is owed, and it is never taken on the hub's word: the holder and the hub's statement verify every piece themselves.

Each piece is of one kind. A list of evidence is what a response is judged against, what the hub shows the holder after it responds, and what the statement reads as its input ([11-statement.md](11-statement.md)). The kinds, with the first graph id ([07-contract.md](07-contract.md)) whose contracts read each:

| Tag | Kind | What it shows | Read from graph id |
| --- | --- | --- | --- |
| `0` | Spend | An owner-signed spend, whole, with its unlock if it was granted. | every graph |
| `1` | Second claim | A hold key's signature of another claim of the same note. | every graph |
| `2` | Pay preimage | The secret that pays a timed lock, which voids the lock's Refund items. | every graph |
| `3` | Expired | A lock's expiry. It voids nothing and makes every judgment that reads it an error. | every graph |
| `4` | Signed | A spend by the signatures of the inputs relied on, with the grant's head and unlock if it was granted. | every graph (no code gates it; the hub cites spends so, [What a hub cites in a response](#what-a-hub-cites-in-a-response)) |
| `5` | Conflict | A transaction that conflicts with a transaction lock's transaction, buried in its window. | 20 |
| `6` | Pay signature | The signature that pays a signature lock, which voids the lock's Refund items. | 22 |

### The list

A list of evidence is:

| Field | Size | Value |
| --- | --- | --- |
| `count` | 4 | `u32`, at most 128 (`MAX_EVIDENCE`, twice the 64 items of a claim: one piece per item it voids and one per source). |
| `entries` | variable | `count` entries, each its kind's tag byte followed by its fields below. |

A reader MUST refuse a count above 128, a tag that is not in the table (including tag `5` under a graph id below 20 and tag `6` under one below 22), a truncated entry, a blob longer than 64,000 bytes (`MAX_PUBLICATION_BYTES`), trailing bytes, and bytes that do not equal the re-encoding of what was read (the encoding is canonical: a flag byte other than `0` or `1`, or a field out of its place, is refused). An empty list is `00 00 00 00`. Reading a list checks its structure and its signatures where a kind says so below; whether a piece shows anything is decided in [What is owed](#what-is-owed).

The order of a list matters: the pieces are checked in order, and each must void something no earlier piece voided (see [Voiding](#voiding)), so a list in which a later piece adds nothing is an error, while the same pieces in another order may not be.

Some fields are shared:

| Name | Bytes |
| --- | --- |
| note | 64 bytes, $`P \mathbin{\Vert} Q`$: the owner key then the hold key, each an x-only key, both valid ([02-notes.md](02-notes.md)). |
| unlock | 32 bytes: a nonzero scalar, the secret of a grant's unlock key ([05-payments.md](05-payments.md)). |
| grant head | 65 bytes, the grant's head ([05-payments.md](05-payments.md#the-head-and-its-commitment)). Reading does not check that its key is a point; judging compares it to $`tG`$. |
| hold context | 104 bytes, the context of a claim's hold signatures ([09-claim.md](09-claim.md#the-context)). |
| tx reference | 68 bytes, the block and id of a transaction ([11-statement.md](11-statement.md#transaction-inclusion-and-conflict)). |
| inclusion | The Merkle proof of a transaction in a block, with the block's coinbase ([11-statement.md](11-statement.md#inclusion) has its bytes and what verifying one checks). A list reader refuses a count of siblings above the 32-byte entries that remain, either path, and an inclusion verifies only with fewer than 32 siblings. |

### Spend (tag 0)

An owner-signed spend, in full. It voids the notes it consumes, and the outputs of another source of the claim that share an input with it.

| Field | Size | Value |
| --- | --- | --- |
| `tag` | 1 | `0x00` |
| `signed` | 4 + n | $`\mathrm{blob}(\text{signed proposal})`$: a proposal with its authorization and its owners' signatures, as [05-payments.md](05-payments.md) writes it. |
| `unlock flag` | 1 | `0x00` (none) or `0x01`. |
| `unlock` | 32 | Only if the flag is `0x01`. |

Reading a list refuses a spend whose signed proposal does not decode and verify under the contract's keyset (every owner signature, [05-payments.md](05-payments.md)), and one with more outputs in a branch than the graph reads: 16 below graph id 20, 64 from it (`LEGACY_MAX_OUTPUTS`, `MAX_OUTPUTS`).

Judging it requires: the proposal's keyset is the contract's; the spend is plainly authorized and has no unlock, or is granted and has an unlock whose key $`tG`$ is the grant's unlock key and whose grant names the contract's keyset. A granted spend cited without its unlock, and a plain one cited with it, are errors. The spend consumes every input of the proposal.

### Signed (tag 4)

A spend cited by the signatures of the inputs the citation relies on, with no more of the spend read than its id and those inputs. Whoever signed a spend of a note gave the note up, whatever else the spend took and made, so this costs what the claim names and not what the spend holds.

| Field | Size | Value |
| --- | --- | --- |
| `tag` | 1 | `0x04` |
| `body` | 4 + n | $`\mathrm{blob}(\mathit{body})`$: the proposal's commitment bytes ([05-payments.md](05-payments.md)). |
| `count` | 4 | `u32`, the number of signers, at most 64 (`MAX_INPUTS`). |
| `signers` | 68 each | $`\mathrm{BE32}(\mathit{index}) \mathbin{\Vert} \mathit{signature}\ (64)`$: the input's position in the body and its owner's signature. |
| `grant flag` | 1 | `0x00` (plain) or `0x01` (granted). |
| `grant head` | 65 | Only if the flag is `0x01`. |
| `unlock` | 32 | Only if the flag is `0x01`. |

Reading a list refuses a body longer than 5,585 bytes below graph id 20 and 9,525 from it (`LEGACY_MAX_BODY_BYTES`, `MAX_BODY_BYTES`: the largest body a lock of 64 inputs, two branches of 16 or 64 outputs of 41 bytes and a fee each, and the largest lock terms can have). Nothing else of it is checked there, signatures included.

Judging it requires, in this order:

1. The spend's id is $`\mathrm{TH}(\texttt{"licash/source-proposal/v3"}, \mathit{body})`$.
2. If granted: the unlock is a nonzero scalar $`t`$ with $`tG`$ equal to the head's unlock key (byte for byte). The digest the owners signed is $`\mathrm{TH}(\texttt{"licash/authorize-grant/v3"}, \mathit{id} \mathbin{\Vert} \mathrm{TH}(\texttt{"licash/grant-commitment/v3"}, \mathit{head}))`$ with `head` its 65 bytes. If plain it is $`\mathrm{TH}(\texttt{"licash/authorize-plain/v2"}, \mathit{id})`$.
3. There is at least one signer, and the indexes strictly increase.
4. For each signer, in order: the body is no longer than the graph's body limit above; it is at least 79 bytes and starts with the proposal tag `LICASH-SP\x03` and the contract's keyset; its input count (4 bytes after the 33-byte ephemeral key, at offset 75) is from 1 to 64; the index is below the count; the 64-byte note at offset $`79 + 64 \times \mathit{index}`$ is two valid x-only keys and is its input; and the signature verifies under that input's owner key $`P`$ on the digest of step 2.

The spend consumes exactly the inputs at the signers' indexes, not the other inputs of the body. A granted spend, plain or signed, cannot be cited as a plain one: the owners signed the grant's head.

### Second claim (tag 1)

A hold key's signature of a claim other than the one judged, on one of the judged claim's notes.

| Field | Size | Value |
| --- | --- | --- |
| `tag` | 1 | `0x01` |
| `context` | 104 | The hold context of the other claim. |
| `note` | 64 | The note signed for. |
| `signature` | 64 | A signature under the note's hold key $`Q`$ on $`\mathrm{TH}(\texttt{"licash/hold-note-authorization/v2"}, \mathit{context} \mathbin{\Vert} \mathit{note})`$. |

Total 233 bytes. Judging it requires, in this order: the context is not the judged claim's own context; if its Base digest and its deposit are both the judged claim's (a claim of the same contract) the graph id is below 12, else the piece is an error; the signature verifies. The signature binds the note, so one hold key that appears in two notes does not void both.

### Pay preimage (tag 2)

The secret that pays a timed lock of the claim. It voids that lock's Refund items.

| Field | Size | Value |
| --- | --- | --- |
| `tag` | 1 | `0x02` |
| `source` | 32 | The lock's id: the proposal id of its source in the claim. |
| `secret` | 32 | The preimage of a hash lock, or the scalar of a point lock. |

Total 65 bytes. Judging it requires, in this order: the source is a source of the claim; it is not a transaction lock (an error); it has timed terms, that is, it is an admitted or own-inputs hash or point lock (a Plain source is an error); and the secret pays it. A hash lock is paid by $`\mathrm{SHA256}(\mathit{secret})`$ equal to its hash, and a point lock by a nonzero scalar $`t`$ with $`tG`$ equal to its point (a claim may name a point lock from graph id 21 only, see the table at the end). A secret that does not pay is an error.

### Pay signature (tag 6)

The signature that pays a signature lock of the claim ([06-locks.md](06-locks.md#signature-terms)). It voids that lock's Refund items, as a Pay preimage does a hash or point lock's. Graph id 22 and above.

| Field | Size | Value |
| --- | --- | --- |
| `tag` | 1 | `0x06` |
| `source` | 32 | The lock's id: the proposal id of its source in the claim. |
| `signature` | 64 | The BIP340 signature $`R_x \mathbin{\Vert} s`$ that pays the lock's terms for this id. |

Total 97 bytes. Judging it requires, in this order: the graph id is 22 or above; the source is a source of the claim with signature terms (an admitted or own-inputs signature lock: any other source is an error); and the signature pays the terms for the source's id: a BIP340 signature by the terms' key $`K`$ of $`\mathrm{TH}(\texttt{"licash/signature-lock-accept/v1"}, \mathit{source}, \mathit{commitment})`$. A signature that does not pay is an error. Reading a list refuses only the structure: the signature is 64 bytes whatever they are. A secret of a hash or point lock is not read as a signature, and a signature pays no other kind.

### Expired (tag 3)

| Field | Size | Value |
| --- | --- | --- |
| `tag` | 1 | `0x03` |
| `source` | 32 | A lock's id. |

Total 33 bytes. It reads, and any list holding it makes [What is owed](#what-is-owed) an error ("expiry voids nothing"): a lock's Pay is owed only with an activation, and what the claim does not advertise the statement cannot see. A hub MUST NOT put it in a response's evidence, and the reference hub never does ([What a hub cites in a response](#what-a-hub-cites-in-a-response)). Asked of one note, it shows nothing (`voids_note` is false).

### Conflict (tag 5)

A transaction lock's Pay is owed by default once its expiry has passed at depth. A conflict shows that a transaction other than the lock's own, buried in the lock's window, spends an input of the lock's transaction, so its Pay is never owed. Graph id 20 and above.

| Field | Size | Value |
| --- | --- | --- |
| `tag` | 1 | `0x05` |
| `source` | 32 | The transaction lock's id. |
| `anchor` | 4 + n | $`\mathrm{blob}(\mathit{checkpoint})`$: the checkpoint the lock's terms name, [11-statement.md](11-statement.md). |
| `unsigned` | 4 + n | $`\mathrm{blob}(\mathit{transaction})`$: the lock's own transaction $`X`$ without witnesses. |
| `reference` | 68 | The tx reference of the conflicting transaction $`Y`$. |
| `inclusion` | variable | The inclusion of $`Y`$. |

Judging it requires: the graph id is 20 or above; the source is a transaction lock of the claim; and the conflict verifies as [11-statement.md](11-statement.md#transaction-inclusion-and-conflict) says for a conflict, against the chain judged on, this piece's own `anchor` and the lock's terms, with the opening's `max_transaction_bytes` (`unsigned` parses as a transaction within it, is not a coinbase and has the lock's txid; $`Y`$ is another transaction than the lock's, in a block of the lock's window buried at the terms' depth, and one of its inputs spends an outpoint that an input of `unsigned` spends). The proof of a conflict is positive only: nothing is learned from a missing one. The piece must also void a Pay item of the source, which is the case only if the claim holds one ([Voiding](#voiding)).

### Voiding

Every piece MUST void at least one item of the claim that no earlier piece of the list voided, or show a Plain source executed (a Spend or Signed that consumes every input of a Plain source of the claim, which values the source's fallbacks), or, from graph id 23, add to what other spends share of a lock of her own notes that fewer than two of them share inputs with (a spend not seen sharing with it before, or an input of it not seen taken by that spend before), which lowers its cap. Only the evidence's own voids count: an item that is already invalid (see [What is owed](#what-is-owed)) is still new to a piece that voids it first. A piece that does neither makes [What is owed](#what-is-owed) an error, so a hub that cites a note twice, or a spend that touches nothing of the claim, cannot prove its response. [What is owed](#what-is-owed) says which items each kind voids.

### What a hub cites in a response

The ledger of the reference hub (`Hub::found`) offers candidates in this order: each owner-signed spend that retired one of the claim's notes or a source's inputs (a lock, a transaction lock, or a released grant with its unlock), each lock another claim showed (of a contract before graph id 24), each early release of a lock, and then for each source in the claim's order: of a transaction lock, the conflict it saw buried in the lock's window on its best chain with the checkpoint the terms name, if it has not paid the Pay (`against_tx`); of a hash or point lock, a Pay preimage if it saw the lock's secret and either paid the lock or has not settled it and cannot refund it yet (never of a lock it did not admit), and an Expired piece if it refunded the lock, or has not settled it and offers no secret (`against_timed`); of a signature lock, a Pay signature if it kept a signature that pays the lock's terms for its id (from a settlement or from an activation in the lock's window) and either paid the lock or has not settled it and cannot refund it yet (never of a lock it did not admit, nor of one it refunded), and an Expired piece if it refunded the lock, or has not settled it and keeps none (`against_signature`); and last each other claim of any of the claim's notes it holds a hold signature of (Second claim pieces, of this contract or another).

It then cites each spend as a Signed piece (`cite`): the hub signs for the inputs of the spend that are items of the claim; for every input if the claim names the spend as a Plain source (a spend of a Plain source MUST be cited by all its inputs, [What is owed](#what-is-owed)); for each other source of the claim that shares an input with the spend, the first such input if none is relied on yet, and from graph id 23, of a lock of her own notes, every input it shares (each lowers the lock's cap); and for input 0 if none is. A hub MAY choose any signers that void what its response relies on.

Then it selects, and only the selection is cited (`select`, `cited`). It cites nothing if the filing is ineligible or owed 0 without evidence. Otherwise it keeps a candidate, in the order offered, when all of these hold for the list of the pieces kept so far plus the candidate: the list encodes and reads back as a statement reads it (`evidence_to_bytes`, `evidence_from_bytes` under the contract's graph id and keyset), else the candidate is left out and said to the operator as evidence the hub cannot cite; [What is owed](#what-is-owed) over the list is not an error; and the items the candidate voids beyond those voided by the pieces kept before it are not all invalid items (a candidate that voids new items and every one of them is invalid is left out, as it saves nothing; one that voids nothing new but executes a Plain source is kept, and so is one that, from graph id 23, adds to what other spends share of a lock of her own notes that fewer than two did before, as `Owed::shared` shows, unless every item of that lock is invalid and what is owed stays the same). So an Expired piece is always left out, because any list holding it is an error, and so is a Pay preimage or a Pay signature that does not pay, a Second claim of a claim of the same contract from graph id 12, and a piece that adds nothing. This is how a hub keeps the rule that it MUST NOT respond with evidence that gives an error.

### What a hub answers to an inquiry

A holder asks a hub what it holds against notes of one keyset with a signed inquiry, at most 256 notes, each signed for under its hold key, valid within 600 seconds of the time it names ([05-payments.md](05-payments.md), `POST /v1/inquire`). The answer is a JSON object `{"evidence": [...]}`: one `hex` string for each note asked, in the order asked, each the bytes of a list of evidence as defined above (`00000000` for a note nothing is held against). The list for a note holds, in this order: each owner-signed spend that retired it (a lock, a transaction lock, or a released grant with its unlock, as Spend pieces), each lock another claim gave it up by, each early release that gave it up (a Signed piece with no grant), and each claim of it on Bitcoin or for a cooperative close (a Second claim piece). An asker MUST refuse an answer whose count differs from the notes asked, and reads every list as for graph id 20 (bodies of 9,525 bytes, 64 outputs a branch, tag `5`). It takes no word of the hub: a list that does not decode makes the whole answer unusable, and a piece counts only if it verifies and it shows the note spent or claimed elsewhere (a Spend or Signed that consumes it, or a Second claim of exactly that note, `voids_note`); a piece that decodes and does not verify is ignored. An answer of nothing for a note shows nothing: it is not shown to be unspent.

## Disclosure

**Reference:** `crates/licash/src/disclosure.rs` (`Disclosures`, `SLOTS`, `BYTES`), `crates/licash/src/recovery.rs` (`disclosures`, `disclosed_in_time`, `DISCLOSE_BY_FROM`), `crates/licash-hp/src/lib.rs` (`verdict`, `disclosed_in_time`)

A granted spend seals the payee's notes under an unlock that only the payer's hub could release, and a timed lock's Refund is voided by a secret (of a signature lock, a signature) the payee may not have. A hub that cites either to lower a claim MUST publish the secret on Bitcoin with its response, so that the party it was withheld from can use it. Which secrets are due depends on the evidence alone:

| Evidence | Its secret | Its source id |
| --- | --- | --- |
| Spend with an unlock | The unlock (32 bytes). | The spend's proposal id. |
| Signed with a grant | The unlock (32 bytes). | $`\mathrm{TH}(\texttt{"licash/source-proposal/v3"}, \mathit{body})`$. |
| Pay preimage | The secret (32 bytes). | The `source` field. |
| Pay signature | The signature (64 bytes, two slots). | The `source` field. |
| Second claim, Expired, Conflict, and a plain Spend or Signed | None. | |

There is one secret for each source: a secret of 32 bytes takes one 32-byte slot and a signature of 64 bytes takes two adjacent slots. The secrets are collected over the whole list, and the pieces that cite one source with the same secret share its slots. Two different secrets for one source are an error, so that none is cited and kept unpublished.

### The bytes

The disclosure is the secrets sorted by source id (the 32 bytes compared as unsigned big-endian numbers, smallest first), each in its slots, with no count and no separator. A signature is written in its two slots as its two halves in order: the first slot holds its first 32 bytes $`R_x`$, the second its last 32 bytes $`s`$, so that the 64 bytes of the signature are contiguous in the disclosure and begin at a slot's boundary. Its used slots are the first $`\mathit{used}`$, $`\mathit{used}`$ being the number of sources that have a preimage or a scalar, plus twice the number that have a signature: at most 128, as the slots are. The secrets are raw bytes, never decoded as scalars: a preimage can be zero or above $`n`$. A list that needs more than 128 slots is an error, so that none is cited.

| Format | Bytes | Meaning |
| --- | --- | --- |
| Lean (graph id 10 and above) | $`32 \times \mathit{used}`$ | Only the used slots, $`\mathit{used}`$ from 0 to 128. |
| Before graph id 10 (read-only history) | 4,096 | 128 slots of 32 bytes (`SLOTS` is 128, one for each piece of evidence at most), the used ones first and the rest 32 zero bytes each. |

A reader of the padded form refuses any other length. The padded form belongs to graphs below 10, under which no contract is opened (see [What is owed](#what-is-owed)); a new implementation reads the lean form.

### The rule that ties it to the evidence

The disclosure is due when the secrets are due. If the computation of [What is owed](#what-is-owed) returns no used slot (its disclosures equal the empty set: all slots zero and $`\mathit{used} = 0`$), nothing is required of the response's disclosure and whatever it carries is ignored. Otherwise the response's disclosure bytes MUST equal the encoding above exactly: the same secrets, in the same order, no more and no fewer, with nothing before or after. A secret of zero counts: its slot is 32 zero bytes and is used. Missing, short, long or different bytes are the response not disclosing what its evidence uses.

From graph id 17 the disclosure counts only if its block is at most $`k`$ blocks above the response's, $`k`$ being the contract's publication window ([07-contract.md](07-contract.md)). One in a later block counts as no disclosure, so that whoever waits on a secret knows $`k`$ blocks after the response whether it is on Bitcoin. Below graph id 17 any later block counts.

A disclosure is on Bitcoin for anyone to read, so a signature that it carries is public from then on: that is the price a payee pays for taking a payment at a hub that may need to show it in a dispute, and the way a payer holds the receipt of a payment whose refund it claimed on Bitcoin. **Reference default:** a holder wallet that reads a disclosure, before it asks the hub for evidence, looks in it for the receipt of each lock it holds an order of ([06-locks.md](06-locks.md#signed-receipts)) and keeps what it finds, so that its receipt needs neither the hub's evidence nor the hub: for a signature lock, each 64 bytes that begin at a slot (a slot and the one after it) and pay the lock's terms for its id, and for an invoice's point lock, each slot that is the scalar that completes the invoice. A disclosure of the wrong length is read as nothing.

When it must be published, and what a holder does when it is not, are in the section [Deadlines](#deadlines) of this chapter; the block a disclosure is read in is [11-statement.md](11-statement.md)'s.

## What is owed

**Reference:** `crates/licash/src/recovery.rs` (`owed`, `owed_flagged`, `judged`, `decoded`, `eligible`, `tx_anchored`, `invalid_items`, `item_valid`, `void`, `caps`, `live`, `tx_lock_owes`, `Format`, `Owed`), `crates/licash-hp/src/lib.rs` (`decide_with`, `verdict`, `bears_out`)

This is the function every party computes to get the same number: given a contract's Base, the holder's request, the claim as filed on Bitcoin, the hub's evidence and what Bitcoin shows, how many satoshis the holder is owed. The holder computes it to decide whether to contest a response, the hub to choose its response, and the hub's statement ([11-statement.md](11-statement.md)) computes it again inside the proof.

### Inputs

| Input | Meaning |
| --- | --- |
| Base | The contract's terms ([07-contract.md](07-contract.md)): its digest, graph id, keyset, deposit outpoint, cap, the limits `max_authorizations` (the most notes a claim holds the hold key of) and `max_transaction_bytes`, the checkpoint and the header budget, the funded root and the units funded. |
| Request | The amount $`b`$ (a `u32`, satoshis) and the claim digest $`E`$ her one-time signatures sign. |
| `filed` | The bytes of her filing, [09-claim.md](09-claim.md): the publication of the claim with its public witness. |
| Evidence | A list of evidence, as above, read under the Base's graph id and keyset. |
| Chain | The headers from the Base's checkpoint through the block of her publication, [11-statement.md](11-statement.md). Its tip height is the height judged, written $`\mathit{judged}`$. Its first block is the checkpoint, whose commitment MUST equal the Base's. |
| Flags | Optional, lean format only: a 64-bit mask of items the hub says are invalid. |

The output is `Owed`: the amount (a `u32`, satoshis), the mask of items the evidence voided, the mask of invalid items, the disclosures ([Disclosure](#disclosure)) and, of an ineligible filing, a reason (text, not part of the protocol).

### The format of a filing

The graph id selects the codec and the judgment: a function of the Base alone.

| Graph id | Format | Filing and publication |
| --- | --- | --- |
| below 9 | Legacy (read-only history) | Full notes and full records, every check made on reading. |
| 9 | Compact (read-only history) | Compact encodings, every check made on reading. |
| 10 to 19 | Lean | As compact. Invalid items are worth nothing and do not void the claim. |
| 20 and above | Tx | As lean, with transaction locks and their records and witnesses. |

Licash builds contracts of graph id 16 and above only (`supported`, [07-contract.md](07-contract.md)); `owed` itself does not refuse a lower id and still implements the rules below 16, which are kept here as read-only history for a Base of those ids and marked so in the table at the end. In the Legacy and Compact formats reading a filing verifies every hold signature and every settled note's issuance, and a failure makes the filing undecodable (the claim is ineligible). In the Lean and Tx formats reading skips both, and [step 6](#the-computation) decides which items are valid.

### The computation

1. **Flags.** If flags are given and any is set while the format is not Lean or Tx, the result is an error.
2. **Chain.** If the chain's checkpoint commitment is not the Base's, the result is an error.
3. **Decode.** Read `filed` as the format's filing ([09-claim.md](09-claim.md): its magic, layout, limits and canonical encoding) under the Base's keyset and limit `max_authorizations`. A filing that does not decode, or that is not canonical (its re-encoding differs), is ineligible. Under the Lean and Tx formats the hold signatures and the settled notes' issuance proofs are not verified here; the set of hold records is still checked against the claim's authorizations, and the issued notes that a lock of her own notes shows for its inputs are still verified.
4. **Eligibility.** In this order, any failure making the filing ineligible:
   1. The publication is for this contract and request: its context's Base digest, deposit and cap are the Base's, its keyset id is the Base's keyset id, the request's amount is its amount, and the request's claim digest is its claim digest.
   2. No source of the claim is a point lock while the graph id is below 21, nor a signature lock while it is below 22.
   3. Every source's witness authenticates it. Of a certified source (certificate verifies under the keyset's issuer key, [06-locks.md](06-locks.md)): with a certified witness, the proposal names the keyset, every owner signature verifies on the plain digest, and the certificate's metadata (keyset, source id, inputs, terms) is the proposal's; with a signed witness, which shows no input notes, the metadata is the signed proposal's. Of a plain source or a lock of her own notes, with a signed witness only: the signed proposal verifies under the keyset; its lock, if any, has hash, point or signature terms (a transaction lock's terms fail) that equal the source's own terms, a plain source's body having no lock; its inputs sorted are the source's inputs; and a lock of her own notes shows the issued note of each input, in body order, where a plain source shows none. Any other pairing of source and witness fails.
   4. If the witness lists funded outputs: their root is the Base's funded root, and their amounts sum to the units funded (in satoshis). Each Funded item's index names one of them and the item opens its commitment.
   5. Each Pending item opens the output it names: the source body's output at its index for a Pay item, the lock's refund output at its index for a Refund item (a Refund of a source with no lock is a failure), under the item's amount and blinding.
   6. Each advertised activation is verified as [11-statement.md](11-statement.md#activation) says, with the anchor the filing carries beside it and the lock's terms, under the opening's `max_transaction_bytes`: the anchor is a block of the chain, the lock's terms name that checkpoint, the lock's expiry is above the anchor, the activation is in a block after the anchor and before the lock's expiry, buried at the terms' depth by the chain, its output holds the activation record of a secret, and that secret pays the lock (of a signature lock, its output holds the activation record of a signature, which pays the lock's terms for the source's id); its inclusion verifies ([06-locks.md](06-locks.md)). A lock advertising an activation with no anchor is a failure.
   7. Each transaction lock has its witness: the anchor is the lock's checkpoint, a block of the chain, at or below the lock's start (same network profile, the terms' commitment is the anchor's commitment). If the claim advertises that the transaction was included, the inclusion verifies in the lock's window and at its depth, and its txid is the lock's. If it advertises a conflict, a conflict as in [Conflict](#conflict-tag-5) verifies against this anchor. A lock with neither advertisement is no failure.
5. **Ineligible.** If the filing is ineligible: with a non-empty evidence list the result is an error, otherwise the result is owed 0 with no mask, no invalid items, no disclosures and a reason.
6. **Invalid items** (Lean and Tx). An item $`i`$ is valid when its hold key's record signs the claim for its note (the digest of [Second claim](#second-claim-tag-1) with the claim's own context) and, if it is Settled, its note's issuance verifies under the keyset ([03-note-proofs.md](03-note-proofs.md)). From graph id 24, a Pending item of a lock of her own notes (an own-inputs source) is valid only if, besides, the hold key's record of each of the lock's inputs signs the claim for that input. Without flags, the invalid items are all those that are not valid. With flags, a flag beyond the claim's items is an error, and a flagged item that is valid is an error; the invalid items are exactly the flagged ones (an invalid item the hub does not flag stays worth its amount, which only raises the claim's owed). Under other formats there are none.
7. **Voiding.** Run the voiding of [Voiding rules](#voiding-rules) over the evidence, giving the mask of voided items, the set of executed sources and, from graph id 23, for each lock of her own notes, the other spends that share its inputs and which inputs each takes (`Owed::shared`).
8. **Caps.** For each source that no certificate of the hub vouches for (a Plain source or a lock of her own notes), and each branch of its body (Pay, and Refund if the body has a lock), the most its outputs may give back, in msat:
   - A Plain source: the sum of the amounts of the claim's Settled items that are its inputs and not invalid (voided or not), less the branch's fee.
   - A lock of her own notes: the sum of the amounts of the input notes its witness shows, less the branch's fee. From graph id 23, if exactly one other spend shares inputs with it (step 7), only the notes of the inputs the evidence does not show that spend taking count, each distinct note once.
   - The result floors at 0. A certified source has no cap.
9. **Live.** Let `gone` be the voided and invalid items together. Sum, in msat, the amount of every item not in `gone` that is counted by the table below. Items of a capped source branch (Pending items of a source with a cap, by source and branch) are added up for that branch and each sum is limited to the branch's cap before it joins the total; every other item joins at its amount. Floor the total to whole satoshis (divide by 1,000, dropping the rest), and take the smaller of that and the claim's amount.

   | Item | Counted when |
   | --- | --- |
   | Settled or Funded | Always. |
   | Pending, source of no timed terms (a Plain source) | The source is in the executed set. |
   | Pending Pay, a hash, point or signature lock | The claim advertises an activation of the source (only a certified source can, so the Pay of a lock of her own notes is never counted). |
   | Pending Refund, a hash, point or signature lock | $`\mathit{expiry} + \mathit{depth}`$ does not overflow and $`\mathit{judged}`$ is at least that. |
   | Pending, a transaction lock | `tx_lock_owes` is this item's branch: the lock's advertised fact owes its branch (inclusion owes Pay, a conflict owes Refund); with no fact, $`\mathit{judged}`$ at least $`\mathit{expiry} + \mathit{depth}`$ (without overflow) owes Pay; Refund is never owed by expiry alone. |

10. **Disclosures.** Collect the secrets of the evidence as in [Disclosure](#disclosure) (a signature is two slots); an error if two differ for one source, or if they need more than 128 slots.
11. **Result.** The owed amount, the mask, the invalid mask, the disclosures and no reason.

The result never exceeds the claim's amount, which step 4.1 makes the request's amount $`b`$ and which the claim's own rules keep at most the Base's cap ([09-claim.md](09-claim.md)).

### Errors and zero

What makes the result an error and what makes it zero is the line between the hub's fault and the holder's:

| Condition | Result |
| --- | --- |
| The filing does not decode, is for another opening or request, or fails any check of step 4 (under Legacy and Compact, an invalid hold signature or settled note too), and the evidence is empty | Owed 0 |
| The same, and the evidence is not empty | Error: evidence against a claim that is ineligible |
| Flags on a format that does not flag, a flag beyond the items, a flagged item that is valid | Error |
| The chain does not start at the Base's checkpoint | Error |
| A piece that does not verify under its kind's checks above, that voids no new item and shows no Plain source executed, or that is an Expired | Error |
| A Plain source executed by a spend that consumes only part of its inputs | Error |
| Two different secrets for one source | Error |
| An invalid item (Lean and Tx) | Worth nothing, the rest owed |
| An item voided | Worth nothing, the rest owed |

An error means the hub could not prove the response it chose from these inputs: it MUST NOT respond with evidence that gives an error. A piece the hub cannot make verify lowers nothing. A block of the chain that the statement was not shown, and is asked for, is not a failure of the claim: the hub cannot prove with that input and the claim is not owed 0 for it ([11-statement.md](11-statement.md)); the statement checks this before it reads the result of the computation, whether that is an amount or an error.

The statement (`decide_with`), not the computation above, has one more case: if the exit shows a second one-time signature of hers on another $`E`$ (graph id 16 and above, [11-statement.md](11-statement.md)), the claim is not judged and is owed 0 with no filing read. It holds only with no evidence and no flags, and the two signatures must verify under her request's one-time key on $`E`$ and sign two different values; otherwise the input is refused.

### Voiding rules

The mask has bit $`i`$ for item $`i`$ (items are at most 64). Each piece, in list order, sets bits, then an error follows if it set none that were not already set and showed no Plain source executed. Let a source be *immune* for a branch when the branch is Pay and either the source is a certified (admitted) source the claim advertises an activation of, or the source is a transaction lock.

| Piece | Voids |
| --- | --- |
| Spend or Signed | Let `spent` be the notes the piece consumes and $`\mathit{id}`$ its spend's id. If $`\mathit{id}`$ is a Plain source of the claim, the spend MUST consume every input of that source (else an error) and shows it executed. The spend's id enters the executed set. Each item whose note is in `spent` is voided. Each Pending item of a source other than $`\mathit{id}`$, that is not immune, and whose source has an input in `spent`, is voided; from graph id 23, of a lock of her own notes, the spend and the inputs of the lock in `spent` are recorded instead, and its Pending items are voided only once two distinct spends other than $`\mathit{id}`$ share its inputs (one lowers its cap, step 8). The result does not depend on the order of the pieces. |
| Second claim | Each Pending item of a lock of her own notes (an own-inputs source) whose inputs hold the piece's note, and each item whose note is the piece's note. |
| Pay preimage | Each Pending item of that source on the Refund branch. |
| Pay signature | Each Pending item of that source on the Refund branch. |
| Expired | An error. |
| Conflict | Each Pending item of that source on the Pay branch. |

The immunity is only against other spends sharing an input. A spend that consumes an item's note itself voids it, even a Pay of an activated lock.

### Is a response borne out

A response says $`b'`$, and the hub's disclosure and evidence are what it relied on. A holder who has the hub's evidence and the disclosure decides whether to leave the response uncontested, with the statement's own test (`bears_out`, `verdict`):

1. If $`b'`$ is not 0 and is at least the request's amount, the response concedes the claim: it is not borne out, the statement proves nothing of it, and a contest wins.
2. Build the chain of headers from the Base's checkpoint through the block of her publication, as [11-statement.md](11-statement.md) requires (at most the Base's header budget, each header valid). If it does not build, the response is not borne out.
3. Compute the owed amount of this section with no flags (the best the hub can prove flags every invalid item, which gives this same amount). If the computation is an error, the response is not borne out.
4. If the disclosures it returns are not empty (not equal to the empty set, so a lone zero secret counts), the disclosure counted (the bytes the exit shows, or none from graph id 17 if its block is past the window) MUST equal their encoding in the format's form exactly (lean from graph id 10, padded below), else the response is not borne out.
5. The response is borne out if and only if the owed amount is at most $`b'`$.

The hub's statement holds on the same conditions, with the flags it was given in place of step 3's.

### Where the rules change

A graph id selects, by $`\ge`$ on each row, what changes. The rows are cumulative. Rows for graph ids below 16 are read-only history: the code implements them, and no contract is opened under them.

| Graph id | What changes in the computation |
| --- | --- |
| 9 | The filing and publication are written compact. No change to what is owed. |
| 10 | Lean: hold signatures and settled notes are verified only for flagged items, and an invalid item is worth nothing instead of making the claim ineligible. The disclosure is written lean. |
| 11 | The statement reads the header chain from a receipt of the hub's chain. No change to what is owed. |
| 12 | A claim of the same contract (a Second claim with the judged claim's Base digest and deposit) is an error, where below it the piece voids the note it names. |
| 13 | Notes of format v3. No change to the computation. |
| 14 | The hub cites a spend as Signed and anyone verifies a grant. No rule is selected: kind 4 is read at every graph id. |
| 15 | The claim and disclosure ride in a leaf script's envelope. No change to what is owed. |
| 16 | A second one-time signature on $`E`$ owes 0. The first graph id Licash builds and reads. |
| 17 | A disclosure counts only within $`k`$ blocks above its response. |
| 18 | Slim contract: no reserve of the holder and no default close. No change to what is owed. |
| 20 | A spend reads 64 outputs a branch and bodies of 9,525 bytes, not 16 and 5,585. Transaction locks: a filing carries their records and witnesses (and a source of an own point lock is read), a claim advertises facts of them, Conflict evidence is read, and their Pay is immune to a shared input. |
| 21 | Point locks: a claim may name one, a Pay preimage may be a scalar of a point lock's point. Below it a claim naming one is ineligible. |
| 22 | Signature locks: a claim may name one (an admitted source with a `LICASH-SRC\x06` certificate, or an own-inputs source of kind `0x04`), an activation record of one is of a signature, the Pay signature piece (tag 6) is read, and a signature is disclosed in two slots. Below it a claim naming one is ineligible and tag 6 is refused when a list is read. |
| 23 | A lock of her own notes that one other spend shares inputs with is not voided by it: its branches give back at most the notes of the inputs that spend did not take, less the fee; a second such spend voids it as below. A piece counts if it adds to what spends share of such a lock. The hub cites every input a spend shares with such a lock. The statement reads an exit's transactions only with minimal CompactSizes. |
| 24 | An item of a lock of her own notes is valid only if the hold key of each of the lock's inputs signed the claim. No lock is kept from a claim as evidence against another: every input a claim is owed for leaves a hold signature. |

## What the holder checks of a response

**Reference:** `crates/licash-hp/src/lib.rs` (`bears_out`, `verdict`, `disclosed_in_time`), `apps/contracts/src/holder/recovery.rs` (`Run::answered`, `Run::check_response`)

A holder MUST NOT leave a response uncontested unless this procedure succeeds. It is the statement's own test of a response (`verdict`), so that a response which passes it is a response the hub could prove, and no proof of the hub can make her lose by leaving it alone. She runs it when X is in a block, and again each block until her contest is due.

1. Read $`b`$ and $`E`$ from R (the amounts as the payout counts the signed words) and $`b'`$ from X.
2. If $`b' \ne 0`$ and $`b' \ge b`$, the response concedes: no proof of the statement exists for it, and she contests, and her contest wins her $`b`$ and the hub's reserve at `contest_timeout`, where a response left alone would pay her the bits of $`b'`$ alone. A response of 0 is not a concession.
3. Ask the hub for the evidence its response was decided on at the evidence route ([Asking the hub off chain](#asking-the-hub-off-chain)). An empty answer is no evidence. A failure to obtain it (refused, unreachable, an unreadable answer) is not a verdict: she tries again until she must decide, and contests if she cannot tell in time.
4. Take the headers of Bitcoin from the Base's checkpoint, at its height plus one, through the block of P, at most `max_headers` of them. Verify them as the Licash header chain ([11-statement.md](11-statement.md)).
5. Find the disclosure: the first spend of X's output 2, if any, in a block of height at most $`h(X) + k`$ from graph id 17 (a spend in a later block is no disclosure), and read the bytes its envelope carries.
6. Compute what her filing is owed under $`(b, E)`$, against the evidence, on that chain (the section "What is owed").
7. If the computation needs disclosures and the disclosure found is not exactly their encoding, the response did not disclose what its evidence uses: contest. If it is missing, she MAY wait while the disclosure can still count and the window allows, and contests when she can no longer wait.
8. If the amount owed is above $`b'`$, the response is not borne out: contest. Otherwise the response is borne out and she leaves it alone.

**Reference default:** she waits for a missing disclosure while $`\mathit{tip} + 1 < h(X) + w_X - 1 - \mathit{deadline\_margin}`$ and, from graph id 17, $`\mathit{tip} < h(X) + k`$. A refusal for any other reason (the headers do not verify, the evidence does not decode or prove) is a contest.

## Fees

**Reference:** `crates/licash-contract/src/reserve.rs`, `crates/licash-contract/src/dispute.rs` (`link_child`, `add_fee`, `sweep_owned`, `seal`), `apps/contracts/src/holder/recovery.rs` (`FEE_WAIT_MARGIN`, `TIMEOUT_FEE_MARGIN`, `Short`, `fee_inputs`, `challenge_reserve`, `Run::build_p`, `Run::terminal_fee`), `apps/contracts/src/hub/dispute.rs` (`with_fee`, `with_fee_by`)

Every presigned link pays a fixed fee and carries an anchor output (output 1) that only its poster's payment key spends, for a fee child (`link_child`: a transaction that spends the anchor and the poster's coins and brings the link and the child to a rate, one sat per virtual byte at least). A one-input terminal is posted with an exact fee coin of a party appended as its second input (`add_fee`, presigned `SIGHASH_ALL | ANYONECANPAY` so that any coin may be added). The hub's disclosure and reclaim are signed again over every input and output with its fee coin, so that no other party can add an input.

| Transaction | Who pays | From |
| --- | --- | --- |
| R | The contract: its presigned fee, with the anchor's child | F's output 0 |
| $`C_m`$ (commitment), P | The holder | Her purse (R's output 3), and her coins; from graph id 18 her coins alone |
| X (response), D (disclosure), reclaim | The hub | Its anchor and its coins |
| C (contest), H (challenge) | The holder | The anchor's fee child and her coins |
| A (assert), the answer | The hub | Its anchor and its coins |
| A terminal | Whoever posts it | A fee coin of its own |

What a party that cannot pay for its step loses is the step's deadline:

- The hub that cannot pay for X loses to `request_timeout` (she receives $`b`$). One that cannot pay for A or the answer loses to `contest_timeout` or `failure` (she receives $`b`$ and its reserve). One that cannot pay for D has no disclosure: the holder contests and the hub must prove.
- A holder who cannot pay for P in time loses her claim (the hub reclaims the slot and she is owed nothing). One who cannot pay for C accepts the response: `respond_timeout` pays $`b'`$. One who cannot pay for H accepts the assertion: `success` pays $`b'`$.
- A terminal that nobody pays for is not posted, and its outputs stay unspent in the contract until somebody does; either party can post it. When the hub reclaimed her slot, the reference holder does not post `success` and leaves it to the hub.

**Reference measurements** (virtual bytes): R weighs 2,160 vB; a terminal with its fee coin weighs 324 vB plus 43 vB per payout output, up to 668 vB with 8 outputs; $`C_m`$ and P together weigh $`680 + 102 \times \mathit{notes}`$ vB under a leaf carrier; a challenge about 21,000 vB. The holder makes the fee coin that P creates for her terminals worth, at her rate, twice (`TIMEOUT_FEE_MARGIN`, 2) the vsize of the largest of her five terminals (`request_timeout`, `respond_timeout`, `contest_timeout`, `failure`, `success`) with a fee coin appended, at least 330 satoshis and, before graph id 18, at most half of what R and $`C_m`$ hand P (`terminal_fee`, `build_p`); a quote's reserve is held to the same figure by a bound of $`2 \times (324 + 43 \times (\mathit{bits} - \mathit{low\_bits} + 1))`$ vB (`terminal_vsize`). The reserve a quote offers must afford a floor rate on Bitcoin's mainnet for the widest filing ([08-opening.md](08-opening.md)). **Reference default:** the holder holds R back, while her fee payout is under way, until `FEE_WAIT_MARGIN` (6) blocks before `request_height`; raises her publication's fee by a quarter of its limit once a quarter of its window has gone, then by a half and by all of it at three quarters; and sets aside a coin worth twice a challenge's fee at her rate, less the 20,000 satoshis it pays itself, so that the challenge can be posted.

## Asking the hub off chain

**Reference:** `apps/contracts/src/lib.rs` (`EVIDENCE`, `PROOF`, `DISPUTE`, `evidence_digest`, `proof_digest`, `dispute_digest`), `apps/contracts/src/hub.rs` (`show_evidence`, `show_proof`, `ask_dispute`, `Refused`), `apps/contracts/src/hub/dispute.rs` (`show_evidence`, `show_proof`), `apps/contracts/src/hub/forced.rs`

Three routes of the hub's contract service let the holder ask the hub for what it has that the chain does not show. All three are POST, have the contract's identifier `{id}` in the path as 64 hexadecimal digits (the 32-byte identifier of the opening, [08-opening.md](08-opening.md); case-insensitive on reading), take a raw body of the 64 bytes of a BIP340 signature and are limited to a body of 262,144 bytes read within 30 seconds (a longer body is refused with 413 before it is read). The answer is raw bytes. A refusal is a status and a plain-text reason, not JSON. Before any check below, a `{id}` that is not 64 hexadecimal digits is refused with 400, and a hub that has no place free to read or answer may answer 503 `too many contract requests: retry later`. **Reference default:** 32 bodies read at once and 2 requests answered at once for each route, waiting 5 seconds for a place.

The signature is the holder's, made as the contract's claim key: the Base's `claim_key` ([09-claim.md](09-claim.md)), over the 32-byte digest below as the message, as in [01-primitives.md](01-primitives.md) (no further hash). A hub MUST refuse a signature that does not verify under the Base's `claim_key` of that contract, so that nobody but the holder is shown the spends of her notes or the proof.

| Route | Path | Digest signed | Answers |
| --- | --- | --- | --- |
| Evidence | `/v1/contracts/openings/{id}/evidence` | $`\mathrm{TH}(\texttt{"licash/contracts/evidence/v1"}, \mathit{id}, x)`$ | The evidence the response was decided on |
| Proof | `/v1/contracts/openings/{id}/proof` | $`\mathrm{TH}(\texttt{"licash/contracts/proof/v1"}, \mathit{id}, \text{txid of the pinned assertion})`$ | $`\pi_2 \mathbin{\Vert} \pi_3`$ of the hub's assertion |
| Dispute | `/v1/contracts/openings/{id}/dispute` | $`\mathrm{TH}(\texttt{"licash/contracts/dispute/v1"}, \mathit{id})`$ | Nothing (a test feature) |

In the digests $`\mathit{id}`$ is the 32-byte contract identifier, $`x`$ is the txid of the response transaction X as 32 bytes in the order of its hash as Bitcoin serializes it (the reverse of the hexadecimal an explorer prints), and $`a`$ is the txid of the assertion A, in the same order. The txids are of the presigned links, which do not depend on the $`b'`$ or $`\pi_1`$ signed, so a holder can sign them before the transaction exists.

Body of all three: the 64-byte signature, raw (not hexadecimal, not JSON), with no other field.

Refusals use these statuses: 400 for what the request itself gets wrong, 409 where stated, 503 where the hub fails to read its own state, 413 for a body above the limit.

### The evidence route

The hub answers the evidence its response to contract `{id}` was decided on, as pinned before the response was signed (or, if the pin is lost or restored older, as its witnesses keep it), in the encoding of the section Evidence of this chapter. The answer is empty if the response was decided on no evidence. The checks, in order:

1. The contract is known, signed and not given up: else 400 (`no such contract`, `an opening given up`, `not a signed contract`).
2. The hub has pinned a response for the contract: else 400 `no response to show the evidence of`. (A store failure is 503.)
3. The body is 64 bytes: else 400 `a signature is 64 bytes`.
4. The signature verifies under the Base's `claim_key` over $`\mathrm{TH}(\texttt{"licash/contracts/evidence/v1"}, \mathit{id}, \text{txid of the pinned response})`$: else 400 `not signed with the contract's claim key`.
5. The evidence is available: else 400 `no evidence pinned`.

Asking again returns the same bytes. What the holder may conclude: a 200 gives the evidence the hub will cite if it proves; she computes with it and contests if it does not bear out the response. A refusal tells her nothing about the response's truth: the hub may be unable, or unwilling, and she MUST treat a refusal as no verdict and contest when she can wait no longer. A hub that never shows evidence leaves her no response she can bear out, so she contests all of its responses, and it must prove each.

### The proof route

The hub answers $`\pi_2`$ (64 bytes) then $`\pi_3`$ (32 bytes) of the assertion it signed, 96 bytes, as pinned before it signed: the block shows only $`\pi_1`$, and the leaf does not check $`\pi_2`$ and $`\pi_3`$, so a relayer or a miner may put others there that prove nothing. The checks, in order:

1. The body is 64 bytes: else 400 `a signature is 64 bytes`.
2. The contract is known and signed, as for the evidence: else 400.
3. The hub has pinned an assertion: else 400 `no assertion to show the proof of`.
4. The signature verifies under the Base's `claim_key` over $`\mathrm{TH}(\texttt{"licash/contracts/proof/v1"}, \mathit{id}, \text{txid of the pinned assertion})`$: else 400 `not signed with the contract's claim key`.
5. The contract loads and its pinned proof is available: else 503 (`no proof of the assertion pinned` among them).

What the holder may conclude: with the 96 bytes and the $`\pi_1`$ the chain shows, she checks the proof herself. If it verifies, the hub answers any challenge and she SHOULD NOT challenge. If the hub shows none (503, 400, silence), or a pair that does not prove, she challenges, as in [Challenge](#challenge). A hub that does not show a proof is treated as one that has none.

### The dispute route (test feature)

A hub built with the feature `forced-disputes` and told to dispute a number of claims on request (not on Bitcoin's mainnet) lists `forced-disputes` in the `features` of its info ([04-hub-api.md](04-hub-api.md); `FEATURE_FORCED_DISPUTES`) and disputes a claim on request. It is for a holder to see her contest win: asked, the hub disputes her next claim in contract `{id}` though it is owed whole, responding $`b' = 0`$, which it cannot prove, and asserts nothing after her contest, so `contest_timeout` pays her $`b`$ and the hub's reserve. A hub built without the feature has no such route (404). A hub MUST NOT be configured to dispute on request on Bitcoin's mainnet: the reference refuses at startup. The checks, in order:

1. The hub is configured to dispute a number of contracts' claims on request, more than none: else 400 `this hub disputes no claim on request`.
2. The contract is known and signed: else 400, as for the evidence.
3. The body is 64 bytes: else 400.
4. The signature verifies under the Base's `claim_key` over $`\mathrm{TH}(\texttt{"licash/contracts/dispute/v1"}, \mathit{id})`$: else 400 `not signed with the contract's claim key`.
5. The hub has not already disputed its budget of contracts on request: else 409. A contract already asked stays asked (asking again answers 200 and changes nothing).

The answer is 200 with an empty body. The hub's response to a claim owed whole, in a contract asked, is signed for good: it is posted again as signed whatever the hub is told later. A holder MUST NOT use this route on a hub that holds funds for others: it makes the hub forfeit its reserve.

## Duties

**Reference:** the sections above.

### The holder MUST

- Have R in a block by `request_height`, and plan it earlier ([Before a recovery](#before-a-recovery)).
- Sign one claim per contract: never a second $`b`$ or $`E`$, and hold the start of a recovery of a restored wallet until no other copy started one.
- Pin the filing, $`b`$ and $`E`$ durably before signing R.
- Have P in a block by $`h(R) + k - 1`$, signed by her claim key, carrying the claim whose digest is $`E`$.
- Check each response by the procedure above, and contest in a block by $`h(X) + w_X - 1`$ any that is not borne out or that she cannot check in time.
- Challenge in a block by $`h(A) + \Delta_2 - 1`$ an assertion whose proof does not verify, and not one that does (a challenge of a valid proof costs her its fee).
- Pay the fees of P, C and H, and keep the coin for a challenge from the start ([Fees](#fees)).
- Sign her evidence and proof asks with the claim key of the contract.

### The hub MUST

- Judge a claim once it is published and deep, and respond with $`b' < b`$ in a block by $`h(R) + w_H - 1`$ when it is owed less than $`b`$; and sign a response only with the evidence pinned for it, never a second $`b'`$ with one key.
- Disclose every secret its evidence uses, in a block that counts (by $`h(X) + k`$ from graph id 17), before the holder's contest is due.
- Assert a proof of the statement in a block by $`h(C) + w_A - 1`$ after a contest, and answer a challenge with a kept instance in a block by $`h(H) + \Delta_1 - 1`$.
- Retire the notes a published claim names, and accept no spend of them after.
- Show the evidence and the proof only to the signer of the contract's claim key, and answer the three routes as above.
- Reclaim an unspent slot only from block $`h(R) + k`$, and then respond as to a claim owed nothing.
- Pay the fees of its steps. A hub that cannot forfeits the ending its step was to prevent.
