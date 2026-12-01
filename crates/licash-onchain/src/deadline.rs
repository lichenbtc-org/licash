//! Fee rates for a transaction that must confirm before a deadline, the
//! block after which its party loses more than its fee: a deposit's claim,
//! a payout's refund, the cancel of a payout's coin not mined. Such a
//! transaction is made again at each block it is not mined in, at the rate
//! [`rate`] gives for the blocks left, and broadcast in place of the one
//! before when it pays more ([`replaces`]): a rate fixed once, the mempool's
//! floor rising past it, would leave it unmined past its deadline.

use bitcoin::{Amount, FeeRate, Transaction};

/// Blocks left from which the rate rises above the estimate.
const RISE_FROM: u32 = 12;
/// Blocks fewer for each doubling.
const STEP: u32 = 3;
/// The most it rises to, as a multiple of the estimate.
const MOST: u64 = 16;

/// The blocks to ask the chain's estimate for, `left` blocks before the
/// deadline: half of them, 1 to 144.
pub fn target(left: u32) -> u16 {
    (left / 2).clamp(1, 144) as u16
}

/// The rate to pay at `left` blocks before the deadline, the chain
/// estimating `estimate` for [`target`] of them, `floor` at least (and
/// without an estimate): the estimate while 12 blocks or more are left,
/// doubled for each 3 fewer, 16 times it at most.
pub fn rate(estimate: Option<FeeRate>, floor: FeeRate, left: u32) -> FeeRate {
    let base = estimate.unwrap_or(floor).max(floor);
    let steps = RISE_FROM.saturating_sub(left).div_ceil(STEP);
    let factor = (1u64 << steps.min(8)).min(MOST);
    FeeRate::from_sat_per_kwu(base.to_sat_per_kwu().saturating_mul(factor))
}

/// Whether a transaction of `vsize` virtual bytes paying `fee` may take the
/// place of one paying `old` in the mempool: it pays more by the relay's
/// increment, 1 sat/vB of its own size, at least (BIP125).
pub fn replaces(fee: Amount, vsize: u64, old: Amount) -> bool {
    old.checked_add(Amount::from_sat(vsize))
        .is_some_and(|least| fee >= least)
}

/// The spend of a coin worth `value` to broadcast in place of `old`, the
/// one made before if any, now that the rate to pay is `rate`: `build`
/// makes it at a rate. None while `old` pays as much as `rate` would, in
/// fee or in rate, or nothing `build` makes pays enough more to replace
/// it; at the least rate that replaces it if `rate` pays more than `old`
/// but too little to. Of spends of unlike weights (a coin's claim by its
/// key path, lighter than by its script), one paying a higher fee at no
/// higher rate is no better: a miner takes the higher rate, and so does a
/// node's mempool.
pub fn remake<E>(
    old: Option<&Transaction>,
    value: Amount,
    rate: FeeRate,
    build: impl Fn(FeeRate) -> Result<Transaction, E>,
) -> Result<Option<Transaction>, E> {
    let Some(old) = old else {
        return build(rate).map(Some);
    };
    // Paying `rate` already: a heavier spend at that rate, its fee rounded
    // up, would seem to pay a hair more.
    if rate
        .fee_wu(old.weight())
        .is_some_and(|due| fee(old, value) >= due)
    {
        return Ok(None);
    }
    let mut tx = build(rate)?;
    if !outbids(old, &tx, value) {
        return Ok(None);
    }
    if !replaces(fee(&tx, value), tx.vsize() as u64, fee(old, value)) {
        let least = fee(old, value).to_sat().saturating_add(tx.vsize() as u64);
        let per_kwu = least
            .saturating_mul(1_000)
            .div_ceil(tx.weight().to_wu().max(1));
        tx = build(FeeRate::from_sat_per_kwu(per_kwu))?;
    }
    Ok(takes_place(old, &tx, value).then_some(tx))
}

/// Whether `new` may take the place of `old`, two spends of a coin worth
/// `value`, as [`remake`] makes them: a higher fee and a higher fee rate,
/// by the relay's increment ([`replaces`]).
pub fn takes_place(old: &Transaction, new: &Transaction, value: Amount) -> bool {
    outbids(old, new, value) && replaces(fee(new, value), new.vsize() as u64, fee(old, value))
}

/// What `tx`, a spend of a coin worth `value`, leaves its miners.
fn fee(tx: &Transaction, value: Amount) -> Amount {
    let paid = tx.output.iter().map(|o| o.value).sum();
    value.checked_sub(paid).unwrap_or(Amount::ZERO)
}

/// Whether `tx` pays more fee than `old`, and more per weight: `fee /
/// weight` above the old one's.
fn outbids(old: &Transaction, tx: &Transaction, value: Amount) -> bool {
    let per = |tx: &Transaction, of: &Transaction| {
        u128::from(fee(tx, value).to_sat()) * u128::from(of.weight().to_wu())
    };
    fee(tx, value) > fee(old, value) && per(tx, old) > per(old, tx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bitcoin::{absolute::LockTime, transaction, OutPoint, ScriptBuf, TxIn, TxOut, Witness};

    /// A spend of a coin of 10,000 at `rate`, all of it but 330 at most.
    fn spend(rate: FeeRate) -> Result<Transaction, ()> {
        let mut tx = Transaction {
            version: transaction::Version::TWO,
            lock_time: LockTime::ZERO,
            input: vec![TxIn {
                previous_output: OutPoint::null(),
                witness: Witness::from_slice(&[[0u8; 116]]),
                ..Default::default()
            }],
            output: vec![TxOut {
                value: Amount::ZERO,
                script_pubkey: ScriptBuf::new_op_return([0; 8]),
            }],
        };
        let fee = rate.fee_wu(tx.weight()).ok_or(())?;
        let left = Amount::from_sat(10_000).checked_sub(fee);
        tx.output[0].value = left.unwrap_or(Amount::ZERO).max(Amount::from_sat(330));
        Ok(tx)
    }

    #[test]
    fn a_spend_is_made_again_once_the_rate_rises_past_its_own() {
        let value = Amount::from_sat(10_000);
        let first = remake(None, value, TWO, spend).unwrap().unwrap();
        assert_eq!(first.vsize(), 100);
        // Its rate, or less: kept.
        assert_eq!(remake(Some(&first), value, TWO, spend).unwrap(), None);
        assert_eq!(remake(Some(&first), value, ONE, spend).unwrap(), None);
        let fee = |tx: &Transaction| 10_000 - tx.output[0].value.to_sat();
        // A little more: at what replaces it, its fee and a sat a vbyte.
        let three = FeeRate::from_sat_per_vb_u32(3);
        let next = remake(Some(&first), value, three, spend).unwrap().unwrap();
        assert_eq!(fee(&next), fee(&first) + 100);
        let more = FeeRate::from_sat_per_vb_u32(9);
        let next = remake(Some(&next), value, more, spend).unwrap().unwrap();
        assert_eq!(fee(&next), 900);
        // All of it but dust, then nothing more to replace it with: kept.
        let all = FeeRate::from_sat_per_vb_u32(200);
        let last = remake(Some(&next), value, all, spend).unwrap().unwrap();
        assert_eq!(fee(&last), 10_000 - 330);
        assert_eq!(remake(Some(&last), value, all, spend).unwrap(), None);
    }

    /// A spend lighter than [`spend`], as a claim by a key path is than
    /// by a script: all of 10,000 at `rate` but 330 at most.
    fn light(rate: FeeRate) -> Result<Transaction, ()> {
        let mut tx = spend(rate)?;
        tx.input[0].witness = Witness::from_slice(&[[0u8; 64]]);
        let fee = rate.fee_wu(tx.weight()).ok_or(())?;
        let left = Amount::from_sat(10_000).checked_sub(fee);
        tx.output[0].value = left.unwrap_or(Amount::ZERO).max(Amount::from_sat(330));
        Ok(tx)
    }

    /// A heavier spend at the same rate pays more fee but no more per
    /// weight: it takes no lighter one's place until the rate rises, then
    /// as much more as replaces it.
    #[test]
    fn a_heavier_spend_takes_a_lighter_ones_place_only_at_a_higher_rate() {
        let value = Amount::from_sat(10_000);
        let fee = |tx: &Transaction| 10_000 - tx.output[0].value.to_sat();
        let first = light(TWO).unwrap();
        assert!(spend(TWO).unwrap().weight() > first.weight());
        assert!(fee(&spend(TWO).unwrap()) > fee(&first));
        assert_eq!(remake(Some(&first), value, TWO, spend).unwrap(), None);
        let three = FeeRate::from_sat_per_vb_u32(3);
        let next = remake(Some(&first), value, three, spend).unwrap().unwrap();
        assert!(fee(&next) >= fee(&first) + next.vsize() as u64);
        // A lighter one in a heavier one's place, at a higher rate but no
        // more fee: none.
        let heavy = spend(TWO).unwrap();
        let cheaper = FeeRate::from_sat_per_vb_u32(2);
        assert_eq!(remake(Some(&heavy), value, cheaper, light).unwrap(), None);
    }

    /// A spend paying the rate already stays, whatever a heavier one at
    /// that rate pays once its fee is rounded up: a rate of an odd number
    /// of satoshis per 1,000 weight units, say.
    #[test]
    fn a_spend_paying_the_rate_is_kept_at_that_rate() {
        let value = Amount::from_sat(10_000);
        let fee = |tx: &Transaction| 10_000 - tx.output[0].value.to_sat();
        for per_kwu in 250..1_250 {
            let rate = FeeRate::from_sat_per_kwu(per_kwu);
            let first = light(rate).unwrap();
            assert!(fee(&first) >= rate.fee_wu(first.weight()).unwrap().to_sat());
            assert_eq!(
                remake(Some(&first), value, rate, spend).unwrap(),
                None,
                "{rate}"
            );
            assert!(takes_place(
                &first,
                &spend(FeeRate::from_sat_per_vb_u32(8)).unwrap(),
                value
            ));
            assert!(!takes_place(&first, &first, value));
        }
    }

    /// Of a spend paying no less than `rate` would, `takes_place` agrees
    /// with [`remake`].
    #[test]
    fn a_spend_takes_the_place_of_another_as_remade() {
        let value = Amount::from_sat(10_000);
        let first = spend(ONE).unwrap();
        let next = remake(Some(&first), value, TWO, spend).unwrap().unwrap();
        assert!(takes_place(&first, &next, value));
        assert!(!takes_place(&next, &first, value));
    }

    const TWO: FeeRate = FeeRate::from_sat_per_vb_u32(2);
    const ONE: FeeRate = FeeRate::from_sat_per_vb_u32(1);

    fn vb(rate: FeeRate) -> u64 {
        rate.to_sat_per_vb_floor()
    }

    #[test]
    fn the_rate_is_the_estimate_until_twelve_blocks_are_left() {
        assert_eq!(rate(Some(TWO), ONE, 100), TWO);
        assert_eq!(rate(Some(TWO), ONE, 12), TWO);
        // No estimate, or one under the floor: the floor.
        assert_eq!(rate(None, ONE, 100), ONE);
        assert_eq!(rate(Some(ONE), TWO, 100), TWO);
    }

    #[test]
    fn the_rate_doubles_for_each_three_blocks_fewer_sixteen_times_at_most() {
        let at = |left| vb(rate(Some(TWO), ONE, left));
        assert_eq!(
            [at(11), at(9), at(8), at(6), at(5), at(3)],
            [4, 4, 8, 8, 16, 16]
        );
        assert_eq!([at(2), at(0)], [32, 32]);
    }

    #[test]
    fn the_estimate_asked_for_is_of_half_the_blocks_left() {
        assert_eq!(
            [target(0), target(3), target(36), target(1_000)],
            [1, 1, 18, 144]
        );
    }

    #[test]
    fn a_replacement_pays_one_sat_a_vbyte_of_its_own_more_at_least() {
        let sat = Amount::from_sat;
        assert!(!replaces(sat(1_100), 150, sat(1_000)));
        assert!(replaces(sat(1_150), 150, sat(1_000)));
        assert!(!replaces(sat(1_000), 0, sat(1_001)));
    }
}
