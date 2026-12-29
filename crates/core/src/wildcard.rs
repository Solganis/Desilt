/// Which names count as the same when only letter case differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folding {
    /// No folding at all. For directories the file system treats as case sensitive.
    Exact,
    /// ASCII letters only. Never equates names the file system tells apart.
    Narrow,
    /// Conservative matching for exclusions, including equivalent spellings on macOS.
    Broad,
}

impl Folding {
    /// How the names a target takes are compared in a directory with that case-sensitivity.
    #[must_use]
    pub fn of_targets(is_case_sensitive: bool) -> Self {
        if is_case_sensitive {
            Self::Exact
        } else {
            Self::Narrow
        }
    }

    #[must_use]
    pub fn fold(self, character: char) -> char {
        match self {
            Self::Exact => character,
            Self::Narrow => character.to_ascii_uppercase(),
            Self::Broad => {
                let upper = only(character.to_uppercase(), character);
                only(upper.to_lowercase(), upper)
            }
        }
    }
}

fn only(mut mapped: impl Iterator<Item = char>, otherwise: char) -> char {
    match (mapped.next(), mapped.next()) {
        (Some(single), None) => single,
        _ => otherwise,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Syntax {
    Winapp2,
    Glob,
}

/// `*` is any run of characters and `?` exactly one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wildcard {
    pattern: Vec<char>,
    folding: Folding,
    skip_dotted: bool,
}

impl Wildcard {
    #[must_use]
    pub fn new(pattern: &str, folding: Folding) -> Self {
        Self::compile(pattern, folding, Syntax::Winapp2)
    }

    pub(crate) fn compile(pattern: &str, folding: Folding, syntax: Syntax) -> Self {
        let pattern = match (syntax, pattern) {
            (Syntax::Winapp2, "*.*") => "*",
            _ => pattern,
        };
        Self {
            skip_dotted: syntax == Syntax::Glob && !pattern.starts_with('.'),
            pattern: pattern
                .chars()
                .map(|character| folding.fold(character))
                .collect(),
            folding,
        }
    }

    #[must_use]
    pub fn is_pattern(text: &str) -> bool {
        text.contains(['*', '?'])
    }

    #[must_use]
    pub fn matches(&self, name: &str) -> bool {
        if self.skip_dotted && name.starts_with('.') {
            return false;
        }
        let name: Vec<char> = name
            .chars()
            .map(|character| self.folding.fold(character))
            .collect();
        if Self::matches_chars(&self.pattern, &name, &[]) {
            return true;
        }
        // APFS also equates decomposed accents and some multi-character case mappings.
        #[cfg(target_os = "macos")]
        if self.folding == Folding::Broad
            && self.pattern.iter().chain(&name).any(|ch| !ch.is_ascii())
        {
            use unicode_normalization::UnicodeNormalization;

            let normalized = |chars: &[char]| -> Vec<char> {
                chars
                    .iter()
                    .copied()
                    .nfd()
                    .flat_map(char::to_uppercase)
                    .nfc()
                    .collect()
            };
            let pattern = normalized(&self.pattern);
            if Self::matches_chars(&pattern, &normalized(&name), &[]) {
                return true;
            }
            if pattern.contains(&'?') {
                let canonical: Vec<_> = name.iter().copied().nfc().collect();
                let decomposed: Vec<_> = name.iter().copied().nfd().collect();
                let spellings = [name.as_slice(), &canonical, &decomposed];
                // Composition can join two input scalars. Decomposition can reorder their marks.
                if Self::matches_spelling(&pattern, spellings, true) {
                    return true;
                }
                let pattern: Vec<_> = pattern.into_iter().nfd().collect();
                return Self::matches_spelling(&pattern, spellings, false);
            }
        }
        false
    }

    #[cfg(target_os = "macos")]
    fn matches_spelling(pattern: &[char], spellings: [&[char]; 3], compose: bool) -> bool {
        use unicode_normalization::UnicodeNormalization;

        let mut expanded = Vec::new();
        let mut ends = Vec::new();
        for spelling in spellings {
            expanded.clear();
            ends.clear();
            for &character in spelling {
                let upper = std::iter::once(character)
                    .nfd()
                    .flat_map(char::to_uppercase);
                if compose {
                    expanded.extend(upper.nfc());
                } else {
                    expanded.extend(upper.nfd());
                }
                // '?' consumes one original scalar including its full case mapping.
                ends.resize(expanded.len(), expanded.len());
            }
            if Self::matches_chars(pattern, &expanded, &ends) {
                return true;
            }
        }
        false
    }

    fn matches_chars(pattern: &[char], name: &[char], ends: &[usize]) -> bool {
        let mut pattern_index = 0;
        let mut name_index = 0;
        let mut retry: Option<(usize, usize)> = None;
        while name_index < name.len() {
            match pattern.get(pattern_index) {
                Some('*') => {
                    pattern_index += 1;
                    retry = Some((pattern_index, name_index + 1));
                }
                Some('?') => {
                    pattern_index += 1;
                    name_index = ends.get(name_index).copied().unwrap_or(name_index + 1);
                }
                Some(&expected) if expected == name[name_index] => {
                    pattern_index += 1;
                    name_index += 1;
                }
                _ => {
                    let Some((after_star, resume_at)) = retry else {
                        return false;
                    };
                    pattern_index = after_star;
                    name_index = resume_at;
                    retry = Some((after_star, resume_at + 1));
                }
            }
        }
        pattern[pattern_index..]
            .iter()
            .all(|&character| character == '*')
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case::exact_name("Web Data", "Web Data")]
    #[case::letter_case_is_ignored("*.LOG", "debug.log")]
    #[case::letter_case_is_ignored_in_the_name("*.log", "DEBUG.LOG")]
    #[case::star_covers_letters_of_any_script("*.log", "Отчёт.LOG")]
    #[case::non_ascii_letters_in_the_same_case("*.журнал", "Отчёт.журнал")]
    #[case::star_stands_for_nothing("*.log", ".log")]
    #[case::star_at_the_end("cache*", "cache")]
    #[case::star_in_the_middle("data_*.bin", "data_0001.bin")]
    #[case::star_spans_dots("*.log", "a.b.c.log")]
    #[case::several_stars("*klcp_*.tmp", "xklcp_itp_1.tmp")]
    #[case::star_needs_backtracking("*ab*abc", "ababxababc")]
    #[case::question_mark("f_00000?", "f_000001")]
    #[case::everything("*", "anything at all")]
    #[case::everything_matches_empty("*", "")]
    #[case::star_dot_star_matches_a_dotted_name("*.*", "index.dat")]
    #[case::star_dot_star_matches_a_name_without_dot("*.*", "f_000001")]
    #[case::extension_with_trailing_star("*.log*", "app.log.1")]
    #[case::extension_with_trailing_star_and_nothing_after("*.log*", "app.log")]
    #[case::question_mark_takes_a_letter_whose_lowercase_is_two_characters("?.tmp", "İ.tmp")]
    #[case::question_mark_takes_a_letter_whose_uppercase_is_two_characters("?.tmp", "ß.tmp")]
    #[case::question_mark_takes_a_character_outside_the_basic_plane("?.tmp", "😀.tmp")]
    fn name_fits_the_pattern_under_either_folding(#[case] pattern: &str, #[case] name: &str) {
        assert!(Wildcard::new(pattern, Folding::Narrow).matches(name));
        assert!(Wildcard::new(pattern, Folding::Broad).matches(name));
    }

    #[rstest]
    #[case::different_name("Web Data", "Web Data-journal")]
    #[case::prefix_only("cache", "cache2")]
    #[case::wrong_extension("*.log", "debug.log.bak")]
    #[case::extension_without_dot("*.log", "catalog")]
    #[case::question_mark_needs_a_character("f_00000?", "f_00000")]
    #[case::question_mark_takes_one_character_only("f_?", "f_12")]
    #[case::normalization_preserves_a_different_accent("?é.tmp", "ße\u{300}.tmp")]
    #[case::a_missing_accent_is_not_a_different_spelling("résumé.tmp", "résume.tmp")]
    #[case::empty_pattern("", "a")]
    #[case::star_dot_star_inside_a_longer_pattern_keeps_its_dot("a*.*", "abc")]
    #[case::literal_dot_is_required("a.b", "aXb")]
    fn name_does_not_fit_the_pattern_under_either_folding(
        #[case] pattern: &str,
        #[case] name: &str,
    ) {
        assert!(!Wildcard::new(pattern, Folding::Narrow).matches(name));
        assert!(!Wildcard::new(pattern, Folding::Broad).matches(name));
    }

    #[rstest]
    #[case("İ.tmp", "i\u{307}.tmp")]
    #[case("ß.tmp", "SS.tmp")]
    #[case("?é.tmp", "ße\u{301}.tmp")]
    #[case("?\u{301}SS.tmp", "e\u{301}ß.tmp")]
    #[case("?\u{301}SS.tmp", "éß.tmp")]
    #[case("?SS.tmp", "ßß.tmp")]
    #[case("ß?.tmp", "SSß.tmp")]
    #[case("??á\u{338}SS.tmp", "ßéá\u{338}ß.tmp")]
    #[case("ΐ.tmp", "Ϊ\u{301}.tmp")]
    #[case("*résumé.tmp", "a-re\u{301}sume\u{301}.tmp")]
    fn only_macos_exclusions_accept_expanded_spellings(#[case] pattern: &str, #[case] name: &str) {
        // A wildcard can consume a single character whose uppercase form has several scalars.
        for (mask, file) in [
            (pattern.to_owned(), name.to_owned()),
            (format!("?{pattern}*"), format!("ß{name}end")),
            (format!("*{pattern}?"), format!("start{name}ﬃ")),
        ] {
            for targets in [Folding::Narrow, Folding::Exact] {
                assert!(
                    !Wildcard::new(&mask, targets).matches(&file),
                    "{mask} / {file}"
                );
            }
            assert_eq!(
                Wildcard::new(&mask, Folding::Broad).matches(&file),
                cfg!(target_os = "macos"),
                "{mask} / {file}"
            );
        }
    }

    #[rstest]
    #[case::cyrillic("*.журнал", "Отчёт.ЖУРНАЛ")]
    #[case::accented_latin("résumé.tmp", "RÉSUMÉ.TMP")]
    #[case::long_s("s.tmp", "ſ.tmp")]
    #[case::dotless_i("I.tmp", "ı.tmp")]
    #[case::kelvin_sign("k.tmp", "\u{212a}.tmp")]
    #[case::greek_letter_whose_uppercase_is_two_characters("ᾼ.tmp", "ᾳ.tmp")]
    #[case::titlecase_digraph("ǆ.tmp", "ǅ.tmp")]
    fn non_ascii_letter_case_is_ignored_by_broad_folding_only(
        #[case] pattern: &str,
        #[case] name: &str,
    ) {
        assert!(!Wildcard::new(pattern, Folding::Narrow).matches(name));
        assert!(Wildcard::new(pattern, Folding::Broad).matches(name));
    }

    #[rstest]
    #[case::same_case("*.Log", "app.Log", true)]
    #[case::different_case_in_a_literal_part("*.log", "app.LOG", false)]
    #[case::different_case_under_a_star("*.log", "APP.log", true)]
    #[case::question_mark("?.log", "A.log", true)]
    fn exact_folding_ignores_no_letter_case(
        #[case] pattern: &str,
        #[case] name: &str,
        #[case] expected: bool,
    ) {
        assert_eq!(
            Wildcard::new(pattern, Folding::Exact).matches(name),
            expected
        );
    }

    #[rstest]
    #[case("Chrome*", true)]
    #[case("f_00000?", true)]
    #[case("User Data", false)]
    #[case("", false)]
    fn is_pattern_looks_for_star_and_question_mark(#[case] text: &str, #[case] expected: bool) {
        assert_eq!(Wildcard::is_pattern(text), expected);
    }

    #[test]
    fn narrow_never_exceeds_the_file_system_and_broad_never_falls_short_of_it() {
        let directory = tempfile::TempDir::new().unwrap();
        let pairs = [
            ("a", "A"),
            ("z", "Z"),
            ("я", "Я"),
            ("é", "É"),
            ("ω", "Ω"),
            ("ÿ", "Ÿ"),
            ("ⱥ", "Ⱥ"),
            ("ɐ", "Ɐ"),
            ("ς", "Σ"),
            ("ß", "SS"),
            ("ß", "ẞ"),
            ("İ", "i"),
            ("ı", "I"),
            ("\u{212a}", "k"),
            ("ſ", "S"),
            ("µ", "Μ"),
            ("ǆ", "ǅ"),
            ("ᲀ", "В"),
            ("ꭰ", "Ꭰ"),
            ("ა", "Ა"),
            ("ꞔ", "Ꞔ"),
            ("ʂ", "Ʂ"),
            ("ᾳ", "ᾼ"),
            ("ᾀ", "ᾈ"),
            ("ῳ", "ῼ"),
            ("ǆ", "Ǆ"),
            ("ǅ", "Ǆ"),
            ("ΐ", "Ϊ́"),
            ("a", "b"),
            ("same", "same"),
        ];

        let same_on_disk: Vec<(&str, &str)> = pairs
            .into_iter()
            .enumerate()
            .filter(|(index, (stored, asked))| {
                let folder = directory.path().join(index.to_string());
                std::fs::create_dir(&folder).unwrap();
                std::fs::write(folder.join(stored), b"").unwrap();
                folder.join(asked).exists()
            })
            .map(|(_, pair)| pair)
            .collect();
        let equal = |folding: Folding, (stored, asked): (&str, &str)| {
            Wildcard::new(asked, folding).matches(stored)
        };
        let folding = Folding::of_targets(!same_on_disk.contains(&("a", "A")));
        let narrow_too_wide: Vec<(&str, &str)> = pairs
            .into_iter()
            .filter(|&pair| equal(folding, pair) && !same_on_disk.contains(&pair))
            .collect();
        let broad_too_tight: Vec<(&str, &str)> = same_on_disk
            .iter()
            .copied()
            .filter(|&pair| !equal(Folding::Broad, pair))
            .collect();

        assert_eq!(narrow_too_wide, []);
        assert_eq!(broad_too_tight, []);
        #[cfg(windows)]
        assert!(same_on_disk.contains(&("я", "Я")));
        #[cfg(target_os = "linux")]
        assert_eq!(folding, Folding::Exact);
        assert!(!same_on_disk.contains(&("ı", "I")));
        assert!(!same_on_disk.contains(&("a", "b")));
    }

    fn reference_match(pattern: &[char], name: &[char]) -> bool {
        match (pattern, name) {
            ([], []) => true,
            (['*', rest @ ..], _) => {
                reference_match(rest, name)
                    || (!name.is_empty() && reference_match(pattern, &name[1..]))
            }
            (['?', rest @ ..], [_, tail @ ..]) => reference_match(rest, tail),
            ([expected, rest @ ..], [actual, tail @ ..]) => {
                expected == actual && reference_match(rest, tail)
            }
            _ => false,
        }
    }

    fn uppercase_characters(text: &str) -> Vec<char> {
        text.to_uppercase().chars().collect()
    }

    proptest! {
        #[test]
        fn agrees_with_the_recursive_definition(pattern in "[ab*?.]{0,8}", name in "[abAB.]{0,10}") {
            let effective = if pattern == "*.*" { "*" } else { pattern.as_str() };
            let expected = reference_match(&uppercase_characters(effective), &uppercase_characters(&name));

            prop_assert_eq!(Wildcard::new(&pattern, Folding::Narrow).matches(&name), expected);
            prop_assert_eq!(Wildcard::new(&pattern, Folding::Broad).matches(&name), expected);
        }
    }

    #[test]
    fn glob_respects_hidden_names_and_the_parent_case_policy() {
        for sensitive in [true, false] {
            let mask = Wildcard::compile("*.txt", Folding::of_targets(sensitive), Syntax::Glob);
            assert!(!mask.matches(".hidden.txt"));
            assert_eq!(mask.matches("file.TXT"), !sensitive);
        }
    }
}
