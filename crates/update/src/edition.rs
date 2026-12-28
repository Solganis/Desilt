//! The edition of a rule base: the day it was made, as its opening comments say it.

use std::fmt;
use std::str::FromStr;

use desilt_core::winapp2;

/// Six digits for a year, a month and a day, `260915`. A later day is a greater edition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Edition(u32);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`{0}` is not six digits that name a day")]
pub struct NotAnEdition(String);

impl Edition {
    pub(crate) fn in_opening(bytes: &[u8]) -> Option<Self> {
        let opening = bytes.get(..crate::fetch::OPENING).unwrap_or(bytes);
        Self::of(&String::from_utf8_lossy(opening))
    }

    /// Older than any rule base: what is at hand when none is.
    pub const EARLIEST: Self = Self(101);

    /// What a rule base says it is in the comments it opens with, when that names a day.
    #[must_use]
    pub fn of(source: &str) -> Option<Self> {
        let source = source.trim_start_matches('\u{feff}');
        winapp2::version(source)?.parse().ok()
    }

    /// Calendar year, month and day for localized display.
    #[must_use]
    pub const fn date_parts(self) -> (u32, u32, u32) {
        (2000 + self.0 / 10_000, self.0 / 100 % 100, self.0 % 100)
    }

    /// The day as a person reads it, `15 Sep 2026`.
    #[must_use]
    pub fn day(self) -> String {
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let (year, month, day) = self.date_parts();
        let month = usize::try_from(month)
            .ok()
            .and_then(|month| month.checked_sub(1));
        let month = month.and_then(|month| MONTHS.get(month));
        format!("{day} {} {year}", month.copied().unwrap_or_default())
    }
}

impl FromStr for Edition {
    type Err = NotAnEdition;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let is_six_digits = text.len() == 6 && text.bytes().all(|byte| byte.is_ascii_digit());
        let number = text.parse::<u32>().ok().filter(|_| is_six_digits);
        let names_a_day = |number: &u32| {
            let (year, month, day) = (number / 10_000, number / 100 % 100, number % 100);
            // The years are 2000 to 2099, of which every fourth is a leap year.
            let days = match month {
                4 | 6 | 9 | 11 => 30,
                2 if year.is_multiple_of(4) => 29,
                2 => 28,
                _ => 31,
            };
            (1..=12).contains(&month) && (1..=days).contains(&day)
        };
        let edition = number.filter(names_a_day).map(Self);
        edition.ok_or_else(|| NotAnEdition(text.to_owned()))
    }
}

impl fmt::Display for Edition {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:06}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    #[test]
    fn edition_is_read_from_the_opening_of_a_rule_base_and_is_written_as_it_was() {
        let base = "; Version: 260915\r\n; # of entries: 4,068\r\n\r\n[A *]\r\n";
        let early = "; Version: 010203\n";

        let edition = Edition::of(base).unwrap();

        assert_eq!(edition.to_string(), "260915");
        assert_eq!(Edition::of(early).unwrap().to_string(), "010203");
        assert_eq!(Edition::of(&format!("\u{feff}{base}")), Some(edition));
        assert_eq!(Edition::of("[A *]\n; Version: 260915\n"), None);
        assert_eq!(Edition::of("; Version: tomorrow\n"), None);
    }

    #[rstest]
    #[case::of_the_base("260915", "15 Sep 2026")]
    #[case::the_first_month("250107", "7 Jan 2025")]
    #[case::the_last_month("241231", "31 Dec 2024")]
    #[case::the_earliest("000101", "1 Jan 2000")]
    fn edition_is_told_as_a_day(#[case] edition: &str, #[case] day: &str) {
        let edition: Edition = edition.parse().unwrap();

        assert_eq!(edition.day(), day);
    }

    #[test]
    fn later_day_is_a_greater_edition() {
        let edition = |text: &str| text.parse::<Edition>().unwrap();

        assert!(edition("260915") < edition("261001"));
        assert!(edition("251231") < edition("260101"));
        assert_eq!(Edition::EARLIEST, edition("000101"));
        assert!(edition("240229") < edition("240301") && edition("261130") < edition("261231"));
        assert_eq!(edition("260915"), edition("260915"));
    }

    #[rstest]
    #[case::too_short("26091")]
    #[case::too_long("2609150")]
    #[case::a_day_after_too_many_digits("1260915")]
    #[case::a_day_without_its_year("0915")]
    #[case::a_sign("+26091")]
    #[case::letters("26o915")]
    #[case::no_such_month("261301")]
    #[case::month_nought("260001")]
    #[case::no_such_day("260932")]
    #[case::a_day_past_a_month_of_thirty("260431")]
    #[case::a_day_past_february("260229")]
    #[case::a_day_past_february_of_a_leap_year("240230")]
    #[case::day_nought("260900")]
    #[case::digits_of_another_script("２６０９１５")]
    #[case::nothing("")]
    fn text_that_names_no_day_is_no_edition(#[case] text: &str) {
        let refused = text.parse::<Edition>().unwrap_err();

        let said = format!("`{text}` is not six digits that name a day");
        assert_eq!(refused.to_string(), said);
    }
}
