# FAQ

Short answers. The [paper](../paper/licash.pdf) has the protocol and its
arguments.

## Your money

### Can other users take what my contract protects?

No. Its bitcoin is locked for you alone until it ends, and nothing another
holder does can reduce your claim.

### What happens when a contract ends?

Your notes stay valid; only the guarantee stops. Beyond your open
contracts, notes rest on the hub's word, as at any ecash mint, until you
spend them, cash out or protect them again. You choose how long a contract
lasts, and nothing needs refreshing meanwhile.

### Do I have to stay online?

No. Come back before your contract ends and meet any deadlines during a recovery. If someone pays you conditionally, open the wallet early enough to accept before the lock expires. The wallet needs a safety margin for claiming on Bitcoin, so waiting until the last block can be too late.

### Can I ask for a signed receipt?

Yes. On Android, web and desktop, choose **Receive → Other → Invoice** to request a payment for an order. Enter the amount and description and share the invoice. Open invoices stay under **Activity → Pending** until paid or expired, 24 hours by default. The payer scans or pastes it in **Send**, reviews the fee, held amount and refund time, then confirms. The merchant's signature acknowledges the order. It cannot establish which payment revealed it.

An invoice uses your usual identity by default, so payers can compare a receipt with the identity you publish. Turn on **One-time identity** to hide it: the receipt then names a fresh identity that nobody can link to you or to your other invoices, which also makes it weaker evidence in a dispute. A wallet holds at most 8 open one-time invoices per hub. A restore from your seed alone, or from an old backup, loses invoices still open, whichever identity they use.

For a signature on an exact payment, scan the recipient's main Licash code in **Send** and turn on **Require signed receipt** during review. This works for direct payments through a hub offering `signature-locks`. Leave it off for an ordinary payment.

In both cases the merchant can be offline when the payer locks the funds. No merchant server is needed. The payment refunds if not accepted within 24 hours by default. When the merchant's app reconnects, it accepts payments to its open invoices by itself, as their terms were set by the merchant. A payment asking for a signed receipt on the main code waits on Home, **Receive** or **Activity**: check the amount and description, which the payer wrote, before choosing **Accept**. If encrypted delivery fails, the payer can share the offer from **Activity** and the merchant can paste it in **Send**. Accepting reveals the signature. Until settlement, the merchant relies on the hub for any amount a contract does not protect.

Open the payment in **Activity** to share its receipt. Anyone can use **Activity → Verify receipt** offline. Compare the recipient identifier with the one you expect. A valid signature shows acceptance. It does not establish real-world identity, settlement or delivery of goods.

### Can two wallets pay the same invoice?

Use a fresh invoice for each order. The payer's wallet refuses a second attempt, even after restarting. A different wallet can still lock funds, even if the invoice was already paid. The merchant's wallet selects one payment and refuses the others. An unused lock normally refunds after expiry, minus fees. The same secret can unlock every payment to that invoice, so a refund is not guaranteed. The hub sees the payment point but cannot distinguish invoices from other point locks. Rejecting every repeated point would let anyone with the invoice block a legitimate payment by locking the wrong amount first.

### Can I restore signed receipts from my seed?

Keep a current full wallet backup. Update it after issuing an invoice, accepting a payment and receiving a receipt. A seed alone cannot recreate a random invoice signature, tell you which lock was selected for it or restore saved offers. A stale copy can lose that history. Avoid accepting the same invoice from two copies of the wallet.

Opening a wallet from schema 13 adds five empty receipt tables. The hub adds empty storage for signature locks, activations and notices. Existing payments keep their original terms. Upgrading starts no historical scan and issues no receipts for past payments. Existing contracts keep their original verifier. A hub quoting graph 22 admits signature locks even beside older contracts, whose holders can't claim signature lock funds on Bitcoin: open a new contract to be protected.
A Lightning invoice is the other exception: the payer's payment waits on
your wallet's claim, so keep the app open and online until it is paid. Once
paid, the wallet has about 15 blocks to claim it (minutes on a test network),
after which the payment goes back to the payer. A donation address is paid
while you are offline.

### Who pays the Bitcoin fees of a recovery?

Each side pays for its own moves. A recovery the hub does not dispute is
about 7 kvB in all, and you pay it from your own coins on Bitcoin. A dispute adds the hub's proof and, only against a false one,
your challenge. A close you both sign is a single transaction.

### Can I hand money over as text, to someone without a wallet yet?

Yes, as a bearer note: money written as text, or as a QR code that is
animated when it is long. Whoever holds it takes the money into their own
wallet, less the hub's fee to move it, so hand it over as you would cash.
Until someone does, it is in limbo: counted in no balance, listed under
Bearer notes, and you can take it back. It never expires, has no cap, and
is never taken back by itself. Checking whether it was taken tells its hub
that its notes belong together. Instead of the animated code it can be
left, encrypted, on Nostr relays and handed over as a small static QR code,
which is as good as the note while it waits and expires after about two
weeks (the note then waits as before); the note's own code and text always
work. See [Android](android.md#bearer-notes),
[web](web.md#bearer-notes), [desktop](desktop.md#bearer-notes) and the
[CLI](wallet-cli.md#bearer-notes).

## Hubs

### Can a hub or a user grief the other?

A hub can refuse service, but cannot force you onchain or close your
contract: only you start a recovery. A user can overstate a claim, making
the hub prove her wrong, but a contract pays once and she pays her own
fees. A hub that answers a claim and then fails to prove it loses its
reserve. Paper, Recovery.

### What if the hub goes offline?

You recover on Bitcoin without it. The risk is the hub's: a claim it leaves
unanswered is paid in full after a timeout, so a hub must stay online.

### How long does a recovery take?

Each hub chooses its windows to respond and to prove, within a week each:
a hub that may be down a while asks more time, one always up asks less. On
Bitcoin's network the defaults add up to six days at most, and the app
shows each hub's total before you open a contract, warning you past two
weeks.

### How many users can a hub serve?

Many. A payment within a hub never touches the chain, so a hub scales like
any web service. What a hub bounds is its live contracts: as many as its
provers could defend should every holder exit at once, 32 by default for
one GPU, and more with the GPUs it rents on demand (`--rent-key`,
[docs](hub.md#rented-provers)). And a user needs no contract at every hub:
payments cross between hubs through swap providers.

### What does a contract cost?

Each hub sets its prices: a fee to open, and yearly interest on the part
of the contract it funds when you protect more than you deposit. The
wallet shows them before you open, and you can pick another hub. You also
keep coins on Bitcoin for the fees of a forced close: Licash won't start one
without them.

### How much must a hub lock up?

Its reserve (100,000 sat on signet, 60,000 on Mutinynet, as planned for
Bitcoin's network) and the part of the cap you do not fund yourself. By default it charges interest only on its own part.

### What does the hub see?

Which notes are spent together, and when you ask, but not what a note is
worth: amounts are hidden from it ([value-notes.md](value-notes.md)), except for notes
issued in public (a swap provider's lock, a funded note), which the wallet pays to
itself once, for the hub's flat fee, so that it holds notes the hub knows
nothing of. Without Tor it also sees your IP address, so use Tor. It cannot
link a note's spending to its issuance, so it does not learn your balance or who pays whom. Notes
you spend together stay linked for the hub. Paper, Privacy.

### How many users does a hub have?

There is no way to check. Your privacy among a hub's users is only as
good as their number, and only the hub knows it. Do not assume a crowd on
a new or small hub.

### What does the chain show?

Contracts and recoveries are onchain. A hub's contracts probably link to
each other, so an onlooker can guess how many a hub has, and a recovery
looks like one. It is the exit that always works, not a private one, so
for privacy spend your notes in the hub instead.

### Could a hub tag me with a keyset of my own?

Your wallet takes a hub with one keyset only and keeps it as the hub's for
good. Swap providers relay the keysets they keep of each hub, signed by the
hub, and your wallet compares them with its own: a hub caught showing two
lists is marked disputed, and you no longer receive there, while what you
hold there stays spendable.

## Under the hood

### What does my phone do?

It signs; it never proves anything. The hub carries the burden of proof.
Opening a contract garbles the hub's statement on the phone and uploads
about 250 MB to the hub. Paper, Light clients.

### Can my laptop hold the contracts instead?

Yes. "Protected by a laptop" in the app's settings hands the phone's notes
at a hub to your wallet on a laptop or server, which holds the contract and
would recover them; the phone keeps receiving there
([details](android.md#protected-by-a-laptop)).

### Is it for my savings?

No: think of it as a checking account. Keep savings in cold storage, and
spend from Licash.

### Can my withdrawals to cold storage be linked to my income?

A withdrawal made right after a payment, of exactly what it brought, is
easy to match to it. With "Vary timing and amounts" on, the wallet waits a
random 1 to 24 hours and withdraws an amount drawn within limits it picks
from your threshold, so neither the time nor the amount follows the
payment. It costs more withdrawals and so more fees, and keeps more on the
phone for up to a day; it withdraws at once if more than twice your
threshold is held without a contract's protection. Each withdrawal still
goes to a fresh address of your cold storage, and anyone who knows that
cold wallet can see what reaches it
([details](android.md#settings)).

### Who makes the proof, and how heavy is it?

The hub, only in a dispute: about 75 seconds on an RTX 3090, half an hour
on a CPU with 48 GB of memory ([measured](sp1.md#measured)).

### Is there a trusted setup?

Yes, for the Groth16 wrapper of the hub's proof: SP1's public ceremony,
safe if any one contributor in each of its phases was honest
([details](sp1.md#setup-trust)).

## Status

### Only Bitcoin?

Yes. It runs on Bitcoin's signet, Mutinynet and regtest today, and
mainnet comes next.

### How mature is it?

In public beta on Mutinynet ([releases](releases.md)). The code has not
had an external security review yet. On the signets, block headers are
checked by their work alone, not by the network's signature of each block,
so headers that fool a contract's statement cost little to make there: a
recovery on a signet is only as strong as that work.
