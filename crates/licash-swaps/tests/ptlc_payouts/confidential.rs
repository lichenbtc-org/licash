//! One exact ingress input, one aggregate refund, three private payment outputs.

use super::*;
use licash::{
    address::{self, Address, Ephemeral, OwnerKeys},
    authorization::{Authorization, SignedProposal},
    claim::Branch,
    crypto::tagged_hash,
    note::{Derivation, Keyset, Note},
    spend::{Output, PointTerms, Proposal, SpendWitness, TimedLock},
    value::{self, BalanceProof, Opening, RangeProof, Shown},
};

struct Split {
    ephemeral: Ephemeral,
    payments: Vec<Derivation>,
}

struct Plan {
    public: Point,
    outputs: Vec<Output>,
}

struct Challenge {
    proposal: Proposal,
    d: Point,
    rho: ScalarBytes,
}

struct Proof {
    ranges: Vec<RangeProof>,
    balance: BalanceProof,
}

impl Split {
    fn new(payments: &[(Address, Msat)]) -> Self {
        let ephemeral = Ephemeral::random();
        let payments = payments
            .iter()
            .enumerate()
            .map(|(i, (to, amount))| ephemeral.derive(to, *amount, Branch::Pay, i).unwrap())
            .collect();
        Self {
            ephemeral,
            payments,
        }
    }

    fn plan(&self, keys: &Keyset) -> Plan {
        Plan {
            public: self.ephemeral.public(),
            outputs: self
                .payments
                .iter()
                .map(|d| Output::from_derivation(keys, d).unwrap())
                .collect(),
        }
    }

    fn prove(&self, keys: &Keyset, challenge: &Challenge) -> Proof {
        let p = &challenge.proposal;
        assert_eq!(p.ephemeral(), self.ephemeral.public());
        assert_eq!(p.outputs(), self.plan(keys).outputs);
        let id = p.id();
        let ctx = id.as_bytes();
        let openings: Vec<Opening> = self.payments.iter().map(|d| d.opening().clone()).collect();
        let ranges = openings
            .iter()
            .enumerate()
            .map(|(i, opening)| {
                value::range_prove(
                    keys.value(),
                    ctx,
                    address::index(Branch::Pay, i).unwrap(),
                    opening,
                )
                .unwrap()
            })
            .collect();
        let balance = value::balance_prove(
            keys.value(),
            ctx,
            0,
            &[challenge.d],
            &[challenge.rho.to_scalar().unwrap()],
            &openings,
            p.fee().msat(),
        )
        .unwrap();
        Proof { ranges, balance }
    }
}

struct Ingress {
    owner: OwnerKeys,
    input: Derivation,
    refund: Derivation,
    shown: Shown,
    challenge: Challenge,
}

impl Ingress {
    fn prepare(net: &Net, keys: &Keyset, plan: Plan, total: Msat) -> Self {
        let hub = net.hub(A);
        let fees = hub.info().policy.fees();
        let fee = fees.locking().due(plan.outputs.len());
        let refund_fee = fees.refunding().due(1);
        let owner = OwnerKeys::from_seed(&[0x31; 32]).unwrap();
        let payment = net.pay_msat(A, &owner.address(), total + fee);
        let (signed, unlock) = payment.decode(|id| hub.keyset(id)).unwrap();
        let input = owner
            .scan_key()
            .receive(keys, signed.proposal())
            .unwrap()
            .remove(0)
            .derivation;
        let note = signed
            .open_granted_output(keys, 0, &input, &unlock)
            .unwrap();
        let refund = owner
            .scan_key()
            .derive(&plan.public, note.amount() - refund_fee, Branch::Refund, 0)
            .unwrap();
        let terms = PointTerms::new(
            ChainProfile::Core30DefaultRegtest,
            hub.checkpoint().unwrap().commitment(),
            net.view(A).height() + hub.info().policy.timing.window / 2,
            TIMED.min_depth,
            point(),
        )
        .unwrap();
        let lock = TimedLock::new(
            terms,
            vec![Output::from_derivation(keys, &refund).unwrap()],
            refund_fee,
        )
        .unwrap();
        let proposal = Proposal::new(
            keys,
            vec![note.message().clone()],
            plan.public,
            plan.outputs,
            fee,
            Some(lock),
        )
        .unwrap();
        let (shown, rho) = value::show(
            keys.value(),
            proposal.id().as_bytes(),
            0,
            &note.to_value().unwrap(),
        )
        .unwrap();
        let challenge = Challenge {
            proposal,
            d: shown.d,
            rho: ScalarBytes::from_scalar(&rho),
        };
        Self {
            owner,
            input,
            refund,
            shown,
            challenge,
        }
    }

    fn authorize(
        &self,
        keys: &Keyset,
        proof: Proof,
    ) -> Result<(SignedProposal, SpendWitness), licash::Error> {
        let p = &self.challenge.proposal;
        let id = p.id();
        let ctx = id.as_bytes();
        let ks = keys.value();
        let ds = [self.shown.d];
        let cs: Vec<_> = p.outputs().iter().map(Output::commitment).collect();
        if cs.len() != proof.ranges.len() {
            return Err(licash::Error::Protocol(
                "one range proof per payment".into(),
            ));
        }
        for (i, (c, range)) in cs.iter().zip(&proof.ranges).enumerate() {
            value::range_verify(ks, ctx, address::index(Branch::Pay, i)?, c, range)?;
        }
        value::balance_verify(ks, ctx, 0, &ds, &cs, p.fee().msat(), &proof.balance)?;

        let mut range = proof.ranges;
        range.push(value::range_prove(
            ks,
            ctx,
            address::index(Branch::Refund, 0)?,
            self.refund.opening(),
        )?);
        let refund = value::balance_prove(
            ks,
            ctx,
            1,
            &ds,
            &[self.challenge.rho.to_scalar()?],
            std::slice::from_ref(self.refund.opening()),
            p.lock().unwrap().fee().msat(),
        )?;
        let witness = SpendWitness {
            shown: vec![self.shown],
            range,
            balance: vec![proof.balance, refund],
        };
        let secret = self
            .input
            .ownership()
            .owner_secret(self.owner.spend_secret())?;
        let signed = SignedProposal::sign(keys, p.clone(), Authorization::Plain, &[secret])?;
        Ok((signed, witness))
    }
}

fn lock_split(net: &Net, payments: &[(Address, Msat)]) -> (Proposal, OwnerKeys, Ephemeral) {
    let hub = net.hub(A);
    let keys = &hub.info().keysets[0];
    let client = Split::new(payments);
    let total = payments.iter().map(|(_, amount)| *amount).sum();
    let ingress = Ingress::prepare(net, keys, client.plan(keys), total);
    let proof = client.prove(keys, &ingress.challenge);
    let (signed, witness) = ingress.authorize(keys, proof).unwrap();
    let p = signed.proposal();
    let seen = ingress.owner.scan_key().receive(keys, p).unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].branch, Branch::Refund);
    hub.lock(&signed, &witness).unwrap().verify(keys).unwrap();
    (p.clone(), ingress.owner, client.ephemeral)
}

const VALUES: [u64; 3] = [1000, 1700, 2300];
const PROVIDER_SEEDS: [u8; 3] = [0x50, 0x51, 0x52];

fn check_status_access(
    eco: &Eco,
    seed: u8,
    p: &Proposal,
    ingress: &OwnerKeys,
    client: &Ephemeral,
    other: &Address,
) {
    let id = p.id();
    let status_key = |shared: [u8; 32]| {
        tagged_hash("licash/experiment/payout/status", &[&shared, id.as_bytes()])
    };
    let provider = OwnerKeys::from_seed(&[seed; 32]).unwrap();
    assert_eq!(provider.address(), eco.provider().wallet().address());
    let expected = status_key(provider.scan_key().shared(&p.ephemeral()).unwrap());
    let private_status = |key| {
        if key != expected {
            return None;
        }
        eco.provider().payout(&id).unwrap()
    };
    let mine = status_key(client.shared(&provider.address()).unwrap());
    assert_eq!(private_status(mine), eco.provider().payout(&id).unwrap());
    assert_eq!(private_status(*id.as_bytes()), None);
    assert_eq!(
        private_status(status_key(client.shared(other).unwrap())),
        None
    );
    let refund_key = status_key(ingress.scan_key().shared(&p.ephemeral()).unwrap());
    assert_eq!(private_status(refund_key), None);
}

#[tokio::test]
async fn three_providers_collect_their_own_shares_of_one_confidential_lock() {
    let net = Net::new();
    net.start_timed(A, FEE, TIMED);
    net.open_point_locks(A);
    let mut providers = Vec::new();
    for seed in PROVIDER_SEEDS {
        providers.push(Eco::at(net.clone(), STOCK, TERMS, seed).await);
    }
    let payments: Vec<_> = providers
        .iter()
        .zip(VALUES)
        .map(|(eco, value)| (eco.provider().wallet().address(), TERMS.pays(value)))
        .collect();
    let (proposal, ingress, client) = lock_split(&net, &payments);
    let id = proposal.id();
    let mut claims = Vec::new();
    for (i, eco) in providers.iter().enumerate() {
        net.mine(A, 2, None);
        protect(eco);
        let key = SecretKey::from_slice(&[i as u8 + 3; 32]).unwrap();
        let mut ask = request(eco, &id, &key);
        ask.value = VALUES[i];
        eco.provider()
            .take_ptlc_payout(&ask, &eco.pool)
            .await
            .unwrap();
        eco.pool.mine();
        eco.follow().await;
        let coin = funded_after(eco, id, key).await;
        let adaptor = sign(eco, &coin, &coin.tx).await;
        let claim = coin.spend(&coin.tx).complete(&adaptor, &SCALAR).unwrap();
        assert_eq!(claim.input[0].witness.len(), 1);
        claims.push(claim);

        // The current payout status handler only asks for the shared lock id.
        let status = eco.provider().payout(&id).unwrap().unwrap();
        assert_eq!(status.value, VALUES[i]);
        assert_eq!(status.funding.unwrap().txid, coin.funding.txid.to_string());
        check_status_access(
            eco,
            PROVIDER_SEEDS[i],
            &proposal,
            &ingress,
            &client,
            &payments[(i + 1) % payments.len()].0,
        );
    }
    assert_eq!(revealed_at_hub(&providers[0], &id), None);
    for (eco, claim) in providers.iter().zip(claims) {
        eco.pool.broadcast(&claim).await.unwrap();
        assert_eq!(eco.pool.mine(), [claim]);
        eco.follow().await;
        assert_eq!(revealed_at_hub(eco, &id), Some(SCALAR));
        assert_eq!(eco.stage(), Stage::Done);
    }
    for (eco, (_, amount)) in providers.iter().zip(payments) {
        assert_eq!(eco.provider_held(), amount);
    }
    assert!(net.hub(A).refund(&id).is_err());
}

fn fixture() -> (Arc<Net>, [(Address, Msat); 3]) {
    let net = Net::new();
    net.start_per_note(A, FEE, 100);
    net.open_point_locks(A);
    let payments = std::array::from_fn(|i| {
        let owner = OwnerKeys::from_seed(&[PROVIDER_SEEDS[i]; 32]).unwrap();
        (owner.address(), TERMS.pays(VALUES[i]))
    });
    (net, payments)
}

#[test]
fn ingress_recovers_one_note_after_expiry_without_the_client() {
    let (net, payments) = fixture();
    let hub = net.hub(A);
    let keys = &hub.info().keysets[0];
    let (p, owner, _) = lock_split(&net, &payments);
    let id = p.id();
    assert!(hub.refund(&id).is_err());
    let terms = p.lock().unwrap().terms().point().unwrap();
    net.mine(
        A,
        terms.expiry() + terms.depth() - net.view(A).height(),
        None,
    );
    let issued = hub.refund(&id).unwrap();
    assert_eq!(issued.len(), 1);
    let refund = owner.scan_key().receive(keys, &p).unwrap().remove(0);
    let note = Note::new(
        keys,
        refund.derivation.opening(),
        *id.as_bytes(),
        address::index(Branch::Refund, 0).unwrap(),
        issued[0],
    )
    .unwrap();
    let total: Msat = payments.iter().map(|(_, amount)| *amount).sum();
    assert_eq!(note.amount(), total + p.fee() - p.lock().unwrap().fee());
    assert!(hub.settle(&id, &SCALAR).is_err());
}

#[test]
fn ingress_refuses_even_one_extra_millisatoshi_and_misplaced_range_proofs() {
    let (net, payments) = fixture();
    let keys = &net.hub(A).info().keysets[0];
    let client = Split::new(&payments);
    let total: Msat = payments.iter().map(|(_, amount)| *amount).sum();
    let short = Ingress::prepare(&net, keys, client.plan(keys), total - Msat::from_msat(1));
    assert!(matches!(
        short.authorize(keys, client.prove(keys, &short.challenge)),
        Err(licash::Error::BadDleq)
    ));
    let client = Split::new(&payments);
    let ingress = Ingress::prepare(&net, keys, client.plan(keys), total);
    let mut proof = client.prove(keys, &ingress.challenge);
    proof.ranges.swap(0, 1);
    assert!(ingress.authorize(keys, proof).is_err());
}
