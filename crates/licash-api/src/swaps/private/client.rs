use super::{capability, Authorized, Challenge, Deposit, Proof, MAX_OUTPUTS, MIN_OUTPUTS};
use crate::{swaps::SplitPayment, Hex, Problem};
use licash::{
    address::{self, Address, Ephemeral},
    amount::Msat,
    claim::Branch,
    crypto::{random_scalar, schnorr_sign, Point, ScalarBytes, Signature},
    note::{Derivation, Keyset},
    spend::{Output, ProposalId},
    value::{self, Opening, RANGE_BITS},
};

/// The payer's side of a confidential split: one fresh ephemeral secret, the
/// note amounts and the openings, none of which leave this value except as
/// masked outputs and proofs. Whoever holds [`Client::secret`] can rebuild
/// everything here and read every provider's capability.
pub struct Client {
    keys: Keyset,
    ephemeral: Ephemeral,
    secret: ScalarBytes,
    notes: Vec<Derivation>,
    outputs: Vec<Output>,
    providers: Vec<Address>,
    deposit: Deposit,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("private::Client(..)")
    }
}

impl Client {
    /// Plan from advertised Bitcoin payout values in sats. Require every
    /// provider to support this protocol before sending anything to ingress.
    pub fn from_offers(
        keys: &Keyset,
        hub: Address,
        point: Point,
        refund: [u8; 32],
        blocks: u32,
        ingress: &crate::swaps::Info,
        payouts: &[(&crate::swaps::Info, u64)],
    ) -> Result<Self, Problem> {
        let supports = |info: &crate::swaps::Info| {
            info.features.iter().any(|f| f == super::FEATURE) && info.hub(&hub).is_some()
        };
        if !supports(ingress) || ingress.deposits.is_none() {
            return Err(Problem::invalid("private deposits unavailable"));
        }
        let mut payments = Vec::new();
        for &(provider, value) in payouts {
            let chain = provider
                .chain
                .as_ref()
                .filter(|terms| {
                    supports(provider)
                        && provider.address != ingress.address
                        && (terms.min..=terms.max).contains(&value)
                        && terms.margin < blocks
                })
                .ok_or_else(|| Problem::invalid("private payout unavailable"))?;
            payments.push(SplitPayment {
                address: provider.address,
                amount: chain.pays(value).sat_ceil(),
            });
        }
        Self::new(keys, hub, point, refund, blocks, &payments)
    }

    /// Build from already checked providers and amounts including fees.
    pub fn new(
        keys: &Keyset,
        hub: Address,
        point: Point,
        refund: [u8; 32],
        blocks: u32,
        payments: &[SplitPayment],
    ) -> Result<Self, Problem> {
        let secret = ScalarBytes::from_scalar(&random_scalar());
        Self::from_secret(secret, keys, hub, point, refund, blocks, payments)
    }

    /// Rebuilds a split from the ephemeral secret [`Client::secret`] returned.
    /// The same arguments give the same outputs, so a reloaded client proves
    /// and authorizes what the first one planned.
    pub fn from_secret(
        secret: ScalarBytes,
        keys: &Keyset,
        hub: Address,
        point: Point,
        refund: [u8; 32],
        blocks: u32,
        payments: &[SplitPayment],
    ) -> Result<Self, Problem> {
        if blocks == 0 {
            return Err(Problem::invalid("a private split needs a lock window"));
        }
        let amounts = split_notes(&hub, payments)?;
        let ephemeral = Ephemeral::from_scalar(secret.to_scalar()?)?;
        let notes = amounts
            .iter()
            .enumerate()
            .map(|(i, (to, amount))| ephemeral.derive(to, *amount, Branch::Pay, i))
            .collect::<Result<Vec<_>, _>>()?;
        let outputs = notes
            .iter()
            .map(|d| Output::from_derivation(keys, d))
            .collect::<Result<Vec<_>, _>>()?;
        let sats = payments.iter().map(|p| p.amount).sum();
        let mut deposit = Deposit {
            hub,
            point,
            refund: Hex(refund.to_vec()),
            blocks,
            amount: sats,
            ephemeral: ephemeral.public(),
            keyset: Hex(keys.id().to_vec()),
            outputs: outputs.iter().map(|o| Hex(o.to_bytes())).collect(),
            signature: Signature([0; 64]),
        };
        deposit.signature = schnorr_sign(&secret.to_scalar()?, &deposit.id()?)?;
        deposit.validate()?;
        let providers = payments.iter().map(|p| p.address).collect();
        Ok(Self {
            keys: keys.clone(),
            ephemeral,
            secret,
            notes,
            outputs,
            providers,
            deposit,
        })
    }

    /// The ephemeral secret to keep so the split survives a restart. It is
    /// the only secret of the client and must never be sent anywhere.
    pub fn secret(&self) -> ScalarBytes {
        self.secret
    }

    pub fn plan(&self) -> &Deposit {
        &self.deposit
    }

    /// The range and balance proofs of the hub's challenge, only if the
    /// challenge is this split's lock and the proofs check out.
    pub fn prove(&self, challenge: &Challenge) -> Result<Proof, Problem> {
        let proposal = challenge.proposal()?;
        if proposal.keyset_id() != self.keys.id() {
            return Err(Problem::invalid("challenge for another keyset"));
        }
        if proposal.ephemeral() != self.deposit.ephemeral {
            return Err(Problem::invalid("challenge for another ephemeral key"));
        }
        let lock = proposal
            .lock()
            .ok_or_else(|| Problem::invalid("challenge without a lock"))?;
        if lock.terms().point().map(|t| *t.point()) != Some(self.deposit.point) {
            return Err(Problem::invalid("challenge for another point"));
        }
        if lock.refund().len() != 1 {
            return Err(Problem::invalid("challenge needs exactly one refund"));
        }
        if proposal.inputs().len() != 1 {
            return Err(Problem::invalid("challenge needs exactly one input"));
        }
        if proposal.outputs() != self.outputs {
            return Err(Problem::invalid("challenge outputs differ from the plan"));
        }

        let id = proposal.id();
        let ctx = id.as_bytes();
        let ks = self.keys.value();
        let openings: Vec<Opening> = self.notes.iter().map(|d| d.opening().clone()).collect();
        let ranges = openings
            .iter()
            .enumerate()
            .map(|(i, opening)| {
                value::range_prove(ks, ctx, address::index(Branch::Pay, i)?, opening)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let balance = value::balance_prove(
            ks,
            ctx,
            0,
            &[challenge.d],
            &[challenge.rho.to_scalar()?],
            &openings,
            proposal.fee().msat(),
        )?;
        for (i, (output, range)) in self.outputs.iter().zip(&ranges).enumerate() {
            value::range_verify(
                ks,
                ctx,
                address::index(Branch::Pay, i)?,
                &output.commitment(),
                range,
            )?;
        }
        let commitments: Vec<Point> = self.outputs.iter().map(Output::commitment).collect();
        value::balance_verify(
            ks,
            ctx,
            0,
            &[challenge.d],
            &commitments,
            proposal.fee().msat(),
            &balance,
        )?;
        Ok(Proof {
            lock: Hex(ctx.to_vec()),
            ranges,
            balance,
        })
    }

    /// `request` with the capability only `provider` (and this client) can
    /// compute for `lock`. Refuses anyone who is not a recipient.
    pub fn authorize<T>(
        &self,
        provider: &Address,
        lock: &ProposalId,
        request: T,
    ) -> Result<Authorized<T>, Problem> {
        if !self.providers.contains(provider) {
            return Err(Problem::invalid("not a recipient of this split"));
        }
        let shared = self.ephemeral.shared(provider)?;
        Ok(Authorized {
            key: Hex(capability(&shared, lock).to_vec()),
            request,
        })
    }
}

/// One note per recipient, then the largest note halved until there are
/// enough outputs to hide how many recipients there are.
fn split_notes(hub: &Address, payments: &[SplitPayment]) -> Result<Vec<(Address, Msat)>, Problem> {
    if payments.is_empty() || payments.len() > MAX_OUTPUTS {
        return Err(Problem::invalid("one to eight recipients"));
    }
    let mut notes = Vec::with_capacity(MAX_OUTPUTS);
    let mut total = Msat::ZERO;
    for (i, payment) in payments.iter().enumerate() {
        if payment.address == *hub {
            return Err(Problem::invalid("a recipient is the deposit's own hub"));
        }
        if payments[..i].iter().any(|p| p.address == payment.address) {
            return Err(Problem::invalid("recipients must be distinct"));
        }
        let amount = Msat::from_sat(payment.amount)
            .filter(|a| !a.is_zero())
            .ok_or_else(|| Problem::invalid("each amount is a positive number of sats"))?;
        total = total
            .checked_add(amount)
            .ok_or_else(|| Problem::invalid("the total overflows"))?;
        notes.push((payment.address, amount));
    }
    if total.msat() >> RANGE_BITS != 0 {
        return Err(Problem::invalid("the total is too large"));
    }
    while notes.len() < MIN_OUTPUTS {
        let (largest, _) = notes
            .iter()
            .enumerate()
            .max_by_key(|(i, (_, amount))| (amount.msat(), std::cmp::Reverse(*i)))
            .ok_or_else(|| Problem::invalid("one to eight recipients"))?;
        let (to, amount) = notes[largest];
        let half = Msat::from_msat(amount.msat() / 2);
        let rest = Msat::from_msat(amount.msat() - half.msat());
        if half.is_zero() {
            return Err(Problem::invalid("an amount is too small to split"));
        }
        notes[largest] = (to, half);
        notes.insert(largest + 1, (to, rest));
    }
    Ok(notes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use licash::{
        address::OwnerKeys,
        note::{IssuerKeys, Note},
        spend::{ChainProfile, PointTerms, Proposal, TimedLock},
    };

    const HUB_SEED: u8 = 0x10;

    fn address(seed: u8) -> Address {
        OwnerKeys::from_seed(&[seed; 32]).unwrap().address()
    }

    fn pay(seed: u8, amount: u64) -> SplitPayment {
        SplitPayment {
            address: address(seed),
            amount,
        }
    }

    fn point() -> Point {
        Point::from_projective(&licash::crypto::generator_mul(&random_scalar()))
    }

    fn client(keys: &IssuerKeys, payments: &[SplitPayment]) -> Result<Client, Problem> {
        Client::new(
            keys.keyset(),
            address(HUB_SEED),
            point(),
            [7; 32],
            144,
            payments,
        )
    }

    fn three() -> Vec<SplitPayment> {
        vec![pay(1, 10), pay(2, 17), pay(3, 23)]
    }

    struct Setup {
        keys: IssuerKeys,
        client: Client,
        point: Point,
    }

    fn setup(payments: &[SplitPayment]) -> Setup {
        let keys = IssuerKeys::random();
        let point = point();
        let client = Client::new(
            keys.keyset(),
            address(HUB_SEED),
            point,
            [7; 32],
            144,
            payments,
        )
        .unwrap();
        Setup {
            keys,
            client,
            point,
        }
    }

    fn challenge(s: &Setup, ephemeral: Point, point: Point, extra_msat: u64) -> Challenge {
        let ks = s.keys.keyset();
        let total: u64 = s.client.notes.iter().map(|n| n.amount().msat()).sum();
        let fee = Msat::from_msat(10);
        let lock_fee = Msat::from_msat(5);
        let funding = total + fee.msat() + extra_msat;
        let owner = OwnerKeys::from_seed(&[9; 32]).unwrap();
        let payer = Ephemeral::random();
        let input = payer
            .derive(&owner.address(), Msat::from_msat(funding), Branch::Pay, 0)
            .unwrap();
        let ctx = [3; 32];
        let issued = s
            .keys
            .value()
            .issue(&ctx, 0, &input.commitment(ks))
            .unwrap();
        let note = Note::new(ks, input.opening(), ctx, 0, issued).unwrap();
        let refund = payer
            .derive(
                &owner.address(),
                Msat::from_msat(funding - lock_fee.msat()),
                Branch::Refund,
                0,
            )
            .unwrap();
        let terms =
            PointTerms::new(ChainProfile::Core30DefaultRegtest, [5; 32], 1000, 6, point).unwrap();
        let lock = TimedLock::new(
            terms,
            vec![Output::from_derivation(ks, &refund).unwrap()],
            lock_fee,
        )
        .unwrap();
        let proposal = Proposal::new(
            ks,
            vec![note.message().clone()],
            ephemeral,
            s.client.outputs.clone(),
            fee,
            Some(lock),
        )
        .unwrap();
        let (shown, rho) = value::show(
            ks.value(),
            proposal.id().as_bytes(),
            0,
            &note.to_value().unwrap(),
        )
        .unwrap();
        Challenge {
            body: Hex(proposal.commitment_bytes()),
            d: shown.d,
            rho: ScalarBytes::from_scalar(&rho),
        }
    }

    fn honest(s: &Setup) -> Challenge {
        challenge(s, s.client.plan().ephemeral, s.point, 0)
    }

    #[test]
    fn a_single_recipient_is_split_into_three_notes_that_add_up() {
        let keys = IssuerKeys::random();
        let client = client(&keys, &[pay(1, 1)]).unwrap();
        let plan = client.plan();
        assert_eq!(plan.payments().unwrap().len(), 3);
        assert_eq!(plan.amount, 1);
        let msat: Vec<u64> = client.notes.iter().map(|n| n.amount().msat()).collect();
        assert_eq!(msat.iter().sum::<u64>(), 1000);
        assert!(msat.iter().all(|m| *m > 0));
        assert_eq!(client.providers, [address(1)]);
        plan.validate().unwrap();
    }

    #[test]
    fn two_recipients_split_only_the_largest_and_eight_are_kept_as_they_are() {
        let keys = IssuerKeys::random();
        let client = client(&keys, &[pay(1, 3), pay(2, 9)]).unwrap();
        let msat: Vec<u64> = client.notes.iter().map(|n| n.amount().msat()).collect();
        assert_eq!(msat, [3000, 4500, 4500]);

        let eight: Vec<_> = (1..=8).map(|i| pay(i, i as u64)).collect();
        let client = super::Client::new(
            keys.keyset(),
            address(HUB_SEED),
            point(),
            [7; 32],
            144,
            &eight,
        )
        .unwrap();
        assert_eq!(client.plan().outputs.len(), 8);
        client.plan().validate().unwrap();
    }

    #[test]
    fn recipients_and_amounts_are_checked() {
        let keys = IssuerKeys::random();
        let nine: Vec<_> = (1..=9).map(|i| pay(i, 1)).collect();
        for bad in [
            vec![],
            nine,
            vec![pay(1, 0)],
            vec![pay(1, 5), pay(1, 6)],
            vec![pay(HUB_SEED, 5)],
            vec![pay(1, u64::MAX)],
            vec![pay(1, u64::MAX / 1000)],
            vec![pay(1, u64::MAX / 2000), pay(2, u64::MAX / 2000)],
        ] {
            assert!(client(&keys, &bad).is_err(), "{bad:?}");
        }
        let zero_window = Client::new(
            keys.keyset(),
            address(HUB_SEED),
            point(),
            [7; 32],
            0,
            &three(),
        );
        assert!(zero_window.is_err());
    }

    #[test]
    fn the_wire_has_no_openings_or_secrets() {
        let s = setup(&three());
        let plan = serde_json::to_string(s.client.plan()).unwrap();
        let proof = serde_json::to_string(&s.client.prove(&honest(&s)).unwrap()).unwrap();
        let secret = hex::encode(s.client.secret().0);
        assert!(!plan.contains(&secret) && !proof.contains(&secret));
        for note in &s.client.notes {
            let blinding = hex::encode(note.blinding().0);
            assert!(!plan.contains(&blinding) && !proof.contains(&blinding));
        }
        assert!(!format!("{:?}", s.client).contains(&secret));
    }

    #[test]
    fn a_reloaded_secret_rebuilds_the_same_split() {
        let s = setup(&[pay(1, 4), pay(2, 6)]);
        let again = Client::from_secret(
            s.client.secret(),
            s.keys.keyset(),
            address(HUB_SEED),
            s.point,
            [7; 32],
            144,
            &[pay(1, 4), pay(2, 6)],
        )
        .unwrap();
        assert_eq!(again.plan().id().unwrap(), s.client.plan().id().unwrap());
        assert_eq!(again.plan().outputs, s.client.plan().outputs);
        again.plan().validate().unwrap();
        again.prove(&honest(&s)).unwrap();
        let other = Client::from_secret(
            ScalarBytes::from_scalar(&random_scalar()),
            s.keys.keyset(),
            address(HUB_SEED),
            s.point,
            [7; 32],
            144,
            &[pay(1, 4), pay(2, 6)],
        )
        .unwrap();
        assert_ne!(other.plan().outputs, s.client.plan().outputs);
        let zero = Client::from_secret(
            ScalarBytes([0; 32]),
            s.keys.keyset(),
            address(HUB_SEED),
            s.point,
            [7; 32],
            144,
            &three(),
        );
        assert!(zero.is_err());
    }

    #[test]
    fn an_honest_challenge_gets_a_proof_for_every_note() {
        let s = setup(&three());
        let proof = s.client.prove(&honest(&s)).unwrap();
        let proposal = honest(&s).proposal().unwrap();
        assert_eq!(proof.ranges.len(), 3);
        assert_eq!(proof.lock.0.len(), 32);
        assert_eq!(proposal.outputs(), s.client.outputs);
    }

    #[test]
    fn challenges_that_do_not_match_the_plan_get_no_proof() {
        let s = setup(&three());
        let mut cases = vec![
            challenge(&s, Ephemeral::random().public(), s.point, 0),
            challenge(&s, s.client.plan().ephemeral, point(), 0),
            challenge(&s, s.client.plan().ephemeral, s.point, 1),
        ];
        let mut tampered = honest(&s);
        tampered.rho = ScalarBytes::from_scalar(&random_scalar());
        cases.push(tampered);
        let mut bad_d = honest(&s);
        bad_d.d = point();
        cases.push(bad_d);
        let mut garbage = honest(&s);
        garbage.body = Hex(vec![1, 2, 3]);
        cases.push(garbage);
        for (i, case) in cases.iter().enumerate() {
            assert!(s.client.prove(case).is_err(), "case {i}");
        }

        let other = setup(&three());
        let foreign_keys = challenge(&other, other.client.plan().ephemeral, other.point, 0);
        assert!(s.client.prove(&foreign_keys).is_err());
        let same_plan_other_keys = Client::new(
            other.keys.keyset(),
            address(HUB_SEED),
            s.point,
            [7; 32],
            144,
            &three(),
        )
        .unwrap();
        assert!(same_plan_other_keys.prove(&honest(&s)).is_err());
    }

    #[test]
    fn only_recipients_get_a_capability_and_each_gets_their_own() {
        let s = setup(&three());
        let lock = ProposalId::from_bytes([4; 32]);
        let first = s.client.authorize(&address(1), &lock, "a").unwrap();
        let second = s.client.authorize(&address(2), &lock, "b").unwrap();
        assert_ne!(first.key, second.key);
        assert_eq!(first.request, "a");
        let scan = OwnerKeys::from_seed(&[1; 32]).unwrap();
        let shared = scan.scan_key().shared(&s.client.plan().ephemeral).unwrap();
        assert_eq!(first.capability().unwrap(), capability(&shared, &lock));
        let elsewhere = s
            .client
            .authorize(&address(1), &ProposalId::from_bytes([5; 32]), "a")
            .unwrap();
        assert_ne!(first.key, elsewhere.key);
        for stranger in [address(HUB_SEED), address(99)] {
            assert!(s.client.authorize(&stranger, &lock, ()).is_err());
        }
    }
}
