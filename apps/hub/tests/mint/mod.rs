//! Notes paid to an address at a hub, minted as its issuer: how a test
//! funds a wallet without a payment in.

use std::path::Path;

use licash::{
    address::{Address, Ephemeral, OwnerKeys},
    amount::Msat,
    authorization::{Authorization, SignedProposal},
    claim::Branch,
    crypto::tagged_hash,
    note::{IssuerKeys, Note},
    spend::{Output, Proposal, SpendWitness},
};
use licash_api::Payment;
use licash_hub::Hub;

/// One note of `amount` paid to `to` at `hub`, of the seed at `seed`,
/// served at `url`: the hub's flat fee for the spend is on top.
pub fn pay(hub: &Hub, seed: &Path, url: &str, to: &Address, amount: Msat) -> Payment {
    let text = std::fs::read_to_string(seed).unwrap();
    let mut secret = [0; 32];
    hex::decode_to_slice(text.trim(), &mut secret).unwrap();
    let keys = IssuerKeys::from_seed(&secret, 0);
    let keyset = keys.keyset().clone();
    let fee = hub.info().policy.fees().spending().due(1);
    let payer = OwnerKeys::from_seed(&[0xfa; 32]).unwrap();
    // The payer's note, as issued before the ledger began.
    let held = Ephemeral::random()
        .derive(&payer.address(), amount + fee, Branch::Pay, 0)
        .unwrap();
    let c = held.commitment(&keyset);
    let ctx = tagged_hash("test/mint", &[&c.0]);
    let issued = keys.value().issue(&ctx, 0, &c).unwrap();
    let note = Note::new(&keyset, held.opening(), ctx, 0, issued).unwrap();
    let ephemeral = Ephemeral::random();
    let paid = ephemeral.derive(to, amount, Branch::Pay, 0).unwrap();
    let output = Output::from_derivation(&keyset, &paid).unwrap();
    let proposal = Proposal::new(
        &keyset,
        vec![note.message().clone()],
        ephemeral.public(),
        vec![output],
        fee,
        None,
    )
    .unwrap();
    let witness = SpendWitness::prove(
        &keyset,
        &proposal,
        &[note.to_value().unwrap()],
        &[paid.opening().clone()],
    )
    .unwrap();
    let grant = hub.offer(&proposal, &witness).unwrap();
    let owner = held.ownership().owner_secret(payer.spend_secret()).unwrap();
    let grant = Authorization::Granted(Box::new(grant));
    let signed = SignedProposal::sign(&keyset, proposal, grant, &[owner]).unwrap();
    let unlock = hub.release(&signed, &witness).unwrap();
    Payment::new(url, &signed, &unlock)
}
