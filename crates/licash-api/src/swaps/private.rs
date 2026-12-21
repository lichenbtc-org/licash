//! Confidential PTLC splits. The ingress sees only the total, output count
//! and masked outputs. Never put a payout capability in a URL.
use super::{Address, Hex, Problem, ProposalId};
use licash::{
    crypto::{tagged_hash, Point, ScalarBytes, Signature},
    spend::{Output, Proposal},
    value::{BalanceProof, RangeProof},
};
use serde::{Deserialize, Serialize};

pub const FEATURE: &str = "private-ptlc-v1";
pub const DEPOSIT: &str = "/v1/swaps/private/deposit";
pub const CHALLENGE: &str = "/v1/swaps/private/deposit/{hash}/challenge";
pub const PROVE: &str = "/v1/swaps/private/deposit/{hash}/prove";
pub const PAYOUT: &str = "/v1/swaps/private/payout";
pub const STATUS: &str = "/v1/swaps/private/payout/{id}/status";
pub const SIGN: &str = "/v1/swaps/private/payout/{id}/sign";

/// A point lock with at least three payment outputs is reserved for
/// authenticated payouts. Legacy tickets have one payment and at most
/// one change output.
pub const MIN_OUTPUTS: usize = 3;
pub const MAX_OUTPUTS: usize = 8;

mod client;
pub use client::Client;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deposit {
    pub hub: Address,
    pub point: Point,
    pub refund: Hex,
    pub blocks: u32,
    pub amount: u64,
    pub ephemeral: Point,
    pub keyset: Hex,
    pub outputs: Vec<Hex>,
    pub signature: Signature,
}

impl Deposit {
    /// Also the digest signed by the client's fresh ephemeral key.
    pub fn id(&self) -> Result<[u8; 32], Problem> {
        let refund: [u8; 32] = self.refund.array("refund")?;
        let keyset: [u8; 32] = self.keyset.array("keyset")?;
        let mut bytes = Vec::new();
        for output in self.payments()? {
            bytes.extend(output.to_bytes());
        }
        Ok(tagged_hash(
            "licash/swaps/private/deposit/v1",
            &[
                &self.hub.to_bytes(),
                &self.point.0,
                &refund,
                &self.blocks.to_be_bytes(),
                &self.amount.to_be_bytes(),
                &self.ephemeral.0,
                &keyset,
                &bytes,
            ],
        ))
    }

    pub fn payments(&self) -> Result<Vec<Output>, Problem> {
        if !(MIN_OUTPUTS..=MAX_OUTPUTS).contains(&self.outputs.len()) {
            return Err(Problem::invalid("expected three to eight private outputs"));
        }
        self.outputs
            .iter()
            .map(|o| {
                Output::from_bytes(&o.0).map_err(|_| Problem::invalid("invalid private payment"))
            })
            .collect()
    }

    pub fn validate(&self) -> Result<(), Problem> {
        for p in [self.point, self.ephemeral] {
            if !matches!(p.0[0], 2 | 3) || p.to_projective().is_err() {
                return Err(Problem::invalid("invalid private split point"));
            }
        }
        licash::crypto::schnorr_verify(&self.ephemeral.x_only(), &self.id()?, &self.signature)
            .map_err(|_| Problem::invalid("invalid private split signature"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Challenge {
    pub body: Hex,
    pub d: Point,
    pub rho: ScalarBytes,
}

impl Challenge {
    pub fn proposal(&self) -> Result<Proposal, licash::Error> {
        Proposal::from_commitment_bytes(&self.body.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proof {
    pub lock: Hex,
    pub ranges: Vec<RangeProof>,
    pub balance: BalanceProof,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Authorized<T> {
    pub key: Hex,
    pub request: T,
}

impl<T> Authorized<T> {
    pub fn capability(&self) -> Result<[u8; 32], Problem> {
        self.key.array("payout key")
    }
}

pub fn capability(shared: &[u8; 32], lock: &ProposalId) -> [u8; 32] {
    tagged_hash("licash/swaps/private/payout/v1", &[shared, lock.as_bytes()])
}
