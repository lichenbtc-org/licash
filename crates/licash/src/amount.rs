//! Amounts of ecash. A note's denomination, a spend's value and a hub's fee
//! count millisatoshis ([`Msat`]); Bitcoin, and so a contract's cap and a
//! claim's amount, counts whole satoshis. The two meet only through the
//! conversions here, each of which names how it rounds.

use serde::{Deserialize, Serialize};

/// Millisatoshis in a satoshi.
pub const MSAT_PER_SAT: u64 = 1_000;

/// An amount of ecash in millisatoshis: what a note's denomination counts.
/// Serialized as the bare integer of millisatoshis.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Msat(u64);

impl Msat {
    pub const ZERO: Msat = Msat(0);
    pub const MAX: Msat = Msat(u64::MAX);

    pub const fn from_msat(msat: u64) -> Self {
        Self(msat)
    }

    /// `sat` whole satoshis: none past what a `u64` of millisatoshis holds.
    pub const fn from_sat(sat: u64) -> Option<Self> {
        match sat.checked_mul(MSAT_PER_SAT) {
            Some(msat) => Some(Self(msat)),
            None => None,
        }
    }

    /// `sat` whole satoshis, for constants and tests: panics past a `u64`
    /// of millisatoshis. Use [`Msat::from_sat`] on anything received.
    pub const fn sats(sat: u64) -> Self {
        match Self::from_sat(sat) {
            Some(amount) => amount,
            None => panic!("satoshis past a u64 of millisatoshis"),
        }
    }

    pub const fn msat(self) -> u64 {
        self.0
    }

    /// The whole satoshis in it, the rest dropped.
    pub const fn sat_floor(self) -> u64 {
        self.0 / MSAT_PER_SAT
    }

    /// The fewest whole satoshis at least it.
    pub const fn sat_ceil(self) -> u64 {
        self.0.div_ceil(MSAT_PER_SAT)
    }

    /// Whether it is whole satoshis.
    pub const fn is_whole_sat(self) -> bool {
        self.0.is_multiple_of(MSAT_PER_SAT)
    }

    /// What is below a whole satoshi of it.
    pub const fn sub_sat(self) -> Msat {
        Msat(self.0 % MSAT_PER_SAT)
    }

    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }

    pub fn checked_add(self, other: Msat) -> Option<Msat> {
        self.0.checked_add(other.0).map(Msat)
    }

    pub fn checked_sub(self, other: Msat) -> Option<Msat> {
        self.0.checked_sub(other.0).map(Msat)
    }

    pub fn checked_mul(self, n: u64) -> Option<Msat> {
        self.0.checked_mul(n).map(Msat)
    }

    pub fn saturating_add(self, other: Msat) -> Msat {
        Msat(self.0.saturating_add(other.0))
    }

    pub fn saturating_sub(self, other: Msat) -> Msat {
        Msat(self.0.saturating_sub(other.0))
    }

    pub fn saturating_mul(self, n: u64) -> Msat {
        Msat(self.0.saturating_mul(n))
    }

    /// The sum of `amounts`, none past a `u64`.
    pub fn checked_sum(amounts: impl IntoIterator<Item = Msat>) -> Option<Msat> {
        amounts
            .into_iter()
            .try_fold(Msat::ZERO, |sum, amount| sum.checked_add(amount))
    }
}

impl std::ops::Add for Msat {
    type Output = Msat;
    fn add(self, other: Msat) -> Msat {
        Msat(self.0 + other.0)
    }
}

impl std::ops::Sub for Msat {
    type Output = Msat;
    fn sub(self, other: Msat) -> Msat {
        Msat(self.0 - other.0)
    }
}

impl std::ops::AddAssign for Msat {
    fn add_assign(&mut self, other: Msat) {
        self.0 += other.0;
    }
}

impl std::ops::SubAssign for Msat {
    fn sub_assign(&mut self, other: Msat) {
        self.0 -= other.0;
    }
}

impl std::iter::Sum for Msat {
    fn sum<I: Iterator<Item = Msat>>(iter: I) -> Msat {
        iter.fold(Msat::ZERO, |sum, amount| sum + amount)
    }
}

impl std::fmt::Debug for Msat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}msat", self.0)
    }
}

/// In satoshis, with the millisatoshis below one as up to three decimals:
/// `1500` msat is `1.5 sat`, `2000` msat `2 sat`.
impl std::fmt::Display for Msat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (sat, rest) = (self.0 / MSAT_PER_SAT, self.0 % MSAT_PER_SAT);
        if rest == 0 {
            write!(f, "{sat} sat")
        } else {
            let decimals = format!("{rest:03}");
            write!(f, "{sat}.{} sat", decimals.trim_end_matches('0'))
        }
    }
}

impl std::str::FromStr for Msat {
    type Err = String;

    /// Satoshis with up to three decimals, as [`Msat`]'s `Display` writes
    /// them without the unit: `1.5` is 1,500 msat.
    fn from_str(s: &str) -> Result<Msat, String> {
        let invalid = || format!("{s:?} is not an amount in satoshis, of up to three decimals");
        let (whole, decimals) = s.split_once('.').unwrap_or((s, ""));
        if whole.is_empty() && decimals.is_empty()
            || decimals.len() > 3
            || !whole.bytes().all(|b| b.is_ascii_digit())
            || !decimals.bytes().all(|b| b.is_ascii_digit())
            || (s.contains('.') && decimals.is_empty())
        {
            return Err(invalid());
        }
        let sat: u64 = if whole.is_empty() {
            0
        } else {
            whole.parse().map_err(|_| invalid())?
        };
        let rest: u64 = format!("{decimals:0<3}").parse().map_err(|_| invalid())?;
        Msat::from_sat(sat)
            .and_then(|amount| amount.checked_add(Msat(rest)))
            .ok_or_else(invalid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_satoshis_convert_both_ways() {
        assert_eq!(Msat::sats(21).msat(), 21_000);
        assert_eq!(Msat::from_sat(u64::MAX), None);
        assert_eq!(Msat::from_msat(1_999).sat_floor(), 1);
        assert_eq!(Msat::from_msat(1_001).sat_ceil(), 2);
        assert_eq!(Msat::from_msat(2_000).sat_ceil(), 2);
        assert!(Msat::from_msat(3_000).is_whole_sat());
        assert_eq!(Msat::from_msat(3_250).sub_sat(), Msat::from_msat(250));
    }

    #[test]
    fn amounts_read_as_they_are_written() {
        for (msat, text) in [
            (0, "0"),
            (1, "0.001"),
            (250, "0.25"),
            (1_500, "1.5"),
            (2_000, "2"),
            (21_000_005, "21000.005"),
        ] {
            let amount = Msat::from_msat(msat);
            assert_eq!(amount.to_string(), format!("{text} sat"));
            assert_eq!(text.parse::<Msat>(), Ok(amount));
        }
        assert_eq!(".5".parse::<Msat>(), Ok(Msat::from_msat(500)));
        for bad in [
            "",
            ".",
            "1.",
            "1.0001",
            "-1",
            "1e3",
            "1,5",
            " 1",
            "18446744073709552",
        ] {
            assert!(bad.parse::<Msat>().is_err(), "{bad}");
        }
    }

    #[test]
    fn sums_overflow_to_none() {
        assert_eq!(
            Msat::checked_sum([Msat::from_msat(1), Msat::from_msat(2)]),
            Some(Msat::from_msat(3))
        );
        assert_eq!(Msat::checked_sum([Msat::MAX, Msat::from_msat(1)]), None);
    }
}
