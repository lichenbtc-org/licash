//! Notes claimed on Bitcoin: taken by a contract's force close out of every
//! payment, as a payment takes the notes it spends, and what authorizes
//! them in the claim.
//!
//! A claim's notes are taken under the contract's id: no send or lock
//! selects them from then on, and the balance counts them no more (the
//! contract's recovery shows them). They are given back only while the
//! recovery can still be given up, before the holder signs her request on
//! Bitcoin; after, they stay taken for good. Given back, they are notes
//! their hub knows ([`Wallet::refresh`]): they were named in the close.
//!
//! Which notes each contract claims is decided for all the contracts at a
//! hub together ([`ClaimSlot`]), so that what a wallet shows protected is
//! what its recoveries would claim: the most recovered in all, then the
//! least face value spent beyond the caps, then the contracts asserting
//! first served first, then the fewest notes. A note above what is left
//! of a cap may be claimed for that much only, its excess lost, when
//! nothing else recovers as much.
//!
//! A recovery claims the refund of each of the wallet's locks at its hub
//! that the hub certified and never settled, once it expired at depth, and
//! the pay branch of each lock paying the wallet that the hub did not
//! issue, once activated on Bitcoin at depth ([`LockClaim`]): first, within
//! its cap, before its share of the notes. Taken as the notes are, under
//! its id, given back with them. So is the refund of a lock signed whose
//! certificate its hub never gave, nor refused, on its own inputs, once
//! expired at depth: until then, its inputs stay the lock's, out of any
//! claim.
//!
//! A force close gives up the payments of its keyset's notes that the
//! wallet never asked its hub to sign, which no hub can release, to claim
//! their notes as any. A payment signed and not finished, which its hub
//! may have released, has its notes claimed after the others, within what
//! they leave of the cap: each of its notes taken by the recovery, and
//! its outputs to the wallet named as fallbacks ([`Source::Plain`]), owed
//! should its hub show it released. Finished while taken, its notes are
//! the payment's again and its outputs to the wallet the recovery's;
//! given back unfinished, its notes are the payment's again.
//!
//! A claim is for whole satoshis, as is its cap, of its notes' value in
//! millisatoshis ([`licash::claim`]). Notes below a satoshi, which would
//! use up its count for less than one, are never claimed of themselves:
//! only as the inputs of a payment claimed whole, or the outputs of a lock
//! branch. Those, each counted to the satoshi above, fit within a cap.

use std::cmp::Reverse;
use std::collections::{hash_map::Entry, BTreeMap, BTreeSet, HashMap};

use licash::{
    address::Ephemeral,
    amount::Msat,
    authorization::SignedProposal,
    chain::{Activation, Checkpoint},
    claim::{ActivationRecord, Branch, Item, OwnTerms, Source},
    crypto::{Point, ScalarBytes, Signature},
    note::{Derivation, Keyset, Message, Note, Ownership},
    recovery::{ActivationWitness, SourceWitness},
    source::Certificate,
    spend::{FundedOutput, LockTerms, Proposal, ProposalId, SignatureTerms},
    value::Opening,
};
use rusqlite::{params, OptionalExtension};

use crate::{held, invalid, Error, Held, Transport, Wallet};

/// A branch of a lock, claimed on Bitcoin, as pending items of the claim,
/// each authorized by its hold key, with the hub's certificate of the lock
/// showing it admitted it:
/// - the refund of a lock this wallet made, its hub settling neither
///   branch, once it expired at depth (filed earlier, it would be owed
///   nothing and given up): its signed body is the witness;
/// - the pay branch of a lock paying it, its hub not issuing it, once
///   activated on Bitcoin ([`OwedLock`]): its payer's owner signatures are
///   the witness, its activation filed with it.
///
/// Or, of a lock this wallet made that its hub never certified, its
/// refund on its own inputs ([`Source::OwnInputs`]), its signed body the
/// witness and each input's hold key authorizing the claim too.
///
/// Or, of a payment the wallet signed that its hub never released to it,
/// its outputs to the wallet, as fallbacks ([`Source::Plain`]): worth
/// nothing of themselves, its notes claimed beside them as notes.
#[derive(Clone)]
pub struct LockClaim {
    pub id: ProposalId,
    pub branch: Branch,
    pub items: Vec<Item>,
    pub source: Source,
    pub witness: SourceWitness,
    /// Each item's message and hold key, then each of its own inputs',
    /// of a refund on them.
    pub keys: Vec<(Message, ScalarBytes)>,
    /// What its items are worth.
    pub value: Msat,
    /// Its activation, of a pay branch.
    pub activation: Option<(ActivationRecord, ActivationWitness)>,
    /// Of a lock of a transaction's terms, what the claim names and shows
    /// of it ([`crate::TxClaim`]): such a claim is of the contracts of
    /// graph 20 or later alone.
    pub tx: Option<crate::txclaims::TxClaim>,
}

/// What claims the refund of a lock, whichever wallet holds it: its signed
/// body, its hub's certificate if it certified it, and, of each of its
/// refund outputs to the wallet that made it, its position, its opening
/// and its hold key. Never certified, a refund on its own inputs
/// ([`Source::OwnInputs`]): the issued notes of its inputs, in body order,
/// and each input's hold key too, in order.
///
/// Nothing in it spends: a bridge exports it with its notes
/// ([`Wallet::export_notes`]), for the wallet keeping its account to claim
/// it should the lock's hub stop answering.
#[derive(Clone)]
pub(crate) struct Refund {
    pub signed: SignedProposal,
    /// Its inputs' notes, of a lock never certified: none otherwise.
    pub notes: Vec<Note>,
    pub certificate: Option<Certificate>,
    pub outputs: Vec<RefundOutput>,
    pub inputs: Vec<ScalarBytes>,
    /// Those of `notes` the wallet's hub showed spent elsewhere, which the
    /// refund cannot give back: a lock of its own inputs it owes only the
    /// rest.
    pub gone: Vec<Message>,
}

/// How an input of a lock never certified must stand for its refund to be
/// read ([`Wallet::refund`]).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Inputs {
    /// Reserved to the lock, none gone: a lock whose refund is due, or
    /// exported.
    Reserved,
    /// Reserved to the lock, or gone: a lock a recovery claimed.
    Claimed,
    /// Free, or gone: a lock given up, whose recovery may claim its refund
    /// of the free notes ([`Uncertified::Partial`]).
    Free,
}

/// Which of the wallet's locks never certified a recovery claims
/// ([`Wallet::claim_with_locks`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Uncertified {
    /// None: only those the hub certified.
    No,
    /// Those never certified too, each on its own inputs, all still its
    /// own or free, and those given up whose inputs are all free.
    Whole,
    /// [`Uncertified::Whole`], and those given up and expired of which some
    /// inputs are gone and the others free, claimed for what the free ones
    /// are worth less the refund's fee: their free inputs are reserved to
    /// the lock.
    Partial,
}

#[derive(Clone)]
pub(crate) struct RefundOutput {
    pub index: u32,
    pub message: Message,
    pub amount: Msat,
    pub blinding: ScalarBytes,
    pub hold_key: ScalarBytes,
}

impl Refund {
    /// Its claim and the height at which it is owed, its expiry at depth:
    /// none if it pays nothing.
    pub(crate) fn claim(self, keyset: &Keyset) -> Result<Option<(LockClaim, u32)>, Error> {
        if self.outputs.is_empty() {
            return Ok(None);
        }
        let proposal = self.signed.proposal();
        let terms = crate::locks::secret_terms(proposal)?;
        let (expiry, depth) = crate::locks::horizon(terms);
        let owed = expiry
            .checked_add(depth)
            .ok_or_else(|| Error::Invalid("a lock's expiry at depth overflows".into()))?;
        let source = match self.certificate {
            Some(certificate) => Source::Admitted(certificate),
            None => {
                let terms = OwnTerms::try_from(terms)?;
                self.signed.verify(keyset)?;
                let mut inputs = proposal.inputs().to_vec();
                inputs.sort_unstable();
                Source::OwnInputs {
                    id: proposal.id(),
                    inputs,
                    terms,
                }
            }
        };
        let (mut items, mut keys, mut value) = (Vec::new(), Vec::new(), Msat::ZERO);
        for output in &self.outputs {
            keys.push((output.message.clone(), output.hold_key));
            items.push(Item::Pending {
                message: output.message.clone(),
                amount: output.amount,
                source: proposal.id(),
                branch: Branch::Refund,
                index: output.index,
                blinding: output.blinding,
                preimage: None,
            });
            value = value.saturating_add(output.amount);
        }
        if !self.gone.is_empty() {
            let kept: BTreeMap<&Message, Msat> = (self.notes.iter())
                .filter(|n| !self.gone.contains(n.message()))
                .map(|n| (n.message(), n.amount()))
                .collect();
            let fee = (proposal.lock())
                .ok_or_else(|| Error::Invalid("a lock of no terms".into()))?
                .fee();
            value = value.min(kept.into_values().sum::<Msat>().saturating_sub(fee));
            if value.is_zero() {
                return Ok(None);
            }
        }
        if matches!(source, Source::OwnInputs { .. }) {
            keys.extend(
                (self.notes.iter())
                    .map(|n| n.message().clone())
                    .zip(self.inputs),
            );
        }
        let refund = LockClaim {
            id: proposal.id(),
            branch: Branch::Refund,
            items,
            source,
            witness: SourceWitness::Signed {
                signed: self.signed,
                notes: self.notes,
            },
            keys,
            value,
            activation: None,
            tx: None,
        };
        Ok(Some((refund, owed)))
    }

    /// Refused unless all of it is what it says, under `keyset`, which
    /// another wallet exported: its body signed by its inputs' owners, its
    /// certificate its hub's of it, each output opened as it claims it at a
    /// distinct position of its refund, and each hold key its note's.
    pub(crate) fn check(&self, keyset: &Keyset) -> Result<(), Error> {
        let bad = |why: &str| Error::Invalid(format!("a lock's refund: {why}"));
        let proposal = self.signed.proposal();
        if proposal.keyset_id() != keyset.id() {
            return Err(bad("of another keyset"));
        }
        self.signed.verify(keyset)?;
        let lock = proposal.lock().ok_or_else(|| bad("of no terms"))?;
        match &self.certificate {
            Some(certificate) => {
                certificate.verify_source(keyset, &self.signed)?;
                if !self.inputs.is_empty() || !self.notes.is_empty() {
                    return Err(bad("certified, its inputs' notes or keys given"));
                }
            }
            None => {
                if self.inputs.len() != proposal.inputs().len()
                    || self.notes.len() != proposal.inputs().len()
                {
                    return Err(bad("not a note and a hold key of each input"));
                }
                for (note, input) in self.notes.iter().zip(proposal.inputs()) {
                    if note.message() != input {
                        return Err(bad("a note that is not its input"));
                    }
                    note.verify(keyset)?;
                }
            }
        }
        let holds = |key: &ScalarBytes, message: &Message| {
            key.to_nonzero()
                .is_ok_and(|k| licash::crypto::x_only_pub(&k) == *message.hold())
        };
        if !(self.notes.iter().zip(&self.inputs)).all(|(n, k)| holds(k, n.message())) {
            return Err(bad("an input's hold key not its note's"));
        }
        let mut last = None;
        for output in &self.outputs {
            if last.is_some_and(|l| l >= output.index) {
                return Err(bad("its outputs not in order"));
            }
            last = Some(output.index);
            let refund = (lock.refund().get(output.index as usize))
                .ok_or_else(|| bad("an output it has not"))?;
            let opening = Opening {
                v: output.amount.msat(),
                owner: *output.message.owner(),
                hold: *output.message.hold(),
                s: output.blinding.to_scalar()?,
            };
            if !refund.opened_by(keyset, &opening) {
                return Err(bad("an output not opened"));
            }
            if !holds(&output.hold_key, &output.message) {
                return Err(bad("an output's hold key not its note's"));
            }
        }
        Ok(())
    }
}

/// A lock paying the wallet whose preimage it revealed to its hub, which
/// has not issued its pay branch: provable on Bitcoin by an activation
/// before its expiry ([`Wallet::record_activation`]).
#[derive(Clone, Debug)]
pub struct OwedLock {
    pub id: ProposalId,
    /// Its hub's URL.
    pub hub: String,
    pub keyset: [u8; 32],
    /// Of a point lock, its point's x coordinate.
    pub hash: [u8; 32],
    /// Of a point lock, the compressed point whose scalar `preimage` is.
    pub point: Option<[u8; 33]>,
    /// What revealed it: of a point lock, the scalar; of a signature lock,
    /// the SHA256 of its [`OwedLock::acceptance`].
    pub preimage: [u8; 32],
    /// Of a signature lock, the complete signature its activation reveals,
    /// verified against its proposal and its `preimage`.
    pub acceptance: Option<Signature>,
    pub expiry: u32,
    pub depth: u32,
    /// The commitment of the checkpoint its terms name, and the checkpoint
    /// once known.
    pub checkpoint: [u8; 32],
    pub anchor: Option<Checkpoint>,
    /// Its activation's block, once recorded.
    pub activated_at: Option<u32>,
    /// Whether a recovery claims it.
    pub claimed: bool,
}

/// A note a contract's recovery claims, as the wallet keeps it: the note,
/// and what derives its keys again (its proposal's ephemeral key, its
/// branch and its position there).
#[derive(Clone, Debug)]
pub struct ClaimNote {
    pub note: Note,
    pub ephemeral: [u8; 33],
    pub branch: Branch,
    pub position: u32,
}

impl ClaimNote {
    /// The note's bytes and its coordinates, for the recovery to keep a
    /// copy of what it claimed.
    pub fn to_bytes(&self) -> Vec<u8> {
        let note = self.note.to_bytes();
        let mut bytes = Vec::with_capacity(4 + note.len() + 33 + 1 + 4);
        bytes.extend((note.len() as u32).to_be_bytes());
        bytes.extend(note);
        bytes.extend(self.ephemeral);
        bytes.push(match self.branch {
            Branch::Pay => 0,
            Branch::Refund => 1,
        });
        bytes.extend(self.position.to_be_bytes());
        bytes
    }

    /// [`ClaimNote::to_bytes`] read back, of notes of `keyset`.
    pub fn from_bytes(keyset: &Keyset, bytes: &[u8]) -> Result<Self, Error> {
        let bad = || Error::Invalid("a claimed note's bytes".into());
        let (len, rest) = bytes.split_first_chunk::<4>().ok_or_else(bad)?;
        let len = u32::from_be_bytes(*len) as usize;
        // Never added to: a length near a u32's is no wrap on any target.
        if rest.len().checked_sub(33 + 1 + 4) != Some(len) {
            return Err(bad());
        }
        let (note, rest) = rest.split_at(len);
        let (ephemeral, rest) = rest.split_first_chunk::<33>().ok_or_else(bad)?;
        let (branch, position) = rest.split_first().ok_or_else(bad)?;
        Ok(Self {
            note: Note::from_bytes(keyset, note)?,
            ephemeral: *ephemeral,
            branch: match branch {
                0 => Branch::Pay,
                1 => Branch::Refund,
                _ => return Err(bad()),
            },
            position: u32::from_be_bytes(position.try_into().map_err(|_| bad())?),
        })
    }

    fn held(&self, owner: Option<u32>) -> Held {
        Held {
            note: self.note.clone(),
            ephemeral: Point(self.ephemeral),
            branch: self.branch,
            position: self.position,
            owner,
        }
    }
}

/// A contract whose recovery may claim the wallet's notes: its id, the
/// keyset (of its hub) whose notes it claims, the most it recovers in
/// satoshis, and the most notes its claim holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClaimSlot {
    pub id: [u8; 32],
    pub keyset: [u8; 32],
    pub cap: u64,
    pub max: usize,
}

impl ClaimSlot {
    /// What each of `slots` (those to be served first on a tie first)
    /// recovers of `notes`, each its keyset's id and its amount in
    /// whole satoshis, as [`Wallet::recoverable`] shares them out.
    pub fn recoverable(slots: &[ClaimSlot], notes: &[([u8; 32], u64)]) -> Vec<u64> {
        let plan = allocate(notes, slots);
        slots
            .iter()
            .zip(&plan)
            .map(|(slot, picked)| recovered(slot, notes, picked))
            .collect()
    }
}

/// What `slot` recovers of the `picked` of `notes`: their face value, its
/// cap at most.
fn recovered(slot: &ClaimSlot, notes: &[([u8; 32], u64)], picked: &[usize]) -> u64 {
    let sum = picked
        .iter()
        .map(|&i| notes[i].1)
        .fold(0, u64::saturating_add);
    sum.min(slot.cap)
}

/// A note she funds a contract with herself ([`Wallet::funded_outputs`]):
/// what her claim names it by should its hub never issue it her.
pub struct FundedNote {
    /// Its output's position among those she funded with.
    pub index: u32,
    pub derivation: Derivation,
    /// Its hold key, which authorizes it in a claim.
    pub hold_key: ScalarBytes,
}

impl<T: Transport> Wallet<T> {
    /// The output worth `amount` sat under `keyset`, paying this wallet, for
    /// her to fund a contract with: the ephemeral key it is derived with,
    /// which its issuance carries, and it, its amount named: the Base
    /// commits to both.
    pub fn funded_outputs(
        &self,
        keyset: &Keyset,
        amount: u64,
    ) -> Result<(Point, Vec<FundedOutput>), Error> {
        let ephemeral = Ephemeral::random();
        let amount = Msat::from_sat(amount)
            .ok_or_else(|| Error::Invalid(format!("{amount} sat is too large to fund")))?;
        let derivation = ephemeral.derive(&self.address(), amount, Branch::Pay, 0)?;
        let output = FundedOutput::from_opening(keyset, derivation.opening())?;
        Ok((ephemeral.public(), vec![output]))
    }

    /// The notes of `outputs`, as [`Wallet::funded_outputs`] made them
    /// with `ephemeral`: refused for one not of this wallet's keys.
    pub fn funded_notes(
        &self,
        keyset: &Keyset,
        ephemeral: &Point,
        outputs: &[FundedOutput],
    ) -> Result<Vec<FundedNote>, Error> {
        let scan = self.owner.scan_key();
        let mine = |e: licash::Error| Error::Invalid(format!("a funded output: {e}"));
        (outputs.iter().enumerate())
            .map(|(i, output)| {
                let derivation = scan
                    .derive(ephemeral, output.amount(), Branch::Pay, i)
                    .map_err(mine)?;
                if !output.opened_by(keyset, derivation.opening()) {
                    return Err(Error::Invalid(
                        "a funded output not of this wallet's keys".into(),
                    ));
                }
                let hold_key = derivation.hold_key(self.owner.hold_root()).map_err(mine)?;
                Ok(FundedNote {
                    index: u32::try_from(i)
                        .map_err(|_| Error::Invalid("too many outputs".into()))?,
                    derivation,
                    hold_key,
                })
            })
            .collect()
    }

    /// Whether this wallet holds the note of each of `outputs`, as
    /// [`Wallet::funded_outputs`] made them with `ephemeral`: received
    /// once, held for good, spent or not.
    pub fn funded_held(
        &self,
        ephemeral: &Point,
        outputs: &[FundedOutput],
    ) -> Result<Vec<bool>, Error> {
        let held: Vec<(u32, Msat)> = self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT position, amount FROM notes WHERE ephemeral = ?1 AND branch = 0",
            )?;
            let rows = stmt.query_map([ephemeral.0.as_slice()], |r| {
                Ok((r.get::<_, u32>(0)?, crate::store::msat(r.get::<_, i64>(1)?)))
            })?;
            Ok::<_, Error>(rows.collect::<rusqlite::Result<_>>()?)
        })?;
        Ok((outputs.iter().enumerate())
            .map(|(i, o)| held.contains(&(i as u32, o.amount())))
            .collect())
    }

    /// What each of `slots`, the contracts at a hub with the one asserting
    /// first first, would recover of the wallet's notes at `tip`, by id:
    /// what [`Wallet::claim_with_locks`] would take for it, each in turn,
    /// of notes, its cap at most. The lock branches it takes first leave
    /// it less of its cap and count for its notes: those `pays` keeps for
    /// it of the pay branches owed (by its id), and the refunds owed. A
    /// contract whose recovery took its notes already recovers none of
    /// those left, nor keeps any from the others.
    pub fn recoverable(
        &self,
        slots: &[ClaimSlot],
        tip: u32,
        pays: Option<&SlotPays<'_>>,
    ) -> Result<HashMap<[u8; 32], u64>, Error> {
        let mut keysets = HashMap::new();
        for slot in slots {
            // A keyset the wallet never held: no notes nor locks under it.
            if let (Entry::Vacant(e), Ok(keyset)) =
                (keysets.entry(slot.keyset), self.keyset_of(&slot.keyset))
            {
                e.insert(keyset);
            }
        }
        self.store.read(|c| {
            let (open, _, notes) = claimable(c, slots)?;
            let mut taken = BTreeSet::new();
            let mut left = Vec::with_capacity(open.len());
            for slot in &open {
                let Some(keyset) = keysets.get(&slot.keyset) else {
                    left.push(*slot);
                    continue;
                };
                let keep = |l: &LockClaim| pays.is_some_and(|p| p(&slot.id, l));
                let keep: Option<&dyn Fn(&LockClaim) -> bool> = pays.is_some().then_some(&keep);
                let mut due = self.due_locks(c, keyset, tip, keep, true)?;
                due.retain(|l| !taken.contains(&l.id));
                let (cap, max, locks) = fit(slot, due);
                taken.extend(locks.into_iter().map(|l| l.id));
                left.push(ClaimSlot { cap, max, ..*slot });
            }
            let amounts = ClaimSlot::recoverable(&left, &notes);
            let mut all: HashMap<_, _> = slots.iter().map(|s| (s.id, 0)).collect();
            all.extend(open.iter().map(|s| s.id).zip(amounts));
            Ok(all)
        })
    }

    /// Take for the recovery of contract `id`, one of `slots` (as
    /// [`Wallet::recoverable`] takes them), the wallet's spendable notes
    /// its share is of. All or none: none if a payment took one meanwhile.
    /// None at all if the recovery took notes already:
    /// [`Wallet::claimed_notes`] are its own. What it recovers is their
    /// face value, its cap at most.
    pub fn claim_notes(&self, id: &[u8; 32], slots: &[ClaimSlot]) -> Result<Vec<ClaimNote>, Error> {
        let keyset = self.keyset_of(&slot_of(id, slots)?.keyset)?;
        self.store.write(|t| {
            if took(t, id)? {
                return Err(Error::Invalid(
                    "this recovery took its notes already".into(),
                ));
            }
            take_notes(t, &keyset, id, slots)
        })
    }

    /// [`Wallet::claim_notes`], after the branches of locks under its
    /// slot's keyset owed by `tip` ([`LockClaim`]), the largest first, as
    /// many as fit its cap and its count: its share of the notes is of what
    /// they leave of both. All in one, or none.
    ///
    /// The refunds of the wallet's locks that expired at depth unsettled;
    /// and, given `pays`, the pay branches of the locks paying it, unpaid,
    /// whose activation is at depth by `tip`, of those `pays` keeps: an
    /// activation the claim's chain would not show voids it all, so the
    /// caller checks each against it. Unless `uncertified` is
    /// [`Uncertified::No`], the refunds of the wallet's locks its hub never
    /// certified too, on their own inputs,
    /// and those an earlier version gave up, whose refunds are due, are
    /// taken on again for it, as their hub may hold their requests
    /// (`crate::legacy`): [`Wallet::unclaim_notes`] gives them back as
    /// given up. A hub that kept such a request can then void none of
    /// their notes, for the claim owes the refund, at the cost of the
    /// refund's fee if it never did. With [`Uncertified::Partial`], a lock
    /// given up some of whose inputs are gone, all to one spend, is claimed
    /// too, for what its other inputs are worth less that fee, its free
    /// inputs reserved to it in the same transaction. Of any other such
    /// lock, the free inputs are claimed as notes.
    ///
    /// The payments of the keyset's notes never signed are given up first,
    /// for good, their notes claimed as any: their hub can release none.
    pub fn claim_with_locks(
        &self,
        id: &[u8; 32],
        slots: &[ClaimSlot],
        tip: u32,
        pays: Option<&dyn Fn(&LockClaim) -> bool>,
        uncertified: Uncertified,
    ) -> Result<(Vec<ClaimNote>, Vec<LockClaim>), Error> {
        let slot = *slot_of(id, slots)?;
        let keyset = self.keyset_of(&slot.keyset)?;
        let uncertified_too = uncertified != Uncertified::No;
        self.store.write(|t| {
            if took(t, id)? {
                return Err(Error::Invalid(
                    "this recovery took its notes already".into(),
                ));
            }
            give_up_unsigned(t, keyset.id())?;
            let revived = match uncertified_too {
                true => crate::legacy::revive_for_claim(t, &keyset, tip)?,
                false => vec![],
            };
            let mut due = self.due_locks(t, &keyset, tip, pays, uncertified_too)?;
            let partial = match uncertified {
                Uncertified::Partial => self.partial_locks(t, &keyset, tip)?,
                _ => vec![],
            };
            let mut free_inputs = BTreeMap::new();
            for PartialLock { claim, free, .. } in partial {
                free_inputs.insert(claim.id, free);
                due.push(claim);
            }
            due.sort_by_key(|r| (Reverse(r.value), *r.id.as_bytes()));
            let (cap, max, locks) = fit(&slot, due);
            for id in revived
                .iter()
                .filter(|id| !locks.iter().any(|l| l.id == **id))
            {
                crate::legacy::release(t, id)?;
            }
            for lock in &locks {
                for y in free_inputs.get(&lock.id).into_iter().flatten() {
                    let reserved = t.execute(
                        "UPDATE notes SET spent_by = ?1, spent_kind = ?3
                         WHERE id = ?2 AND spent_by IS NULL AND gone_at IS NULL",
                        params![lock.id.as_bytes(), y, crate::Spender::Lock.name()],
                    )?;
                    if reserved != 1 {
                        return Err(Error::NoteTaken);
                    }
                }
            }
            let left: Vec<_> = (slots.iter())
                .map(|s| match s.id == *id {
                    true => ClaimSlot { cap, max, ..*s },
                    false => *s,
                })
                .collect();
            // Before the locks are marked, which close its slot.
            let mut notes = match cap > 0 && max > 0 {
                true => take_notes(t, &keyset, id, &left)?,
                false => vec![],
            };
            let mut locks = locks;
            if uncertified_too {
                let held: Msat = notes.iter().map(|n| n.note.amount()).sum();
                let left = (
                    cap.saturating_sub(held.sat_ceil()),
                    max.saturating_sub(notes.len()),
                );
                let (inputs, sends) = self.take_sends(t, &keyset, id, left)?;
                notes.extend(inputs);
                locks.extend(sends);
            }
            for lock in locks
                .iter()
                .filter(|l| !matches!(l.source, Source::Plain { .. }))
            {
                if let Some(tx) = &lock.tx {
                    if !crate::txclaims::take(t, id, lock, tx.payer)? {
                        return Err(Error::NoteTaken);
                    }
                    continue;
                }
                let table = match lock.branch {
                    Branch::Refund => "locks",
                    Branch::Pay => "owed_locks",
                };
                let taken = t.execute(
                    &format!(
                        "UPDATE {table} SET claimed_by = ?1 WHERE id = ?2 AND claimed_by IS NULL"
                    ),
                    params![id, lock.id.as_bytes()],
                )?;
                if taken != 1 {
                    return Err(Error::NoteTaken);
                }
            }
            Ok((notes, locks))
        })
    }

    /// The refunds of locks given up under `keyset` that [`Uncertified::Partial`]
    /// claims at `tip`, each with its free inputs, to reserve to it: those
    /// expired at depth, never certified, unsettled, unclaimed, not taken
    /// on again, whose inputs are all the wallet's and none spent, some gone
    /// and some free (all free is [`crate::legacy`]'s), the gone taken by one
    /// proposal (`crate::inquiry::taken_by_one`), no input shared with
    /// another such lock. One that cannot be read is left as it is.
    fn partial_locks(
        &self,
        c: &rusqlite::Connection,
        keyset: &Keyset,
        tip: u32,
    ) -> Result<Vec<PartialLock>, Error> {
        let thawed = crate::exports::thawed_sql(c, "hub")?;
        let mut stmt = c.prepare(&format!(
            "SELECT id, request FROM locks
             WHERE abandoned IS NOT NULL AND certificate IS NULL AND claimed_by IS NULL
                AND legacy < 2 AND tx_bytes IS NULL AND expiry_height <= ?1
                AND id NOT IN (SELECT id FROM lock_settlements) AND {thawed}
             ORDER BY id"
        ))?;
        let rows = stmt
            .query_map([tip], |r| {
                Ok((r.get::<_, [u8; 32]>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        let mut found = Vec::new();
        for (lock, request) in rows {
            match self.partial_lock(c, keyset, tip, &lock, &request) {
                Ok(Some(partial)) => found.push(partial),
                Ok(None) => {}
                Err(e) => tracing::debug!(
                    lock = %hex::encode(lock), "a lock given up not claimable in part: {e}"
                ),
            }
        }
        let mut uses: BTreeMap<[u8; 64], usize> = BTreeMap::new();
        for lock in &found {
            for y in &lock.inputs {
                *uses.entry(*y).or_default() += 1;
            }
        }
        found.retain(|lock| lock.inputs.iter().all(|y| uses[y] == 1));
        Ok(found)
    }

    /// The refund [`Wallet::partial_locks`] claims of the lock `id` of
    /// `request`, with all its inputs and its free ones: none if it is not
    /// eligible.
    fn partial_lock(
        &self,
        c: &rusqlite::Connection,
        keyset: &Keyset,
        tip: u32,
        id: &[u8; 32],
        request: &str,
    ) -> Result<Option<PartialLock>, Error> {
        let Some(refund) = self.refund(c, keyset, id, request, None, Inputs::Free)? else {
            return Ok(None);
        };
        let inputs: Vec<[u8; 64]> = (refund.signed.proposal().inputs().iter())
            .map(Message::to_bytes)
            .collect();
        let (mut free, mut gone) = (Vec::new(), Vec::new());
        for (y, message) in inputs.iter().zip(refund.signed.proposal().inputs()) {
            let unspent: bool = c.query_row(
                "SELECT spent_by IS NULL FROM notes WHERE id = ?1 AND keyset = ?2",
                params![y, keyset.id()],
                |r| r.get(0),
            )?;
            if !unspent {
                return Ok(None);
            }
            match refund.gone.contains(message) {
                true => gone.push(*y),
                false => free.push(*y),
            }
        }
        if free.is_empty() || !crate::inquiry::taken_by_one(c, id, &inputs, &gone)? {
            return Ok(None);
        }
        Ok(match refund.claim(keyset)? {
            Some((claim, owed)) if owed <= tip => Some(PartialLock {
                claim,
                inputs,
                free,
            }),
            _ => None,
        })
    }

    /// The lock branches under `keyset` owed by `tip`, unclaimed, the
    /// largest first, as [`Wallet::claim_with_locks`] reads them: with
    /// `uncertified`, the refunds of locks never certified too, each whose
    /// inputs are all still its own.
    fn due_locks(
        &self,
        c: &rusqlite::Connection,
        keyset: &Keyset,
        tip: u32,
        pays: Option<&dyn Fn(&LockClaim) -> bool>,
        uncertified: bool,
    ) -> Result<Vec<LockClaim>, Error> {
        // The refunds of a hub frozen were exported with its notes.
        let thawed = crate::exports::thawed_sql(c, "hub")?;
        let mut stmt = c.prepare(&format!(
            "SELECT id, request, certificate, expiry_height FROM locks
             WHERE (certificate IS NOT NULL OR ?2) AND id NOT IN (SELECT id FROM lock_settlements)
                AND abandoned IS NULL AND claimed_by IS NULL AND expiry_height <= ?1
                AND tx_bytes IS NULL
                AND {thawed}"
        ))?;
        let rows = stmt
            .query_map(params![tip, uncertified], |r| {
                Ok((
                    r.get::<_, [u8; 32]>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<Vec<u8>>>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        let mut due = Vec::new();
        for (lock, request, certificate) in rows {
            // One the wallet can't read back is left to its hub.
            let read = self.lock_refund(
                c,
                keyset,
                &lock,
                &request,
                certificate.as_deref(),
                Inputs::Reserved,
            );
            match read {
                Ok(Some((refund, expired))) if expired <= tip => due.push(refund),
                Ok(_) => {}
                Err(e) => tracing::warn!(
                    lock = %hex::encode(lock), "a lock's refund not claimable: {e}"
                ),
            }
        }
        if let Some(keep) = pays {
            due.extend(self.tx_due(c, keyset, tip, keep)?);
            for (lock, row) in owed_rows(c, OWED_DUE, params![keyset.id(), tip])? {
                match self.lock_pay(keyset, &row) {
                    Ok(Some(pay)) if keep(&pay) => due.push(pay),
                    Ok(_) => {}
                    Err(e) => tracing::warn!(
                        lock = %hex::encode(lock), "a lock's pay not claimable: {e}"
                    ),
                }
            }
        }
        due.sort_by_key(|r| (Reverse(r.value), *r.id.as_bytes()));
        Ok(due)
    }

    /// The lock branches the recovery of contract `id` took
    /// ([`Wallet::claim_with_locks`]), and the refunds of locks imported
    /// it took ([`Wallet::claim_imported_locks`]), of the keyset of id
    /// `keyset`, by id.
    pub fn claimed_locks(&self, id: &[u8; 32], keyset: &[u8; 32]) -> Result<Vec<LockClaim>, Error> {
        let keyset = self.keyset_of(keyset)?;
        let (refunds, owed) = self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT id, request, certificate FROM locks
                 WHERE claimed_by = ?1 AND tx_bytes IS NULL ORDER BY id",
            )?;
            let rows = stmt.query_map([id], |r| {
                Ok((
                    r.get::<_, [u8; 32]>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<Vec<u8>>>(2)?,
                ))
            })?;
            let rows = rows.collect::<Result<Vec<_>, _>>()?;
            let mut refunds = Vec::with_capacity(rows.len());
            for (lock, request, certificate) in rows {
                let refund = self.lock_refund(
                    c,
                    &keyset,
                    &lock,
                    &request,
                    certificate.as_deref(),
                    Inputs::Claimed,
                )?;
                refunds.extend(refund.map(|(refund, _)| refund));
            }
            Ok((refunds, owed_rows(c, OWED_CLAIMED, params![id])?))
        })?;
        let transactions = self.store.read(|c| self.tx_claimed(c, &keyset, id))?;
        let sends = self.store.read(|c| {
            let mut sends = Vec::new();
            for (send, release) in signed_sends(c)? {
                match self.send_claim(c, &keyset, &send, &release, id) {
                    Ok(Some((_, fallback))) => sends.extend(fallback),
                    Ok(None) => {}
                    // Never taken by a recovery, which leaves it out too.
                    Err(e) => {
                        tracing::warn!(id = %hex::encode(&send), "a payment's notes not claimable: {e}")
                    }
                }
            }
            Ok(sends)
        })?;
        let mut locks = Vec::with_capacity(refunds.len() + owed.len() + sends.len());
        locks.extend(refunds);
        locks.extend(transactions);
        locks.extend(sends);
        for (_, row) in &owed {
            if let Some(pay) = self.lock_pay(&keyset, row)? {
                locks.push(pay);
            }
        }
        let root = self.keys.bridges;
        let imported = self
            .store
            .read(|c| crate::imports::claimed_locks(c, &root, &keyset, id))?;
        locks.extend(imported);
        locks.sort_by_key(|l| *l.id.as_bytes());
        Ok(locks)
    }

    /// The locks paying the wallet, unpaid by their hub, whose preimage it
    /// revealed ([`OwedLock`]), by expiry.
    pub fn owed_locks(&self) -> Result<Vec<OwedLock>, Error> {
        self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT o.id, r.url, o.keyset, o.proposal, o.preimage, o.expiry_height, o.depth,
                    o.anchor, a.height, o.claimed_by IS NOT NULL
                 FROM owed_locks o JOIN reach r ON r.hub = o.hub
                 LEFT JOIN owed_lock_activations a ON a.id = o.id
                 WHERE NOT EXISTS (SELECT 1 FROM notes n WHERE n.proposal = o.id AND n.branch = 0)
                 ORDER BY o.expiry_height, o.id",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, [u8; 32]>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, [u8; 32]>(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                    r.get::<_, [u8; 32]>(4)?,
                    r.get::<_, u32>(5)?,
                    r.get::<_, u32>(6)?,
                    r.get::<_, Option<Vec<u8>>>(7)?,
                    r.get::<_, Option<u32>>(8)?,
                    r.get::<_, bool>(9)?,
                ))
            })?;
            let mut owed = Vec::new();
            for row in rows {
                let (
                    id,
                    hub,
                    keyset,
                    proposal,
                    preimage,
                    expiry,
                    depth,
                    anchor,
                    activated_at,
                    claimed,
                ) = row?;
                let proposal = Proposal::from_commitment_bytes(&proposal)?;
                let terms = crate::locks::secret_terms(&proposal)?;
                let acceptance = match terms {
                    LockTerms::Signature(terms) => {
                        Some(acceptance_of(c, &proposal, terms, &preimage)?)
                    }
                    _ => None,
                };
                owed.push(OwedLock {
                    id: ProposalId::from_bytes(id),
                    hub,
                    keyset,
                    hash: crate::locks::digest(terms),
                    point: crate::locks::point_of(terms),
                    preimage,
                    acceptance,
                    expiry,
                    depth,
                    checkpoint: crate::locks::checkpoint_of(terms),
                    anchor: anchor.map(|a| Checkpoint::from_bytes(&a)).transpose()?,
                    activated_at,
                    claimed,
                });
            }
            Ok(owed)
        })
    }

    /// The pay branch of the owed lock `id` as a recovery under `keyset`
    /// would claim it, without taking it: none if under another keyset,
    /// paying the wallet nothing or not owed.
    pub fn owed_claim(
        &self,
        id: &ProposalId,
        keyset: &[u8; 32],
    ) -> Result<Option<LockClaim>, Error> {
        let keyset = self.keyset_of(keyset)?;
        let rows = self
            .store
            .read(|c| owed_rows(c, "WHERE o.id = ?1", params![id.as_bytes()]))?;
        match rows.first() {
            Some((_, row)) => self.lock_pay(&keyset, row),
            None => Ok(None),
        }
    }

    /// Record the owed lock `id`'s activation on Bitcoin and the checkpoint
    /// its terms name, which it is anchored to: none forgets it, as when
    /// its block left the chain. Refused once a recovery claims it.
    pub fn record_activation(
        &self,
        id: &ProposalId,
        activation: Option<(&Activation, &Checkpoint)>,
    ) -> Result<(), Error> {
        let (json, at, anchor) = match activation {
            Some((a, anchor)) => (
                Some(serde_json::to_string(a).map_err(invalid)?),
                Some(a.reference.height),
                Some(anchor.to_bytes()),
            ),
            None => (None, None, None),
        };
        let changed = self.store.write(|t| {
            let changed = t.execute(
                "UPDATE owed_locks SET anchor = COALESCE(?2, anchor)
                 WHERE id = ?1 AND claimed_by IS NULL",
                params![id.as_bytes(), anchor],
            )?;
            if changed == 1 {
                match (json, at) {
                    (Some(json), Some(at)) => t.execute(
                        "INSERT INTO owed_lock_activations (id, activation, height)
                         VALUES (?1, ?2, ?3)
                         ON CONFLICT (id) DO UPDATE
                         SET activation = excluded.activation, height = excluded.height",
                        params![id.as_bytes(), json, at],
                    )?,
                    _ => t.execute(
                        "DELETE FROM owed_lock_activations WHERE id = ?1",
                        [id.as_bytes()],
                    )?,
                };
            }
            Ok(changed)
        })?;
        if changed != 1 {
            return Err(Error::Invalid(format!(
                "lock {}: no owed lock to record an activation of",
                hex::encode(id.as_bytes())
            )));
        }
        Ok(())
    }

    /// Take for the recovery of contract `id` the payments under `keyset`
    /// signed and not finished, the oldest first, each whose notes are all
    /// still its own and fit in what is `left` of its cap and its count,
    /// counted to the satoshi above: their notes, those below a satoshi
    /// included, and their outputs to the wallet as fallbacks.
    fn take_sends(
        &self,
        t: &rusqlite::Transaction<'_>,
        keyset: &Keyset,
        id: &[u8; 32],
        left: (u64, usize),
    ) -> Result<(Vec<ClaimNote>, Vec<LockClaim>), Error> {
        let (mut cap, mut max) = left;
        let (mut notes, mut sends) = (Vec::new(), Vec::new());
        for (send, release) in signed_sends(t)? {
            let claimed = match self.send_claim(t, keyset, &send, &release, &send) {
                Ok(claimed) => claimed,
                // One the wallet can't read back is left to its hub.
                Err(e) => {
                    tracing::warn!(id = %hex::encode(&send), "a payment's notes not claimable: {e}");
                    continue;
                }
            };
            let Some((ys, fallback)) = claimed else {
                continue;
            };
            let inputs = (ys.iter())
                .map(|y| claim_note(t, keyset, y))
                .collect::<Result<Vec<_>, _>>()?;
            let value: Msat = inputs.iter().map(|n| n.note.amount()).sum();
            let value = value.sat_ceil();
            let count = inputs.len() + fallback.as_ref().map_or(0, |f| f.keys.len());
            if value > cap || count > max {
                continue;
            }
            for y in &ys {
                let taken = t.execute(
                    "UPDATE notes SET spent_by = ?1, spent_kind = ?3 WHERE id = ?2 AND spent_by = ?4",
                    params![id, y, crate::Spender::Recovery.name(), send],
                )?;
                if taken != 1 {
                    return Err(Error::NoteTaken);
                }
            }
            (cap, max) = (cap - value, max - count);
            notes.extend(inputs);
            sends.extend(fallback);
        }
        Ok((notes, sends))
    }

    /// The payment `send` of `release`, signed, under `keyset`, if its
    /// notes are all held by `holder` and none dropped: their points, and
    /// its outputs to the wallet as a claim's fallbacks, if any. None if
    /// under another keyset, or a note of it is not so held.
    fn send_claim(
        &self,
        c: &rusqlite::Connection,
        keyset: &Keyset,
        send: &[u8],
        release: &str,
        holder: &[u8],
    ) -> Result<Option<SendClaim>, Error> {
        let release: licash_api::Release = serde_json::from_str(release).map_err(invalid)?;
        if release.keyset.0 != keyset.id() {
            return Ok(None);
        }
        let lookup = |id: &[u8; 32]| (id == keyset.id()).then_some(keyset);
        let (signed, _) = release.decode(lookup).map_err(invalid)?;
        let proposal = signed.proposal();
        if proposal.id().as_bytes() != send {
            return Err(Error::Invalid("a payment's release of another".into()));
        }
        signed.verify(keyset)?;
        let mut inputs = proposal.inputs().to_vec();
        inputs.sort_unstable();
        let ys: Vec<[u8; 64]> = inputs.iter().map(Message::to_bytes).collect();
        for y in &ys {
            let held: bool = c.query_row(
                "SELECT EXISTS (SELECT 1 FROM notes
                 WHERE id = ?1 AND spent_by = ?2 AND gone_at IS NULL)",
                params![y, holder],
                |r| r.get(0),
            )?;
            if !held {
                return Ok(None);
            }
        }
        let (mut items, mut keys) = (Vec::new(), Vec::new());
        let received = self.received(keyset, proposal, None)?;
        for r in received.iter().filter(|r| r.branch == Branch::Pay) {
            let message = r.derivation.message().clone();
            keys.push((
                message.clone(),
                r.derivation.hold_key(self.owner.hold_root())?,
            ));
            items.push(Item::Pending {
                message,
                amount: r.derivation.amount(),
                source: proposal.id(),
                branch: Branch::Pay,
                index: r.position,
                blinding: r.derivation.blinding(),
                preimage: None,
            });
        }
        // Paying the wallet nothing: its notes alone, no source to name.
        let id = proposal.id();
        let fallback = (!items.is_empty()).then_some(LockClaim {
            id,
            branch: Branch::Pay,
            items,
            source: Source::Plain { id, inputs },
            witness: SourceWitness::Signed {
                signed,
                notes: Vec::new(),
            },
            keys,
            value: Msat::ZERO,
            activation: None,
            tx: None,
        });
        Ok(Some((ys, fallback)))
    }

    /// The pay branch of the owed lock of `row`, under `keyset`: none if
    /// under another keyset or paying the wallet nothing.
    fn lock_pay(&self, keyset: &Keyset, row: &OwedRow) -> Result<Option<LockClaim>, Error> {
        if row.keyset != *keyset.id() {
            return Ok(None);
        }
        let proposal = Proposal::from_commitment_bytes(&row.proposal)?;
        let certificate = Certificate::from_bytes(keyset, &row.certificate)?;
        let (signatures, rest) = row.signatures.as_chunks::<64>();
        if !rest.is_empty() {
            return Err(Error::Invalid(
                "an owed lock's signatures are cut short".into(),
            ));
        }
        let signatures = signatures.iter().map(|s| Signature(*s)).collect();
        let (mut items, mut keys, mut value) = (Vec::new(), Vec::new(), Msat::ZERO);
        let owner = self.owner_keys(row.owner)?;
        let received = self.received(keyset, &proposal, row.owner)?;
        let preimage = match crate::locks::secret_terms(&proposal)? {
            LockTerms::Signature(_) => None,
            _ => Some(row.preimage),
        };
        for r in received.iter().filter(|r| r.branch == Branch::Pay) {
            let message = r.derivation.message().clone();
            keys.push((message.clone(), r.derivation.hold_key(owner.hold_root())?));
            items.push(Item::Pending {
                message,
                amount: r.derivation.amount(),
                source: proposal.id(),
                branch: Branch::Pay,
                index: r.position,
                blinding: r.derivation.blinding(),
                preimage,
            });
            value = value.saturating_add(r.derivation.amount());
        }
        if items.is_empty() {
            return Ok(None);
        }
        let activation = match (&row.activation, &row.anchor) {
            (Some(json), Some(anchor)) => {
                let a: Activation = serde_json::from_str(json).map_err(invalid)?;
                Some((
                    ActivationRecord {
                        source: proposal.id(),
                        reference: a.reference,
                    },
                    ActivationWitness {
                        inclusion: a.inclusion,
                        anchor: Some(Checkpoint::from_bytes(anchor)?),
                    },
                ))
            }
            _ => None,
        };
        Ok(Some(LockClaim {
            id: proposal.id(),
            branch: Branch::Pay,
            items,
            source: Source::Admitted(certificate),
            witness: SourceWitness::Certified {
                proposal,
                signatures,
            },
            keys,
            value,
            activation,
            tx: None,
        }))
    }

    /// The refund of the lock `id` of `request`, certified by
    /// `certificate`, under `keyset`, and the height at which it is owed,
    /// its expiry at depth: none if under another keyset or paying the
    /// wallet nothing. Never certified, on its own inputs, each standing as
    /// `inputs` says; refused if one does not.
    fn lock_refund(
        &self,
        c: &rusqlite::Connection,
        keyset: &Keyset,
        id: &[u8; 32],
        request: &str,
        certificate: Option<&[u8]>,
        inputs: Inputs,
    ) -> Result<Option<(LockClaim, u32)>, Error> {
        match self.refund(c, keyset, id, request, certificate, inputs)? {
            Some(refund) => refund.claim(keyset),
            None => Ok(None),
        }
    }

    /// What claims the refund of the lock `id` of `request`, certified by
    /// `certificate`, under `keyset` ([`Refund`]), as [`Wallet::lock_refund`]
    /// reads it: none if under another keyset. Never certified, the
    /// witness holds all its inputs' notes, gone ones too.
    pub(crate) fn refund(
        &self,
        c: &rusqlite::Connection,
        keyset: &Keyset,
        id: &[u8; 32],
        request: &str,
        certificate: Option<&[u8]>,
        standing: Inputs,
    ) -> Result<Option<Refund>, Error> {
        let request: licash_api::Lock = serde_json::from_str(request).map_err(invalid)?;
        if request.keyset.0 != keyset.id() {
            return Ok(None);
        }
        let lookup = |id: &[u8; 32]| (id == keyset.id()).then_some(keyset);
        let (signed, _) = request.decode(lookup).map_err(invalid)?;
        let proposal = signed.proposal();
        if proposal.id().as_bytes() != id {
            return Err(Error::Invalid("a lock's request of another lock".into()));
        }
        let certificate = certificate
            .map(|c| Certificate::from_bytes(keyset, c))
            .transpose()?;
        let (mut notes, mut inputs, mut gone) = (Vec::new(), Vec::new(), Vec::new());
        if certificate.is_none() {
            for message in proposal.inputs() {
                let (is_gone, free, own) = c
                    .query_row(
                        "SELECT gone_at IS NOT NULL, spent_by IS NULL, COALESCE(spent_by = ?2, 0)
                         FROM notes WHERE id = ?1",
                        params![message.to_bytes(), id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?
                    .unwrap_or((false, false, false));
                let stands = match standing {
                    Inputs::Reserved => own && !is_gone,
                    Inputs::Claimed => own || is_gone,
                    Inputs::Free => free || is_gone,
                };
                if !stands {
                    return Err(Error::Invalid(
                        "an input of a lock never certified is no longer its own".into(),
                    ));
                }
                if is_gone {
                    gone.push(message.clone());
                }
                let held = held(c, keyset, &message.to_bytes())?;
                let derivation = self.derivation(&held)?;
                if derivation.message() != message {
                    return Err(Error::Invalid(
                        "a lock's input not of this wallet's keys".into(),
                    ));
                }
                inputs.push(self.hold_key_of(&held)?);
                notes.push(held.note);
            }
        }
        let lock = (proposal.lock()).ok_or_else(|| Error::Invalid("a lock of no terms".into()))?;
        // The refund outputs of the lock that are this wallet's: the others
        // are not its to claim.
        let outputs = self
            .received(keyset, proposal, None)?
            .into_iter()
            .filter(|r| r.branch == Branch::Refund && (r.position as usize) < lock.refund().len())
            .map(|r| {
                Ok(RefundOutput {
                    index: r.position,
                    message: r.derivation.message().clone(),
                    amount: r.derivation.amount(),
                    blinding: r.derivation.blinding(),
                    hold_key: r.derivation.hold_key(self.owner.hold_root())?,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(Some(Refund {
            signed,
            notes,
            certificate,
            outputs,
            inputs,
            gone,
        }))
    }

    /// The notes the recovery of contract `id` took, of the keyset of id
    /// `keyset`: its own, the largest first, then those imported
    /// ([`Wallet::claim_imported`]), the largest first.
    pub fn claimed_notes(&self, id: &[u8; 32], keyset: &[u8; 32]) -> Result<Vec<ClaimNote>, Error> {
        let keyset = self.keyset_of(keyset)?;
        self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT id FROM notes WHERE spent_by = ?1 AND keyset = ?2 ORDER BY amount DESC, id",
            )?;
            let ys = stmt
                .query_map(params![id, keyset.id()], |r| r.get::<_, [u8; 64]>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            let mut notes = (ys.iter())
                .map(|y| claim_note(c, &keyset, y))
                .collect::<Result<Vec<_>, _>>()?;
            notes.extend(crate::imports::claimed(c, &keyset, id)?);
            Ok(notes)
        })
    }

    /// Notes of the keyset of id `keyset` the wallet already spent, in
    /// payments its hub finished, worth `cap` sat at most in `max` notes at
    /// most, as a claim's share takes them: for a claim of more than she
    /// holds, which her hub answers with their spends (a test of disputes).
    /// Only read: nothing is taken, so nothing is ever given back, and the
    /// notes stay spent whatever the claim comes to.
    pub fn spent_notes(
        &self,
        keyset: &[u8; 32],
        cap: u64,
        max: usize,
    ) -> Result<Vec<ClaimNote>, Error> {
        if cap == 0 || max == 0 {
            return Ok(Vec::new());
        }
        let keyset = self.keyset_of(keyset)?;
        self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT n.id, n.amount FROM notes n JOIN sends s ON s.id = n.spent_by
                 WHERE n.keyset = ?1 AND n.spent_kind = ?2 AND s.done_at IS NOT NULL
                    AND n.amount >= 1000
                 ORDER BY n.amount DESC, n.id",
            )?;
            let rows = stmt.query_map(params![keyset.id(), crate::Spender::Send.name()], |r| {
                let amount = crate::store::msat(r.get::<_, i64>(1)?);
                Ok((r.get::<_, [u8; 64]>(0)?, amount.sat_floor()))
            })?;
            let stock = rows.collect::<Result<Vec<_>, _>>()?;
            let amounts: Vec<u64> = stock.iter().map(|(_, a)| *a).collect();
            share(&amounts, cap, max)
                .into_iter()
                .map(|i| claim_note(c, &keyset, &stock[i].0))
                .collect()
        })
    }

    /// Give back the notes the recovery of contract `id` took, for it was
    /// given up before its request was signed: how many.
    /// The lock refunds it took are given back too.
    pub fn unclaim_notes(&self, id: &[u8; 32]) -> Result<usize, Error> {
        let (freed, locks) = self.store.write(|t| {
            let taken: BTreeSet<[u8; 64]> = {
                let mut stmt = t.prepare("SELECT id FROM notes WHERE spent_by = ?1")?;
                let rows = stmt.query_map([id], |r| r.get(0))?;
                rows.collect::<Result<_, _>>()?
            };
            // Named in the close that was given up, so known to their hub.
            let freed = t.execute(
                "UPDATE notes SET spent_by = NULL, spent_kind = NULL, known_to_hub = 1
                 WHERE spent_by = ?1",
                [id],
            )?;
            // The notes it took of the payments under way are theirs again.
            for (send, offer) in pending_sends(t)? {
                let inputs = match send_inputs(&offer) {
                    Ok(inputs) => inputs,
                    Err(e) => {
                        tracing::warn!(id = %hex::encode(&send), "a payment's offer unread: {e}");
                        continue;
                    }
                };
                for y in inputs.iter().filter(|y| taken.contains(*y)) {
                    t.execute(
                        "UPDATE notes SET spent_by = ?1, spent_kind = ?3
                         WHERE id = ?2 AND spent_by IS NULL AND gone_at IS NULL",
                        params![send, y, crate::Spender::Send.name()],
                    )?;
                }
            }
            // The free inputs of a lock given up that it claimed in part.
            t.execute(
                "UPDATE notes SET spent_by = NULL, spent_kind = NULL WHERE spent_by IN
                    (SELECT id FROM locks WHERE claimed_by = ?1 AND abandoned IS NOT NULL)",
                [id],
            )?;
            let freed = freed + crate::imports::release(t, id)?;
            let locks = crate::legacy::give_back(t, id)?;
            let locks = locks
                + t.execute(
                    "UPDATE locks SET claimed_by = NULL WHERE claimed_by = ?1",
                    [id],
                )?
                + t.execute(
                    "UPDATE owed_locks SET claimed_by = NULL WHERE claimed_by = ?1",
                    [id],
                )?
                + t.execute(
                    "UPDATE owed_tx_locks SET claimed_by = NULL WHERE claimed_by = ?1",
                    [id],
                )?
                + crate::imports::release_locks(t, id)?;
            Ok((freed, locks))
        })?;
        tracing::info!(id = %hex::encode(id), freed, locks, "claimed notes given back");
        Ok(freed)
    }

    /// Each of `notes`' message and its hold key, which authorizes it in a
    /// claim: of this wallet's keys, or imported ([`Wallet::import_notes`]),
    /// refused for a note of neither.
    pub fn hold_keys(&self, notes: &[ClaimNote]) -> Result<Vec<(Message, ScalarBytes)>, Error> {
        let root = self.keys.bridges;
        notes
            .iter()
            .map(|n| {
                let y = n.note.message().to_bytes();
                if let Some(key) = self
                    .store
                    .read(|c| crate::imports::hold_key(c, &root, &y))?
                {
                    return Ok((n.note.message().clone(), key));
                }
                let held = self.claim_held(n)?;
                if self.derivation(&held)?.message() != n.note.message() {
                    return Err(Error::Invalid("a note not of this wallet's keys".into()));
                }
                Ok((n.note.message().clone(), self.hold_key_of(&held)?))
            })
            .collect()
    }

    /// Each of `notes`' ownership, which her proof of a claim shows the
    /// note is hers by (its spending key derived from her spending root):
    /// of this wallet's keys, refused for a note not derived from them.
    /// Not a spending key, but private: it links the note to her.
    pub fn ownerships(&self, notes: &[ClaimNote]) -> Result<Vec<Ownership>, Error> {
        notes
            .iter()
            .map(|n| {
                let derivation = self.derivation(&self.claim_held(n)?)?;
                if derivation.message() != n.note.message() {
                    return Err(Error::Invalid("a note not of this wallet's keys".into()));
                }
                Ok(derivation.ownership())
            })
            .collect()
    }

    /// `note` as the wallet holds it, under the owner it is held under.
    fn claim_held(&self, note: &ClaimNote) -> Result<Held, Error> {
        let y = note.note.message().to_bytes();
        let owner = self
            .store
            .read(|c| crate::receive_owners::note_owner(c, &y))?;
        Ok(note.held(owner))
    }

    /// The wallet's keyset of id `id`.
    pub(crate) fn keyset_of(&self, id: &[u8; 32]) -> Result<Keyset, Error> {
        self.store.read(|c| keyset_in(c, id))
    }
}

/// The keyset of id `id` the wallet in `c` holds.
pub(crate) fn keyset_in(c: &rusqlite::Connection, id: &[u8; 32]) -> Result<Keyset, Error> {
    let bytes: Option<Vec<u8>> = c
        .query_row("SELECT bytes FROM keysets WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .optional()?;
    let bytes = bytes.ok_or_else(|| {
        Error::Invalid(format!(
            "keyset {}: not one of the wallet's",
            hex::encode(id)
        ))
    })?;
    Ok(Keyset::from_bytes(&bytes)?)
}

/// Whether the contract of an id claims a pay branch owed.
pub type SlotPays<'a> = dyn Fn(&[u8; 32], &LockClaim) -> bool + 'a;

/// Of `due`, the largest first, those `slot` claims, each as fits what is
/// left of its cap and its count, its value counted to the satoshi above,
/// and what is left of both.
fn fit(slot: &ClaimSlot, due: Vec<LockClaim>) -> (u64, usize, Vec<LockClaim>) {
    let (mut cap, mut max) = (slot.cap, slot.max);
    let mut locks = Vec::new();
    for lock in due {
        let value = lock.value.sat_ceil();
        if value <= cap && lock.keys.len() <= max {
            cap -= value;
            max -= lock.keys.len();
            locks.push(lock);
        }
    }
    (cap, max, locks)
}

fn slot_of<'s>(id: &[u8; 32], slots: &'s [ClaimSlot]) -> Result<&'s ClaimSlot, Error> {
    (slots.iter().find(|s| s.id == *id))
        .ok_or_else(|| Error::Invalid("a recovery claiming in no slot".into()))
}

/// Whether the recovery of contract `id` took notes, its own or imported,
/// or lock branches.
pub(crate) fn took(c: &rusqlite::Connection, id: &[u8; 32]) -> Result<bool, Error> {
    let own: bool = c.query_row(
        "SELECT EXISTS (SELECT 1 FROM notes WHERE spent_by = ?1)
            OR EXISTS (SELECT 1 FROM locks WHERE claimed_by = ?1)
            OR EXISTS (SELECT 1 FROM owed_locks WHERE claimed_by = ?1)
            OR EXISTS (SELECT 1 FROM owed_tx_locks WHERE claimed_by = ?1)",
        [id],
        |r| r.get(0),
    )?;
    Ok(own || crate::imports::took(c, id)?)
}

/// Which of notes worth `amounts` (whole satoshis), one contract claims of
/// `cap` and `max` notes at most, by position: as it shares its own
/// ([`Searched::share`]), covering its cap if it can.
pub(crate) fn share(amounts: &[u64], cap: u64, max: usize) -> Vec<usize> {
    let mut stock: Vec<(u64, Vec<usize>)> = Vec::new();
    for (i, amount) in amounts.iter().enumerate().filter(|(_, a)| **a > 0) {
        match stock.iter_mut().find(|(a, _)| a == amount) {
            Some((_, at)) => at.push(i),
            None => stock.push((*amount, vec![i])),
        }
    }
    stock.sort_by_key(|(amount, _)| Reverse(*amount));
    let counts = stock.iter().map(|(d, at)| (*d, at.len())).collect();
    let slot = ClaimSlot {
        id: [0; 32],
        keyset: [0; 32],
        cap,
        max,
    };
    let take = Searched::default().share(&slot, counts, false);
    let mut picked: Vec<usize> = (take.iter().zip(&stock))
        .flat_map(|(k, (_, at))| at[..*k].iter().copied())
        .collect();
    picked.sort_unstable();
    picked
}

/// Give up the payments spending notes of `keyset` that the wallet never
/// signed (their release unrecorded, as it is recorded before it is sent),
/// freeing their notes: no hub can release them. Those of a lock are
/// signed before they are recorded.
fn give_up_unsigned(t: &rusqlite::Transaction<'_>, keyset: &[u8; 32]) -> Result<(), Error> {
    let ids = {
        let mut stmt = t.prepare(
            "SELECT DISTINCT s.id FROM sends s JOIN notes n ON n.spent_by = s.id
             WHERE n.keyset = ?1 AND n.spent_kind = ?2
                AND s.release IS NULL AND s.done_at IS NULL AND s.abandoned IS NULL",
        )?;
        let ids = stmt.query_map(params![keyset, crate::Spender::Send.name()], |r| {
            r.get::<_, Vec<u8>>(0)
        })?;
        ids.collect::<Result<Vec<_>, _>>()?
    };
    for id in ids {
        t.execute(
            "UPDATE sends SET abandoned = ?2 WHERE id = ?1 AND release IS NULL",
            params![id, "given up for a contract's recovery of its notes"],
        )?;
        t.execute(
            "UPDATE notes SET spent_by = NULL, spent_kind = NULL WHERE spent_by = ?1",
            [&id],
        )?;
        tracing::warn!(id = %hex::encode(&id), "an unsigned payment given up for a recovery");
    }
    Ok(())
}

/// A payment's notes a recovery claims, by their points, and its outputs
/// to the wallet as the claim's fallbacks, if any.
type SendClaim = (Vec<[u8; 64]>, Option<LockClaim>);

/// Of the payment `send`, finished, whose notes `inputs` a recovery took:
/// its notes the payment's again, spent, and its outputs to the wallet
/// that recovery's, which its claim names.
pub(crate) fn finished_while_claimed(
    t: &rusqlite::Transaction<'_>,
    send: &ProposalId,
    inputs: &[[u8; 64]],
) -> Result<(), Error> {
    let mut holders = BTreeSet::new();
    for y in inputs {
        let holder: Option<Vec<u8>> = t
            .query_row(
                "SELECT spent_by FROM notes WHERE id = ?1 AND spent_kind = ?2",
                params![y, crate::Spender::Recovery.name()],
                |r| r.get(0),
            )
            .optional()?;
        holders.extend(holder);
    }
    // Two recoveries never take one payment's notes: all or none.
    let Some(holder) = holders.into_iter().next() else {
        return Ok(());
    };
    for y in inputs {
        t.execute(
            "UPDATE notes SET spent_by = ?1, spent_kind = ?3 WHERE id = ?2 AND spent_by = ?4",
            params![send.as_bytes(), y, crate::Spender::Send.name(), holder],
        )?;
    }
    t.execute(
        "UPDATE notes SET spent_by = ?2, spent_kind = ?3
         WHERE proposal = ?1 AND spent_by IS NULL AND gone_at IS NULL",
        params![send.as_bytes(), holder, crate::Spender::Recovery.name()],
    )?;
    tracing::info!(id = %hex::encode(send.as_bytes()), "a payment finished while a recovery claims it");
    Ok(())
}

/// The payments signed and not finished, the oldest first: each id and
/// its release.
fn signed_sends(c: &rusqlite::Connection) -> Result<Vec<(Vec<u8>, String)>, Error> {
    let mut stmt = c.prepare(
        "SELECT id, release FROM sends
         WHERE release IS NOT NULL AND done_at IS NULL AND abandoned IS NULL
         ORDER BY created_at, id",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The payments under way, finished or given up neither: each id and its
/// offer.
fn pending_sends(c: &rusqlite::Connection) -> Result<Vec<(Vec<u8>, String)>, Error> {
    let mut stmt =
        c.prepare("SELECT id, offer FROM sends WHERE done_at IS NULL AND abandoned IS NULL")?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The notes a payment's `offer` spends, by their identities.
pub(crate) fn send_inputs(offer: &str) -> Result<Vec<[u8; 64]>, Error> {
    let offer: licash_api::Offer = serde_json::from_str(offer).map_err(invalid)?;
    let proposal = Proposal::from_commitment_bytes(&offer.proposal.0)?;
    Ok(proposal.inputs().iter().map(Message::to_bytes).collect())
}

/// Take for the recovery of contract `id`, one of `slots`, its share of
/// the wallet's spendable notes, of `keyset`.
fn take_notes(
    t: &rusqlite::Transaction<'_>,
    keyset: &Keyset,
    id: &[u8; 32],
    slots: &[ClaimSlot],
) -> Result<Vec<ClaimNote>, Error> {
    let (open, ys, stock) = claimable(t, slots)?;
    let plan = allocate(&stock, &open);
    let mine = open.iter().position(|s| s.id == *id);
    let picked = mine.map_or(&[][..], |i| &plan[i]);
    let mut notes = Vec::with_capacity(picked.len());
    for y in picked.iter().map(|&i| &ys[i]) {
        let taken = t.execute(
            "UPDATE notes SET spent_by = ?1, spent_kind = ?3
             WHERE id = ?2 AND spent_by IS NULL AND gone_at IS NULL",
            params![id, y, crate::Spender::Recovery.name()],
        )?;
        if taken != 1 {
            return Err(Error::NoteTaken);
        }
        notes.push(claim_note(t, keyset, y)?);
    }
    Ok(notes)
}

pub(crate) fn claim_note(
    c: &rusqlite::Connection,
    keyset: &Keyset,
    y: &[u8; 64],
) -> Result<ClaimNote, Error> {
    let held = held(c, keyset, y)?;
    Ok(ClaimNote {
        note: held.note,
        ephemeral: held.ephemeral.0,
        branch: held.branch,
        position: held.position,
    })
}

/// A lock given up whose refund [`Uncertified::Partial`] claims.
struct PartialLock {
    claim: LockClaim,
    inputs: Vec<[u8; 64]>,
    /// Those of its inputs not gone, to reserve to it.
    free: Vec<[u8; 64]>,
}

/// Of some slots, those whose recovery took no notes yet, and the notes
/// they may claim, of a satoshi or more: as their identities and, beside,
/// as their keysets' ids and amounts in satoshis, the largest first.
type Claimable = (Vec<ClaimSlot>, Vec<[u8; 64]>, Vec<([u8; 32], u64)>);

/// [`Claimable`] of `slots`: the wallet's spendable notes of their
/// keysets.
fn claimable(c: &rusqlite::Connection, slots: &[ClaimSlot]) -> Result<Claimable, Error> {
    let mut open = Vec::with_capacity(slots.len());
    for slot in slots {
        if !took(c, &slot.id)? {
            open.push(*slot);
        }
    }
    let mut keysets: Vec<[u8; 32]> = open.iter().map(|s| s.keyset).collect();
    keysets.sort_unstable();
    keysets.dedup();
    // Of a hub frozen, they are another wallet's to claim
    // ([`Wallet::export_hub`]): both claiming them would void them.
    let thawed = crate::exports::thawed_sql(c, "hub")?;
    let mut stmt = c.prepare(&format!(
        "SELECT id, amount FROM notes
         WHERE keyset = ?1 AND spent_by IS NULL AND gone_at IS NULL
            AND amount >= 1000
            AND keyset IN (SELECT id FROM keysets WHERE {thawed})"
    ))?;
    let mut all = Vec::new();
    for keyset in keysets {
        let rows = stmt.query_map([keyset], |r| {
            let amount = crate::store::msat(r.get::<_, i64>(1)?);
            Ok((r.get::<_, [u8; 64]>(0)?, amount.sat_floor()))
        })?;
        for row in rows {
            let (y, amount) = row?;
            all.push((y, (keyset, amount)));
        }
    }
    all.sort_by(|(a, (_, x)), (b, (_, y))| y.cmp(x).then(a.cmp(b)));
    let (ys, notes) = all.into_iter().unzip();
    Ok((open, ys, notes))
}

/// The contracts at a hub up to which every order they may be served in
/// is tried, and up to which each is tried covering its cap and filling it
/// only (beyond, each covers it if it can).
const PERMUTED: usize = 4;
const BRANCHED: usize = 6;

/// The steps one search for a contract's share takes at most, before it
/// settles for the best it found.
const STEPS: usize = 10_000;

/// Which of `notes`, each its keyset's id and its amount, each of
/// `slots` claims, by their positions in `notes`: see the module's doc.
fn allocate(notes: &[([u8; 32], u64)], slots: &[ClaimSlot]) -> Vec<Vec<usize>> {
    let n = slots.len();
    let orders = if n <= PERMUTED {
        permutations(n)
    } else {
        vec![(0..n).collect()]
    };
    let choices: u64 = if n <= BRANCHED { 1 << n } else { 1 };
    let mut searched = Searched::default();
    let mut best: Option<(Score, Vec<Vec<usize>>)> = None;
    for order in &orders {
        for choice in 0..choices {
            let filling = |i: usize| choice >> i & 1 == 1;
            let plan = plan(notes, slots, order, filling, &mut searched);
            let score = score(notes, slots, &plan);
            if best.as_ref().is_none_or(|(b, _)| score > *b) {
                best = Some((score, plan));
            }
        }
    }
    best.map_or_else(Vec::new, |(_, plan)| plan)
}

/// How good a share is, the better the greater: what it recovers in all,
/// the least face value beyond the caps, what each recovers the first
/// first, the fewest notes.
type Score = (u64, Reverse<u64>, Vec<u64>, Reverse<usize>);

fn score(notes: &[([u8; 32], u64)], slots: &[ClaimSlot], plan: &[Vec<usize>]) -> Score {
    let (mut total, mut beyond, mut count) = (0u64, 0u64, 0usize);
    let mut each = Vec::with_capacity(slots.len());
    for (slot, picked) in slots.iter().zip(plan) {
        let sum = picked
            .iter()
            .map(|&i| notes[i].1)
            .fold(0, u64::saturating_add);
        let got = sum.min(slot.cap);
        total = total.saturating_add(got);
        beyond = beyond.saturating_add(sum - got);
        count += picked.len();
        each.push(got);
    }
    (total, Reverse(beyond), each, Reverse(count))
}

/// The notes each of `slots` claims, served in `order` of what those
/// before left: each covering its cap if it can, but those `filling`
/// only, which take what comes to their cap at most.
fn plan(
    notes: &[([u8; 32], u64)],
    slots: &[ClaimSlot],
    order: &[usize],
    filling: impl Fn(usize) -> bool,
    searched: &mut Searched,
) -> Vec<Vec<usize>> {
    let mut used = vec![false; notes.len()];
    let mut plan = vec![Vec::new(); slots.len()];
    for &i in order {
        let slot = &slots[i];
        // What is left of its keyset, by amount, the largest first.
        let mut stock: Vec<(u64, Vec<usize>)> = Vec::new();
        for (j, (keyset, amount)) in notes.iter().enumerate() {
            if used[j] || *keyset != slot.keyset || *amount == 0 {
                continue;
            }
            match stock.iter_mut().find(|(d, _)| d == amount) {
                Some((_, at)) => at.push(j),
                None => stock.push((*amount, vec![j])),
            }
        }
        stock.sort_by_key(|(amount, _)| Reverse(*amount));
        let counts: Vec<(u64, usize)> = stock.iter().map(|(d, at)| (*d, at.len())).collect();
        let take = searched.share(slot, counts, filling(i));
        for (k, (_, at)) in take.iter().zip(&stock) {
            for &j in &at[..*k] {
                used[j] = true;
                plan[i].push(j);
            }
        }
        plan[i].sort_unstable();
    }
    plan
}

/// What a contract searches its share of: its cap, its most notes, and
/// what is left of its keyset, as [`cover`] has it.
type Search = (u64, usize, Vec<(u64, usize)>);

/// Each contract's [`fill`] and [`cover`] of what was left it, searched
/// once each.
#[derive(Default)]
struct Searched(HashMap<Search, (Vec<usize>, Option<Vec<usize>>)>);

impl Searched {
    /// How many notes of each amount of `stock` `slot` takes.
    fn share(&mut self, slot: &ClaimSlot, stock: Vec<(u64, usize)>, filling: bool) -> Vec<usize> {
        let (cap, max) = (slot.cap, slot.max);
        let (fill, cover) = self
            .0
            .entry((cap, max, stock))
            .or_insert_with_key(|(_, _, stock)| {
                let fill = fill(stock, cap, max);
                let cover = (sum(stock, &fill) < cap)
                    .then(|| cover(stock, cap, max))
                    .flatten();
                (fill, cover)
            });
        match cover {
            Some(cover) if !filling => cover.clone(),
            _ => fill.clone(),
        }
    }
}

/// What `take` of each amount of `stock` comes to.
fn sum(stock: &[(u64, usize)], take: &[usize]) -> u64 {
    (stock.iter().zip(take))
        .map(|((amount, _), k)| amount.saturating_mul(*k as u64))
        .fold(0, u64::saturating_add)
}

/// What the `left` largest notes of `stock` come to.
fn largest(stock: &[(u64, usize)], mut left: usize) -> u64 {
    let mut sum = 0u64;
    for &(amount, count) in stock {
        let k = count.min(left);
        sum = sum.saturating_add(amount.saturating_mul(k as u64));
        left -= k;
        if left == 0 {
            break;
        }
    }
    sum
}

/// Of `stock`, amounts (the largest first) and how many notes of
/// each, how many of each make the least sum of `cap` at least in `max`
/// notes at most, the fewest notes among equal sums: none if no `max` of
/// them come to `cap`.
fn cover(stock: &[(u64, usize)], cap: u64, max: usize) -> Option<Vec<usize>> {
    struct Search<'a> {
        stock: &'a [(u64, usize)],
        cap: u64,
        take: Vec<usize>,
        best: Option<(u64, usize, Vec<usize>)>,
        steps: usize,
    }
    impl Search<'_> {
        fn walk(&mut self, i: usize, sum: u64, notes: usize, left: usize) {
            if sum >= self.cap {
                if (self.best.as_ref()).is_none_or(|(s, n, _)| (sum, notes) < (*s, *n)) {
                    self.best = Some((sum, notes, self.take.clone()));
                }
                return;
            }
            if i == self.stock.len() || left == 0 || self.steps == 0 {
                return;
            }
            self.steps -= 1;
            // Out of reach, or no better than an exact one found.
            let reach = sum.saturating_add(largest(&self.stock[i..], left));
            let exact = |(s, n, _): &(u64, usize, Vec<usize>)| *s == self.cap && *n <= notes + 1;
            if reach < self.cap || self.best.as_ref().is_some_and(exact) {
                return;
            }
            let (amount, count) = self.stock[i];
            let need = (self.cap - sum).div_ceil(amount);
            let most = count
                .min(left)
                .min(usize::try_from(need).unwrap_or(usize::MAX));
            for k in (0..=most).rev() {
                self.take[i] = k;
                let sum = sum.saturating_add(amount.saturating_mul(k as u64));
                self.walk(i + 1, sum, notes + k, left - k);
            }
            self.take[i] = 0;
        }
    }
    let mut search = Search {
        stock,
        cap,
        take: vec![0; stock.len()],
        best: None,
        steps: STEPS,
    };
    search.walk(0, 0, 0, max);
    search.best.map(|(_, _, take)| take)
}

/// Of `stock`, as [`cover`] has it, how many of each make the greatest sum
/// of `cap` at most in `max` notes at most, the fewest notes found among
/// equal sums.
pub(crate) fn fill(stock: &[(u64, usize)], cap: u64, max: usize) -> Vec<usize> {
    struct Search<'a> {
        stock: &'a [(u64, usize)],
        cap: u64,
        take: Vec<usize>,
        best: (u64, usize, Vec<usize>),
        steps: usize,
    }
    impl Search<'_> {
        fn walk(&mut self, i: usize, sum: u64, notes: usize, left: usize) {
            let (s, n, _) = &self.best;
            if sum > *s || (sum == *s && notes < *n) {
                self.best = (sum, notes, self.take.clone());
            }
            if sum == self.cap || i == self.stock.len() || left == 0 || self.steps == 0 {
                return;
            }
            self.steps -= 1;
            let reach = sum.saturating_add(largest(&self.stock[i..], left));
            if reach.min(self.cap) <= self.best.0 {
                return;
            }
            let (amount, count) = self.stock[i];
            let fits = (self.cap - sum) / amount;
            let most = count
                .min(left)
                .min(usize::try_from(fits).unwrap_or(usize::MAX));
            for k in (0..=most).rev() {
                self.take[i] = k;
                let sum = sum.saturating_add(amount.saturating_mul(k as u64));
                self.walk(i + 1, sum, notes + k, left - k);
            }
            self.take[i] = 0;
        }
    }
    let mut search = Search {
        stock,
        cap,
        take: vec![0; stock.len()],
        best: (0, 0, vec![0; stock.len()]),
        steps: STEPS,
    };
    search.walk(0, 0, 0, max);
    search.best.2
}

/// Every order of `0..n`, the first of them first.
fn permutations(n: usize) -> Vec<Vec<usize>> {
    fn walk(rest: &mut Vec<usize>, order: &mut Vec<usize>, all: &mut Vec<Vec<usize>>) {
        if rest.is_empty() {
            all.push(order.clone());
            return;
        }
        for k in 0..rest.len() {
            let i = rest.remove(k);
            order.push(i);
            walk(rest, order, all);
            order.pop();
            rest.insert(k, i);
        }
    }
    let mut all = Vec::new();
    walk(&mut (0..n).collect(), &mut Vec::new(), &mut all);
    all
}

/// An owed lock as kept ([`OwedLock`]), to claim its pay branch from.
struct OwedRow {
    keyset: [u8; 32],
    proposal: Vec<u8>,
    certificate: Vec<u8>,
    signatures: Vec<u8>,
    preimage: [u8; 32],
    anchor: Option<Vec<u8>>,
    activation: Option<String>,
    /// The one-time owner it pays, if not the main owner.
    owner: Option<u32>,
}

/// The complete signature kept as the acceptance of the signature lock of
/// `proposal` (`receipt_acceptances`), refused unless it is the terms' key's
/// over the proposal and its SHA256 is the `preimage` the lock was owed by.
fn acceptance_of(
    c: &rusqlite::Connection,
    proposal: &Proposal,
    terms: &SignatureTerms,
    preimage: &[u8; 32],
) -> Result<Signature, Error> {
    use bitcoin::hashes::{sha256, Hash};

    let bad = |why: &str| {
        Error::Invalid(format!(
            "lock {}: its acceptance {why}",
            hex::encode(proposal.id().as_bytes())
        ))
    };
    let bytes: Option<Vec<u8>> = c
        .query_row(
            "SELECT signature FROM receipt_acceptances WHERE id = ?1",
            [proposal.id().as_bytes()],
            |r| r.get(0),
        )
        .optional()?;
    let bytes = bytes.ok_or_else(|| bad("is not kept"))?;
    let signature = <[u8; 64]>::try_from(bytes.as_slice())
        .map(Signature)
        .map_err(|_| bad("is not a complete signature"))?;
    if !terms.pays(&proposal.id(), &signature) {
        return Err(bad("is not its key's over the proposal"));
    }
    if sha256::Hash::hash(&signature.0).to_byte_array() != *preimage {
        return Err(bad("is not what revealed the lock"));
    }
    Ok(signature)
}

/// The owed locks of keyset `?1` a recovery may claim at tip `?2`: unpaid
/// (no note of its pay branch kept), unclaimed, not a lock of the wallet's
/// own (its refund is claimed, not both branches), activated at depth.
const OWED_DUE: &str = "WHERE o.keyset = ?1 AND o.claimed_by IS NULL
    AND a.id IS NOT NULL AND o.anchor IS NOT NULL
    AND a.height + o.depth <= ?2 + 1
    AND NOT EXISTS (SELECT 1 FROM notes n WHERE n.proposal = o.id AND n.branch = 0)
    AND NOT EXISTS (SELECT 1 FROM locks l WHERE l.id = o.id)";

/// The owed locks the recovery `?1` claims.
const OWED_CLAIMED: &str = "WHERE o.claimed_by = ?1";

fn owed_rows(
    c: &rusqlite::Connection,
    filter: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<([u8; 32], OwedRow)>, Error> {
    let mut stmt = c.prepare(&format!(
        "SELECT o.id, o.keyset, o.proposal, o.certificate, o.signatures, o.preimage, o.anchor,
            a.activation
         FROM owed_locks o LEFT JOIN owed_lock_activations a ON a.id = o.id
         {filter} ORDER BY o.id"
    ))?;
    let rows = stmt.query_map(params, |r| {
        Ok((
            r.get(0)?,
            OwedRow {
                keyset: r.get(1)?,
                proposal: r.get(2)?,
                certificate: r.get(3)?,
                signatures: r.get(4)?,
                preimage: r.get(5)?,
                anchor: r.get(6)?,
                activation: r.get(7)?,
                owner: None,
            },
        ))
    })?;
    let mut rows = rows.collect::<Result<Vec<([u8; 32], OwedRow)>, _>>()?;
    for (id, row) in &mut rows {
        row.owner = crate::receive_owners::lock_owner(c, id)?;
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: [u8; 32] = [1; 32];

    /// A deterministic stream of numbers, for the searches' cases.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n.max(1)
        }
    }

    fn slot(id: u8, cap: u64, max: usize) -> ClaimSlot {
        ClaimSlot {
            id: [id; 32],
            keyset: K,
            cap,
            max,
        }
    }

    fn of(amounts: &[u64]) -> Vec<([u8; 32], u64)> {
        amounts.iter().map(|d| (K, *d)).collect()
    }

    fn stock(amounts: &[u64]) -> Vec<(u64, usize)> {
        let mut sorted = amounts.to_vec();
        sorted.sort_unstable_by(|a, b| b.cmp(a));
        let mut stock: Vec<(u64, usize)> = Vec::new();
        for d in sorted {
            match stock.last_mut() {
                Some((last, n)) if *last == d => *n += 1,
                _ => stock.push((d, 1)),
            }
        }
        stock
    }

    /// Each subset of `amounts` of `max` notes at most: its sum and size.
    fn subsets(amounts: &[u64], max: usize) -> impl Iterator<Item = (u64, usize)> + '_ {
        (0u32..1 << amounts.len())
            .filter(move |mask| mask.count_ones() as usize <= max)
            .map(|mask| {
                let sum = (0..amounts.len())
                    .filter(|i| mask >> i & 1 == 1)
                    .map(|i| amounts[i])
                    .sum();
                (sum, mask.count_ones() as usize)
            })
    }

    fn random(rng: &mut Rng, powers: bool, len: usize) -> Vec<u64> {
        (0..len)
            .map(|_| match powers {
                true => 1 << rng.below(8),
                false => 1 + rng.below(100),
            })
            .collect()
    }

    #[test]
    fn a_cover_or_a_fill_is_the_best_any_notes_make() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        for round in 0..3_000 {
            let len = rng.below(12) as usize;
            let amounts = random(&mut rng, round % 2 == 0, len);
            let cap = rng.below(amounts.iter().sum::<u64>() + 40);
            let max = rng.below(len as u64 + 1) as usize;
            let stock = stock(&amounts);
            let case = format!("{amounts:?} cap {cap} max {max}");

            let least = subsets(&amounts, max).filter(|(sum, _)| *sum >= cap).min();
            let covered = cover(&stock, cap, max);
            let covered = covered.map(|take| (sum(&stock, &take), take.iter().sum()));
            assert_eq!(covered, least, "cover of {case}");

            let most = subsets(&amounts, max)
                .filter(|(sum, _)| *sum <= cap)
                .map(|(sum, _)| sum)
                .max();
            let take = fill(&stock, cap, max);
            assert!(take.iter().zip(&stock).all(|(k, (_, n))| k <= n), "{case}");
            assert!(take.iter().sum::<usize>() <= max, "{case}");
            assert_eq!(Some(sum(&stock, &take)), most, "fill of {case}");
        }
    }

    /// The most `slots` recover of `amounts` in all, each note to one of
    /// them or none.
    fn best(amounts: &[u64], slots: &[ClaimSlot]) -> u64 {
        let ways = (slots.len() + 1).pow(amounts.len() as u32);
        let mut best = 0;
        for mut way in 0..ways {
            let mut sums = vec![(0u64, 0usize); slots.len()];
            for d in amounts {
                let to = way % (slots.len() + 1);
                way /= slots.len() + 1;
                if to > 0 {
                    sums[to - 1].0 += d;
                    sums[to - 1].1 += 1;
                }
            }
            if sums.iter().zip(slots).any(|((_, n), s)| *n > s.max) {
                continue;
            }
            let total = sums
                .iter()
                .zip(slots)
                .map(|((sum, _), s)| (*sum).min(s.cap));
            best = best.max(total.sum());
        }
        best
    }

    #[test]
    fn contracts_sharing_notes_recover_the_most_they_can_together() {
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        let mut short = Vec::new();
        for round in 0..1_500 {
            let len = 2 + rng.below(6) as usize;
            let amounts = random(&mut rng, round % 3 != 0, len);
            let total: u64 = amounts.iter().sum();
            let slots: Vec<_> = (0..2 + rng.below(2) as u8)
                .map(|id| slot(id, 1 + rng.below(total), 1 + rng.below(len as u64) as usize))
                .collect();
            if slots.len() == 3 && len > 6 {
                continue;
            }
            let got: u64 = ClaimSlot::recoverable(&slots, &of(&amounts)).iter().sum();
            let best = best(&amounts, &slots);
            assert!(got <= best);
            if got < best {
                short.push(format!("{amounts:?} {slots:?}: {got} of {best}"));
            }
        }
        assert!(
            short.is_empty(),
            "{} short: {:#?}",
            short.len(),
            &short[..short.len().min(5)]
        );
    }

    #[test]
    fn two_contracts_split_notes_so_that_neither_wastes_what_the_other_needs() {
        let notes = of(&[16, 8, 8, 8, 4, 2, 1, 1]);
        let slots = [slot(1, 25, 3), slot(2, 23, 3)];
        let got = ClaimSlot::recoverable(&slots, &notes);
        assert_eq!(got.iter().sum::<u64>(), 46, "{got:?}");
    }

    #[test]
    fn a_contract_alone_claims_a_note_beyond_its_cap_for_its_cap() {
        // 64 + 4 + 4 recover all 70, 2 sat lost: better than 68.
        let notes = of(&[64, 32, 4, 4]);
        let plan = allocate(&notes, &[slot(1, 70, 32)]);
        assert_eq!(plan, [vec![0, 2, 3]]);
        assert_eq!(ClaimSlot::recoverable(&[slot(1, 70, 32)], &notes), [70]);
        // One note larger than the cap: the cap, of it.
        assert_eq!(ClaimSlot::recoverable(&[slot(1, 50, 32)], &of(&[64])), [50]);
        // As many as it may hold, the largest.
        let plan = allocate(&of(&[64, 32, 4]), &[slot(1, 1_000, 2)]);
        assert_eq!(plan, [vec![0, 1]]);
    }

    #[test]
    fn the_contract_asserting_first_is_served_first_of_too_few_notes() {
        let notes = of(&[4_096, 1_024]);
        let slots = [slot(1, 4_096, 32), slot(2, 4_096, 32)];
        assert_eq!(ClaimSlot::recoverable(&slots, &notes), [4_096, 1_024]);
        let reversed = [slot(2, 4_096, 32), slot(1, 4_096, 32)];
        assert_eq!(ClaimSlot::recoverable(&reversed, &notes), [4_096, 1_024]);
        // Rather all of a note to the second than its excess lost.
        let notes = of(&[4_096, 4_096]);
        let slots = [slot(1, 3_000, 32), slot(2, 5_000, 32)];
        assert_eq!(ClaimSlot::recoverable(&slots, &notes), [3_000, 4_096]);
    }

    #[test]
    fn a_contract_claims_notes_of_its_keyset_only() {
        let other = [2; 32];
        let notes = vec![(other, 4_096), (K, 512), (other, 1_024)];
        let slots = [
            slot(1, 4_096, 32),
            ClaimSlot {
                keyset: other,
                ..slot(2, 4_096, 32)
            },
        ];
        assert_eq!(ClaimSlot::recoverable(&slots, &notes), [512, 4_096]);
        assert_eq!(allocate(&notes, &slots), [vec![1], vec![0]]);
        assert!(ClaimSlot::recoverable(&[], &notes).is_empty());
        assert_eq!(ClaimSlot::recoverable(&slots[..1], &[]), [0]);
    }

    #[test]
    fn many_contracts_and_notes_are_shared_out_promptly() {
        let mut rng = Rng(0xdead_beef_cafe_f00d);
        let amounts = random(&mut rng, false, 300);
        let slots: Vec<_> = (0..8)
            .map(|id| slot(id, 1_000 + rng.below(5_000), 32))
            .collect();
        let started = std::time::Instant::now();
        let got = ClaimSlot::recoverable(&slots[..4], &of(&amounts));
        assert!(got.iter().all(|g| *g > 0));
        let got = ClaimSlot::recoverable(&slots, &of(&amounts));
        assert!(got.iter().all(|g| *g > 0));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }
}
