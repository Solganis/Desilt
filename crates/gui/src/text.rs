//! How numbers and long texts are written out for a person.

use std::borrow::Cow;

/// The share of the room for the start of a text that loses its middle. Its end tells more of a path.
pub const MIDDLE: f32 = 0.42;
/// With all the room for its start a text loses its end.
pub const END: f32 = 1.0;

pub fn numeric_date(year: impl std::fmt::Display, month: u32, day: u32) -> String {
    use crate::locale::Language;
    let separator = match crate::locale::current() {
        Language::German
        | Language::Polish
        | Language::Russian
        | Language::Ukrainian
        | Language::Turkish => '.',
        Language::Chinese | Language::Japanese => return format!("{year:04}/{month:02}/{day:02}"),
        Language::Korean => return format!("{year:04}.{month:02}.{day:02}"),
        _ => '/',
    };
    format!("{day:02}{separator}{month:02}{separator}{year:04}")
}

pub fn edition_day(edition: desilt_update::Edition) -> String {
    if crate::locale::current() == crate::locale::Language::English {
        return edition.day();
    }
    let (year, month, day) = edition.date_parts();
    numeric_date(year, month, day)
}

pub fn format_size(bytes: u64) -> String {
    let mut text = desilt_core::size::format_size(bytes);
    if crate::locale::current().separator() != ','
        && let Some(point) = text.find('.')
    {
        text.replace_range(point..=point, ",");
    }
    text
}

pub fn grouped(number: usize) -> String {
    let digits = number.to_string();
    let separator = crate::locale::current().separator();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (place, digit) in digits.chars().enumerate() {
        if place > 0 && (digits.len() - place).is_multiple_of(3) {
            grouped.push(separator);
        }
        grouped.push(digit);
    }
    grouped
}

pub fn counted(number: usize, noun: &str) -> String {
    if let Some(word) = crate::locale::count(number, noun) {
        return format!("{} {word}", grouped(number));
    }
    let plural = match (number, noun) {
        (1, _) => "",
        (_, "process") => "es",
        _ => "s",
    };
    format!("{} {noun}{plural}", grouped(number))
}

/// Keep the drive and whole trailing folders before shortening a file name.
pub fn short_path(path: &str, width: f32, mut glyph: impl FnMut(char) -> f32) -> Cow<'_, str> {
    let separator = if path.starts_with('/') { '/' } else { '\\' };
    let Some(first) = path.find(separator) else {
        return elide(path, width, MIDDLE, glyph);
    };
    let (root, tail) = path.split_at(first + 1);
    let mut used: f32 = root.chars().map(&mut glyph).sum();
    let mut cut = None;
    for (offset, letter) in tail.char_indices().rev() {
        used += glyph(letter);
        if used > width {
            break;
        }
        if letter == separator && used + glyph('…') <= width {
            cut = Some(offset);
        }
    }
    if used <= width {
        Cow::Borrowed(path)
    } else if let Some(offset) = cut {
        Cow::Owned(format!("{root}…{}", &tail[offset..]))
    } else {
        elide(path, width, 0.0, glyph)
    }
}

/// `text` with a part left out for an ellipsis where it is wider than `width`, and nothing of it
/// where not even the ellipsis fits. Of the room `start_share` goes to its start, the rest to its end.
pub fn elide(
    text: &str,
    width: f32,
    start_share: f32,
    mut width_of: impl FnMut(char) -> f32,
) -> Cow<'_, str> {
    let whole: f32 = text.chars().map(&mut width_of).sum();
    if whole <= width {
        return Cow::Borrowed(text);
    }
    let ellipsis = width_of('…');
    if ellipsis > width {
        return Cow::Owned(String::new());
    }
    let room = width - ellipsis;
    let (mut start_room, mut end_room) = (room * start_share, room * (1.0 - start_share));
    let mut start = 0;
    for (at, character) in text.char_indices() {
        start_room -= width_of(character);
        if start_room < 0.0 {
            break;
        }
        start = at + character.len_utf8();
    }
    let mut end = text.len();
    for (at, character) in text.char_indices().rev() {
        end_room -= width_of(character);
        if end_room < 0.0 {
            break;
        }
        end = at;
    }
    Cow::Owned(format!("{}…{}", &text[..start], &text[end..]))
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    #[test]
    fn paths_keep_complete_folders_on_both_platforms() {
        let windows = r"C:\Users\Administrator\AppData\Local\desilt\journal";
        let monospace = |_: char| 1.0;
        assert_eq!(
            short_path(windows, 33.0, monospace),
            r"C:\…\AppData\Local\desilt\journal"
        );
        assert_eq!(
            short_path("/home/anna/.local/share/desilt", 15.0, monospace),
            "/…/share/desilt"
        );
        assert_eq!(short_path(windows, 100.0, monospace), windows);
        assert_eq!(short_path(windows, 5.0, monospace), "…rnal");
        assert_eq!(short_path("report.txt", 6.0, monospace), "re…xt");
        assert_eq!(short_path("report.txt", 0.5, monospace), "");
        assert_eq!(short_path("report.txt", 10.0, monospace), "report.txt");
    }

    #[test]
    fn localized_dates_counts_and_file_sizes() {
        use crate::locale::{self, Language};
        let edition = "260509".parse().unwrap();
        for (language, date, count) in [
            (Language::German, "09.05.2026", "12.345"),
            (Language::Italian, "09/05/2026", "12.345"),
            (Language::Turkish, "09.05.2026", "12.345"),
            (Language::French, "09/05/2026", "12 345"),
            (Language::Portuguese, "09/05/2026", "12.345"),
        ] {
            locale::set(language);
            assert_eq!(edition_day(edition), date);
            assert_eq!(grouped(12345), count);
            assert_eq!(format_size(1536), "1,5 KiB");
            assert_eq!(format_size(1), "1 B");
        }
        for (language, date) in [
            (Language::Chinese, "2026/05/09"),
            (Language::Japanese, "2026/05/09"),
            (Language::Korean, "2026.05.09"),
        ] {
            locale::set(language);
            assert_eq!(edition_day(edition), date);
            assert_eq!(grouped(12345), "12,345");
            assert_eq!(format_size(1536), "1.5 KiB");
        }
        locale::set(Language::English);
        assert_eq!(edition_day(edition), "9 May 2026");
        assert_eq!(format_size(1536), "1.5 KiB");
    }

    #[rstest]
    #[case(0, "0")]
    #[case(999, "999")]
    #[case(1000, "1,000")]
    #[case(31_004, "31,004")]
    #[case(123_456, "123,456")]
    #[case(2_618_304, "2,618,304")]
    fn digits_are_grouped_by_three_from_the_right(#[case] number: usize, #[case] expected: &str) {
        assert_eq!(grouped(number), expected);
    }

    #[test]
    fn noun_is_plural_unless_there_is_one() {
        let counts = [0, 1, 2, 4058].map(|number| counted(number, "rule"));

        assert_eq!(counts, ["0 rules", "1 rule", "2 rules", "4,058 rules"]);
    }

    #[rstest]
    #[case::fits("abcdefghij", 10.0, MIDDLE, "abcdefghij")]
    #[case::one_too_wide("abcdefghijk", 10.0, MIDDLE, "abc…ghijk")]
    #[case::narrow("abcdefghijk", 3.0, MIDDLE, "…k")]
    #[case::room_for_the_ellipsis_alone("abcdefghijk", 1.0, MIDDLE, "…")]
    #[case::no_room_for_the_ellipsis("abcdefghijk", 0.5, MIDDLE, "")]
    #[case::letters_of_two_bytes("ёёёёёёёёёёёё", 6.0, MIDDLE, "ёё…ёё")]
    #[case::end_fits("abcdefghij", 10.0, END, "abcdefghij")]
    #[case::end_left_out("abcdefghijk", 10.0, END, "abcdefghi…")]
    #[case::end_of_letters_of_two_bytes("ёёёёёёёёёёёё", 6.0, END, "ёёёёё…")]
    fn text_too_wide_loses_its_middle_or_its_end(
        #[case] text: &str,
        #[case] width: f32,
        #[case] start_share: f32,
        #[case] expected: &str,
    ) {
        let elided = elide(text, width, start_share, |_| 1.0);

        assert_eq!(elided, expected);
        assert_eq!(matches!(elided, Cow::Borrowed(_)), text == expected);
    }

    #[test]
    fn width_of_each_letter_decides_how_many_are_kept() {
        let wide_capitals = |letter: char| if letter.is_uppercase() { 3.0 } else { 1.0 };

        let elided = elide("ABCdefghijKLM", 12.0, MIDDLE, wide_capitals);

        assert_eq!(elided, "A…LM");
    }
}
