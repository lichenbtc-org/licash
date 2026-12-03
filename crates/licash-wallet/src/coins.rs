//! Which notes a payment spends and which denominations it makes: pure, so
//! that they are tested alone. Amounts are millisatoshis.

use licash::amount::Msat;
use licash_api::NoteFee;

/// The most notes one payment spends: the most a proposal may.
pub const MAX_INPUTS: usize = licash::spend::MAX_INPUTS;

/// `amount` in the fewest notes of `denoms`, largest first. None if the
/// denominations cannot make it.
pub fn split(amount: Msat, denoms: impl DoubleEndedIterator<Item = Msat>) -> Option<Vec<Msat>> {
    let mut left = amount;
    let mut notes = Vec::new();
    for denom in denoms.rev() {
        while !denom.is_zero() && left >= denom {
            notes.push(denom);
            left -= denom;
        }
    }
    left.is_zero().then_some(notes)
}

/// What a payment spends: `inputs`, of `total` value, pay `amount` and the
/// hub's `fee`; the rest is change.
#[derive(Debug, PartialEq, Eq)]
pub struct Selection<T> {
    pub inputs: Vec<T>,
    pub total: Msat,
    pub amount: Msat,
    pub fee: Msat,
}

impl<T> Selection<T> {
    pub fn change(&self) -> Msat {
        self.total - self.amount - self.fee
    }
}

/// The fee a spend of notes worth `total` pays its hub, `amount` of it
/// going to others in `made` notes and the rest, after the fee, back to
/// the spender in `notes(rest)` notes. The hub charges for those notes
/// too, so the fee is found with them: the fee on as few notes of change
/// as leaves no more of them, which may pay a little more than is due
/// when less change takes more notes. The change is rounded down to whole
/// satoshis, what is below one paid to the hub with its fee, whenever that
/// leaves the spender no less: when the fee on the notes below a satoshi
/// would take more than rounding gives up. Less than a satoshi is given up
/// so, and never of `amount`. `Err` with the fee due if `total` does not
/// pay it.
pub fn settle(
    total: Msat,
    amount: Msat,
    made: usize,
    fee: &NoteFee,
    notes: impl Fn(Msat) -> usize,
) -> Result<Msat, Msat> {
    let exact = settle_as(total, amount, made, fee, &notes, |change| change);
    let whole = settle_as(total, amount, made, fee, &notes, |change| {
        Msat::sats(change.sat_floor())
    });
    match (exact, whole) {
        (Ok(exact), Ok(whole)) => Ok(exact.min(whole)),
        (Err(_), Ok(paid)) | (Ok(paid), Err(_)) => Ok(paid),
        (Err(due), Err(_)) => Err(due),
    }
}

/// [`settle`] with the change `round` makes of what the fee leaves.
fn settle_as(
    total: Msat,
    amount: Msat,
    made: usize,
    fee: &NoteFee,
    notes: impl Fn(Msat) -> usize,
    round: impl Fn(Msat) -> Msat,
) -> Result<Msat, Msat> {
    let mut paid_for = 0usize;
    loop {
        let due = fee.due(total, made.saturating_add(paid_for));
        // Not `amount + due` saturated: past `u64`, that would be `total`.
        let Some(left) = total.checked_sub(amount).and_then(|v| v.checked_sub(due)) else {
            return Err(due);
        };
        let change = round(left);
        // The fee grows with the notes paid for until it leaves no more
        // of them than that, or nothing: it ends.
        let needed = notes(change);
        if needed <= paid_for || fee.due(total, made.saturating_add(needed)) <= due {
            return Ok(total - amount - change);
        }
        paid_for += 1;
    }
}

/// The largest of `notes`, `(denomination, id)`, until they pay `amount`
/// and the `fee` due on them and on the notes made, a value making
/// `made(value)` notes: few inputs, so small spends. `Err` with what
/// paying would take, at most [`MAX_INPUTS`] notes counted.
pub fn select<T: Copy>(
    notes: &[(Msat, T)],
    amount: Msat,
    fee: &NoteFee,
    made: impl Fn(Msat) -> usize,
) -> Result<Selection<T>, Msat> {
    let mut sorted = notes.to_vec();
    sorted.sort_by_key(|&(denom, _)| std::cmp::Reverse(denom));
    let settle = |total| settle(total, amount, made(amount), fee, &made);
    let mut total = Msat::ZERO;
    let mut inputs = Vec::new();
    for (denom, id) in sorted.into_iter().take(MAX_INPUTS) {
        if !inputs.is_empty() && settle(total).is_ok() {
            break;
        }
        total = total.saturating_add(denom);
        inputs.push(id);
    }
    match settle(total) {
        Ok(fee) if !inputs.is_empty() => Ok(Selection {
            inputs,
            total,
            amount,
            fee,
        }),
        Ok(fee) | Err(fee) => Err(amount.saturating_add(fee)),
    }
}

/// Of `notes`, `(denomination, id)`, the largest first that make `amount`
/// exactly, at most [`MAX_INPUTS`]: found whenever any are, if each
/// denomination divides the larger ones.
pub fn exact<T: Copy>(notes: &[(Msat, T)], amount: Msat) -> Option<Vec<T>> {
    let mut sorted = notes.to_vec();
    sorted.sort_by_key(|&(denom, _)| std::cmp::Reverse(denom));
    let mut left = amount;
    let mut inputs = Vec::new();
    for (denom, id) in sorted {
        if denom <= left && inputs.len() < MAX_INPUTS {
            left -= denom;
            inputs.push(id);
        }
    }
    (left.is_zero() && !inputs.is_empty()).then_some(inputs)
}

#[cfg(test)]
mod tests {
    use licash::note::fewest_notes;
    use licash_api::Fee;

    use super::*;

    const FREE: Fee = Fee {
        base: Msat::ZERO,
        ppm: 0,
    };

    fn sat(n: u64) -> Msat {
        Msat::sats(n)
    }

    fn msat(n: u64) -> Msat {
        Msat::from_msat(n)
    }

    /// Whole satoshis of each of `notes`.
    fn sats<T: Copy>(notes: &[(u64, T)]) -> Vec<(Msat, T)> {
        notes.iter().map(|&(n, id)| (sat(n), id)).collect()
    }

    /// The notes `value` is made in, of every denomination.
    fn bits(value: Msat) -> usize {
        fewest_notes(value)
    }

    /// [`super::select`] under a fee on value alone, of whole satoshis.
    fn select<T: Copy>(notes: &[(u64, T)], amount: u64, fee: &Fee) -> Result<Selection<T>, Msat> {
        let fee = NoteFee {
            fee: *fee,
            output_msat: Msat::ZERO,
            least: Msat::ZERO,
        };
        super::select(&sats(notes), sat(amount), &fee, bits)
    }

    #[test]
    fn split_takes_the_fewest_notes_largest_first() {
        let denoms = || [1, 2, 4, 8].map(sat).into_iter();
        assert_eq!(split(sat(13), denoms()), Some([8, 4, 1].map(sat).to_vec()));
        assert_eq!(split(Msat::ZERO, denoms()), Some(vec![]));
        assert_eq!(
            split(sat(31), denoms()),
            Some([8, 8, 8, 4, 2, 1].map(sat).to_vec())
        );
        assert_eq!(split(sat(3), [2, 4].map(sat).into_iter()), None);
        // Below a satoshi, of the notes below one.
        let denoms = licash::note::denominations(3).unwrap();
        assert_eq!(
            split(msat(2_666), denoms.iter().copied()),
            Some([2_000, 500, 100, 50, 10, 5, 1].map(msat).to_vec())
        );
        assert_eq!(split(msat(1), [sat(1)].into_iter()), None);
    }

    #[test]
    fn select_takes_the_largest_notes_until_amount_and_fee_are_paid() {
        let notes = [(1, 'a'), (8, 'b'), (2, 'c'), (4, 'd')];
        let s = select(&notes, 9, &FREE).unwrap();
        assert_eq!(
            (s.inputs, s.total, s.fee),
            (vec!['b', 'd'], sat(12), sat(0))
        );

        let fee = Fee {
            base: sat(1),
            ppm: 0,
        };
        let s = select(&notes, 10, &fee).unwrap();
        assert_eq!(
            (s.inputs.len(), s.total, s.fee, s.change()),
            (2, sat(12), sat(1), sat(1))
        );
        let s = select(&notes, 12, &fee).unwrap();
        assert_eq!(
            (s.inputs.len(), s.total, s.fee, s.change()),
            (3, sat(14), sat(1), sat(1))
        );
        assert_eq!(select(&notes, 15, &fee), Err(sat(16)));
        assert_eq!(select(&notes, 15, &FREE).unwrap().change(), sat(0));
    }

    #[test]
    fn the_fee_is_due_on_the_inputs_taken() {
        // 1% of the inputs, to the millisatoshi: 100 pays 1, so 99 is the
        // most it pays out.
        let fee = Fee {
            base: Msat::ZERO,
            ppm: 10_000,
        };
        let s = select(&[(100, 0)], 99, &fee).unwrap();
        assert_eq!((s.fee, s.change()), (sat(1), sat(0)));
        assert_eq!(select(&[(100, 0)], 100, &fee), Err(sat(101)));
    }

    #[test]
    fn select_spends_at_most_max_inputs() {
        let notes: Vec<_> = (0..MAX_INPUTS as u32 + 10).map(|i| (1, i)).collect();
        let s = select(&notes, MAX_INPUTS as u64, &FREE).unwrap();
        assert_eq!(s.inputs.len(), MAX_INPUTS);
        assert_eq!(select(&notes, MAX_INPUTS as u64 + 1, &FREE), Err(sat(65)));
    }

    #[test]
    fn exact_takes_notes_worth_the_amount_or_none() {
        let notes = sats(&[(1, 'a'), (8, 'b'), (2, 'c'), (4, 'd'), (4, 'e')]);
        assert_eq!(exact(&notes, sat(9)), Some(vec!['b', 'a']));
        assert_eq!(exact(&notes, sat(10)), Some(vec!['b', 'c']));
        assert_eq!(exact(&notes, sat(16)), Some(vec!['b', 'd', 'e']));
        assert_eq!(exact(&notes, sat(19)), Some(vec!['b', 'd', 'e', 'c', 'a']));
        assert_eq!(exact(&notes, sat(20)), None);
        assert_eq!(exact(&notes, sat(0)), None);
        assert_eq!(exact(&sats(&[(16, 'a')]), sat(8)), None);
        // Below a satoshi too.
        let notes = [(sat(1), 'a'), (msat(500), 'b'), (msat(50), 'c')];
        assert_eq!(exact(&notes, msat(1_550)), Some(vec!['a', 'b', 'c']));
        assert_eq!(exact(&notes, msat(1_551)), None);
    }

    #[test]
    fn nothing_selects_from_nothing() {
        let fee = Fee {
            base: sat(2),
            ppm: 0,
        };
        assert_eq!(select::<u8>(&[], 0, &fee), Err(sat(2)));
    }

    /// 1 and a sat for each note made for others than the hub.
    const PER_NOTE: NoteFee = NoteFee {
        fee: Fee {
            base: Msat::sats(1),
            ppm: 0,
        },
        output_msat: Msat::sats(1),
        least: Msat::ZERO,
    };

    #[test]
    fn the_fee_pays_for_the_notes_paid_and_the_notes_of_the_change() {
        let settle =
            |total, amount, made, fee: &NoteFee| settle(sat(total), sat(amount), made, fee, bits);
        // 4 to the payee in one note: a fee of 3 would leave 9, in two
        // notes it does not pay for, and 4 leaves 8, in the one it does.
        assert_eq!(settle(16, 4, 1, &PER_NOTE), Ok(sat(4)));
        // No change, no note of it to pay for.
        assert_eq!(settle(6, 4, 1, &PER_NOTE), Ok(sat(2)));
        // Less change in more notes costs more than it is worth: 12 pays
        // 9 in two notes and 3, where the 1 left as change would cost 1.
        assert_eq!(settle(12, 9, 2, &PER_NOTE), Ok(sat(3)));
        // What does not pay the fee, with what it lacks.
        assert_eq!(settle(5, 4, 1, &PER_NOTE), Err(sat(2)));
        assert_eq!(settle(3, 4, 1, &PER_NOTE), Err(sat(2)));
        // A fee on value alone is found at once.
        let plain = NoteFee {
            output_msat: Msat::ZERO,
            ..PER_NOTE
        };
        assert_eq!(settle(16, 4, 1, &plain), Ok(sat(1)));
        assert_eq!(
            super::settle(Msat::MAX, sat(1), 1, &plain, |_| usize::MAX),
            Ok(sat(1))
        );
    }

    /// A fee past what the total leaves after the amount is never paid,
    /// whatever the amount and the fee add up to.
    #[test]
    fn a_fee_past_u64_with_the_amount_is_not_paid() {
        let huge = NoteFee {
            fee: Fee {
                base: Msat::MAX,
                ppm: 0,
            },
            output_msat: Msat::ZERO,
            least: Msat::ZERO,
        };
        assert_eq!(settle(Msat::MAX, msat(1), 1, &huge, bits), Err(Msat::MAX));
    }

    #[test]
    fn a_settled_fee_is_what_its_hub_asks_of_the_notes_it_leaves() {
        for output_msat in [0, 1, 100, 600, 1_000, 2_500] {
            let fee = NoteFee {
                fee: Fee {
                    base: msat(1_000),
                    ppm: 300,
                },
                output_msat: msat(output_msat),
                least: Msat::ZERO,
            };
            for total in (1..4_000_000u64).step_by(7_919) {
                for amount in (0..=total).step_by(13_001) {
                    let (total, amount) = (msat(total), msat(amount));
                    let made = bits(amount);
                    let exact = settle_as(total, amount, made, &fee, bits, |c| c);
                    match settle(total, amount, made, &fee, bits) {
                        Ok(paid) => {
                            let change = total - amount - paid;
                            assert!(paid >= fee.due(total, made + bits(change)));
                            // Rounded down only to whole satoshis, and
                            // only when that costs less than keeping
                            // the change to the millisatoshi.
                            let kept = exact.ok();
                            assert!(kept.is_none_or(|kept| paid <= kept));
                            assert!(
                                kept == Some(paid) || change.is_whole_sat(),
                                "{total:?} {amount:?}"
                            );
                        }
                        Err(due) => {
                            assert!(amount + due > total, "{total:?} {amount:?}");
                            assert!(exact.is_err());
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn select_takes_more_notes_when_those_made_cost_more() {
        let notes = sats(&[(8, 'a'), (4, 'b'), (2, 'c'), (1, 'd')]);
        // 8 pays 4 and 3, for the note paid and one of change: 1.
        let s = super::select(&notes, sat(4), &PER_NOTE, bits).unwrap();
        assert_eq!(
            (s.change(), s.total, s.fee, s.inputs),
            (sat(1), sat(8), sat(3), vec!['a'])
        );
        // 8 does not pay 6 in two notes and their fee of 3: 12 does, and
        // 4 for a change of 2 in one note more.
        let s = super::select(&notes, sat(6), &PER_NOTE, bits).unwrap();
        assert_eq!(
            (s.change(), s.total, s.fee, s.inputs),
            (sat(2), sat(12), sat(4), vec!['a', 'b'])
        );
        assert_eq!(
            super::select(&notes, sat(13), &PER_NOTE, bits),
            Err(sat(17))
        );
    }

    /// 100 msat and 100 msat a note made, as a hub charges by default.
    const DEFAULT: NoteFee = NoteFee {
        fee: Fee {
            base: Msat::from_msat(100),
            ppm: 0,
        },
        output_msat: Msat::from_msat(100),
        least: Msat::ZERO,
    };

    #[test]
    fn change_below_a_satoshi_is_kept_while_it_is_worth_its_notes() {
        // 10 pays 4 in one note: 5.5 is left in three notes (4, 1, 0.5)
        // after their fee and the base, 0.5. Rounding down would leave 5.
        let paid = settle(sat(10), sat(4), 1, &DEFAULT, bits).unwrap();
        assert_eq!((paid, sat(10) - sat(4) - paid), (msat(500), msat(5_500)));
    }

    #[test]
    fn change_below_a_satoshi_is_given_up_when_its_notes_cost_more() {
        // 7.999 pays 4: kept to the millisatoshi, 2.599 is left in 13
        // notes; rounded down, 3 in two, their fee of 0.4 paid and the
        // 0.599 below a satoshi given up with it.
        let total = msat(7_999);
        let paid = settle(total, sat(4), 1, &DEFAULT, bits).unwrap();
        let change = total - sat(4) - paid;
        assert_eq!((paid, change), (msat(999), sat(3)));
        assert_eq!(DEFAULT.due(total, 1 + bits(change)), msat(400));
        // Never of the amount: 4.5 is paid whole, and 0.5 kept.
        let paid = settle(msat(5_500), msat(4_500), 2, &DEFAULT, bits).unwrap();
        assert_eq!(paid, msat(500));
    }
}
