//! How a number of bytes is shown to a person.

/// In the largest binary unit that keeps the number at one or above, with one decimal.
#[must_use]
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KiB", "MiB", "GiB", "TiB", "PiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut unit = 0;
    let mut divisor: u128 = 1024;
    while u128::from(bytes) >= divisor * 1024 && unit < UNITS.len() - 1 {
        divisor *= 1024;
        unit += 1;
    }
    let tenths = u128::from(bytes) * 10 / divisor;
    format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_shown_in_the_largest_unit_that_keeps_them_above_one() {
        let cases = [
            (0, "0 B"),
            (1023, "1023 B"),
            (1024, "1.0 KiB"),
            (1536, "1.5 KiB"),
            (1024 * 1024 - 1, "1023.9 KiB"),
            (1024 * 1024, "1.0 MiB"),
            (5 * 1024 * 1024 * 1024 + 512 * 1024 * 1024, "5.5 GiB"),
            (1024_u64.pow(4), "1.0 TiB"),
            (1024_u64.pow(5), "1.0 PiB"),
            (u64::MAX, "16383.9 PiB"),
        ];

        for (bytes, expected) in cases {
            assert_eq!(format_size(bytes), expected, "{bytes} bytes");
        }
    }
}
