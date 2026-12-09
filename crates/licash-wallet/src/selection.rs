//! Which notes a payment spends: pure, so that it is tested alone. Amounts
//! are millisatoshis. A note is of any amount, so a payment makes one note
//! for its payee and one of change, if any is left, and pays its hub a flat
//! fee ([`NoteFee`]) that is public in the spend.

use licash::amount::Msat;
use licash_api::NoteFee;

/// The most notes one payment spends: the most a proposal may.
pub const MAX_INPUTS: usize = licash::spend::MAX_INPUTS;

/// What a payment spends: `inputs`, of `total` value, pay `amount` and the
/// public `fee`; the rest, if any, is one note of change.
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

/// The public fee of a spend of notes worth `total` that pays `amount` in
/// `made` notes: its hub's due on those and a note of change, if any is
/// left after it. With none left, whatever is more than the due on the
/// notes made is the fee: a note below what its fee costs is not made.
/// None if `total` does not pay `amount` and the fee on its notes.
pub fn settle(total: Msat, amount: Msat, made: usize, fee: &NoteFee) -> Option<Msat> {
    let rest = total.checked_sub(amount)?;
    let with_change = fee.due(made.saturating_add(1));
    if rest > with_change {
        return Some(with_change);
    }
    (rest >= fee.due(made)).then_some(rest)
}

/// The largest of `notes`, `(amount, id)`, until they pay `amount` in `made`
/// notes and the `fee` due on them: few inputs, so small spends. `Err` with
/// what paying would take, at most [`MAX_INPUTS`] notes counted.
pub fn select<T: Copy>(
    notes: &[(Msat, T)],
    amount: Msat,
    made: usize,
    fee: &NoteFee,
) -> Result<Selection<T>, Msat> {
    let mut sorted = notes.to_vec();
    sorted.sort_by_key(|&(held, _)| std::cmp::Reverse(held));
    let mut total = Msat::ZERO;
    let mut inputs = Vec::new();
    for (held, id) in sorted.into_iter().take(MAX_INPUTS) {
        if !inputs.is_empty() && settle(total, amount, made, fee).is_some() {
            break;
        }
        total = total.saturating_add(held);
        inputs.push(id);
    }
    match settle(total, amount, made, fee) {
        Some(fee) if !inputs.is_empty() => Ok(Selection {
            inputs,
            total,
            amount,
            fee,
        }),
        _ => Err(amount.saturating_add(fee.due(made))),
    }
}

#[cfg(test)]
mod tests {
    use licash_api::SpendFee;

    use super::*;

    fn fee(base: u64, output: u64) -> NoteFee {
        NoteFee {
            fee: SpendFee {
                base: Msat::from_msat(base),
            },
            output_msat: Msat::from_msat(output),
            least: Msat::ZERO,
        }
    }

    fn held(amounts: &[u64]) -> Vec<(Msat, usize)> {
        amounts
            .iter()
            .enumerate()
            .map(|(i, a)| (Msat::from_msat(*a), i))
            .collect()
    }

    #[test]
    fn a_payment_takes_the_largest_notes_until_it_and_its_fee_are_paid() {
        let notes = held(&[5_000, 100_000, 30_000, 70_000]);
        let one = select(&notes, Msat::from_msat(60_000), 1, &fee(1_000, 100)).unwrap();
        assert_eq!(one.inputs, [1]);
        // 100,000 - 60,000 - (1,000 + 2 * 100): the change is what is left.
        assert_eq!(one.fee, Msat::from_msat(1_200));
        assert_eq!(one.change(), Msat::from_msat(38_800));
        let two = select(&notes, Msat::from_msat(150_000), 1, &fee(1_000, 100)).unwrap();
        assert_eq!(two.inputs, [1, 3]);
        assert_eq!(two.total, Msat::from_msat(170_000));
        assert_eq!(two.change(), Msat::from_msat(18_800));
    }

    #[test]
    fn nothing_is_left_as_change_when_it_would_not_pay_its_note() {
        let free = fee(1_000, 100);
        // Exactly the amount and the fee on one note: no change.
        let exact = settle(Msat::from_msat(61_100), Msat::from_msat(60_000), 1, &free);
        assert_eq!(exact, Some(Msat::from_msat(1_100)));
        // Less than the fee of a note of change on top: the hub keeps it.
        let near = settle(Msat::from_msat(61_200), Msat::from_msat(60_000), 1, &free);
        assert_eq!(near, Some(Msat::from_msat(1_200)));
        // One msat more leaves a note of change.
        let change = settle(Msat::from_msat(61_201), Msat::from_msat(60_000), 1, &free);
        assert_eq!(change, Some(Msat::from_msat(1_200)));
        // Not the fee on the notes made.
        assert_eq!(
            settle(Msat::from_msat(61_099), Msat::from_msat(60_000), 1, &free),
            None
        );
        assert_eq!(
            settle(Msat::from_msat(59_999), Msat::from_msat(60_000), 1, &free),
            None
        );
    }

    #[test]
    fn a_fee_of_nothing_makes_change_of_the_rest() {
        let s = select(&held(&[10, 20]), Msat::from_msat(25), 1, &fee(0, 0)).unwrap();
        assert_eq!(
            (s.change(), s.fee, s.inputs),
            (Msat::from_msat(5), Msat::ZERO, vec![1, 0])
        );
        let exact = select(&held(&[10, 20]), Msat::from_msat(30), 1, &fee(0, 0)).unwrap();
        assert_eq!((exact.fee, exact.change()), (Msat::ZERO, Msat::ZERO));
    }

    #[test]
    fn what_is_short_is_what_paying_would_take() {
        let short = select(&held(&[1_000]), Msat::from_msat(5_000), 2, &fee(1_000, 100));
        assert_eq!(short, Err(Msat::from_msat(6_200)));
        assert_eq!(
            select(&held(&[]), Msat::from_msat(5), 1, &fee(0, 0)),
            Err(Msat::from_msat(5))
        );
    }

    #[test]
    fn a_payment_spends_at_most_max_inputs() {
        let notes = held(&[1; MAX_INPUTS + 10]);
        let short = select(
            &notes,
            Msat::from_msat(MAX_INPUTS as u64 + 5),
            1,
            &fee(0, 0),
        );
        assert!(short.is_err());
        let all = select(&notes, Msat::from_msat(MAX_INPUTS as u64), 1, &fee(0, 0)).unwrap();
        assert_eq!(all.inputs.len(), MAX_INPUTS);
    }

    #[test]
    fn a_fee_past_what_is_held_is_not_paid() {
        let huge = NoteFee {
            fee: SpendFee { base: Msat::MAX },
            output_msat: Msat::MAX,
            least: Msat::ZERO,
        };
        assert!(select(&held(&[1_000]), Msat::from_msat(1), 1, &huge).is_err());
        assert!(settle(Msat::MAX, Msat::from_msat(1), 1, &huge).is_none());
    }

    #[test]
    fn a_hub_asking_a_least_is_paid_it_in_all() {
        let keeping = fee(0, 0).at_least(Msat::from_msat(5_000));
        let s = select(&held(&[100_000]), Msat::from_msat(10_000), 1, &keeping).unwrap();
        assert_eq!(s.fee, Msat::from_msat(5_000));
    }
}
