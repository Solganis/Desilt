use std::cell::Cell;
use std::collections::HashMap;
use std::fmt::{Display, Write};
use std::sync::OnceLock;

pub(crate) mod diagnostics;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    English,
    German,
    Spanish,
    French,
    Polish,
    Portuguese,
    Russian,
    Ukrainian,
    Italian,
    Turkish,
    Chinese,
    Japanese,
    Korean,
}

impl Language {
    pub const ALL: [Self; 13] = [
        Self::English,
        Self::German,
        Self::Spanish,
        Self::French,
        Self::Polish,
        Self::Portuguese,
        Self::Russian,
        Self::Ukrainian,
        Self::Italian,
        Self::Turkish,
        Self::Chinese,
        Self::Japanese,
        Self::Korean,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::German => "Deutsch",
            Self::Spanish => "Español",
            Self::French => "Français",
            Self::Polish => "Polski",
            Self::Portuguese => "Português (Brasil)",
            Self::Russian => "Русский",
            Self::Ukrainian => "Українська",
            Self::Italian => "Italiano",
            Self::Turkish => "Türkçe",
            Self::Chinese => "简体中文",
            Self::Japanese => "日本語",
            Self::Korean => "한국어",
        }
    }

    pub const fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::German => "de",
            Self::Spanish => "es",
            Self::French => "fr",
            Self::Polish => "pl",
            Self::Portuguese => "pt-BR",
            Self::Russian => "ru",
            Self::Ukrainian => "uk",
            Self::Italian => "it",
            Self::Turkish => "tr",
            Self::Chinese => "zh-CN",
            Self::Japanese => "ja",
            Self::Korean => "ko",
        }
    }

    pub(crate) fn source(self) -> &'static str {
        match self {
            Self::English => "",
            Self::German => include_str!("locale/de.txt"),
            Self::Spanish => include_str!("locale/es.txt"),
            Self::French => include_str!("locale/fr.txt"),
            Self::Polish => include_str!("locale/pl.txt"),
            Self::Portuguese => include_str!("locale/pt-BR.txt"),
            Self::Russian => include_str!("ru.txt"),
            Self::Ukrainian => include_str!("locale/uk.txt"),
            Self::Italian => include_str!("locale/it.txt"),
            Self::Turkish => include_str!("locale/tr.txt"),
            Self::Chinese => include_str!("locale/zh-CN.txt"),
            Self::Japanese => include_str!("locale/ja.txt"),
            Self::Korean => include_str!("locale/ko.txt"),
        }
    }

    fn labels(self) -> &'static HashMap<&'static str, &'static str> {
        type Labels = OnceLock<HashMap<&'static str, &'static str>>;
        static CATALOGS: [Labels; Language::ALL.len()] =
            [const { OnceLock::new() }; Language::ALL.len()];
        CATALOGS[self as usize].get_or_init(|| {
            self.source()
                .lines()
                .filter_map(|row| row.split_once('|'))
                .collect()
        })
    }

    pub const fn separator(self) -> char {
        match self {
            Self::English | Self::Chinese | Self::Japanese | Self::Korean => ',',
            Self::German | Self::Portuguese | Self::Italian | Self::Turkish => '.',
            Self::Spanish | Self::French | Self::Polish | Self::Russian | Self::Ukrainian => ' ',
        }
    }

    fn form(self, number: usize) -> usize {
        match self {
            Self::Russian | Self::Ukrainian | Self::Polish => match (number % 100, number % 10) {
                (11..=14, _) => 2,
                (_, 1) if number == 1 || self != Self::Polish => 0,
                (_, 2..=4) => 1,
                _ => 2,
            },
            Self::French | Self::Portuguese => usize::from(number > 1),
            Self::Turkish | Self::Chinese | Self::Japanese | Self::Korean => 0,
            _ => usize::from(number != 1),
        }
    }
}

thread_local! {
    static CURRENT: Cell<Language> = const { Cell::new(Language::English) };
}

pub fn set(language: Language) {
    CURRENT.set(language);
}

pub fn current() -> Language {
    CURRENT.get()
}

pub fn tr(text: &str) -> &str {
    let language = current();
    if language == Language::English {
        return text;
    }
    language.labels().get(text).copied().unwrap_or(text)
}

/// Interpolate only the template. A file name or error message may itself contain braces.
pub fn message(template: &str, values: &[&dyn Display]) -> String {
    let mut parts = tr(template).split("{}");
    let mut result = String::with_capacity(template.len());
    result.push_str(parts.next().unwrap_or_default());
    for value in values {
        let _ = write!(result, "{value}");
        result.push_str(parts.next().unwrap_or_default());
    }
    result
}

pub fn count(number: usize, noun: &str) -> Option<&'static str> {
    let language = current();
    language
        .labels()
        .get(noun)?
        .split('/')
        .nth(language.form(number))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogs_have_matching_unique_keys_arguments_and_number_forms() {
        let expected = Language::Russian.labels();
        for language in Language::ALL {
            let labels = language.labels();
            assert_eq!(
                labels.len(),
                language.source().lines().count(),
                "{language:?}"
            );
            if language == Language::English {
                continue;
            }
            assert_eq!(labels.len(), expected.len(), "{language:?}");
            for (&key, &value) in expected {
                assert!(labels.contains_key(key), "{language:?}: missing {key}");
                let text = labels[key];
                assert!(!text.trim().is_empty(), "{language:?}: {key}");
                assert_eq!(
                    key.matches("{}").count(),
                    text.matches("{}").count(),
                    "{language:?}: {key}"
                );
                if value.matches('/').count() == 2 {
                    assert_eq!(
                        text.split('/').count(),
                        language.form(5) + 1,
                        "{language:?}: {key}"
                    );
                    assert!(text.split('/').all(|form| !form.trim().is_empty()));
                }
            }
        }
    }

    #[test]
    fn interface_copy_omits_sentence_periods_and_ellipses() {
        for language in Language::ALL {
            for (&key, &value) in language.labels() {
                for text in [key, value] {
                    assert!(
                        !text.contains(['。', '…'])
                            && !text.split_whitespace().any(|word| word.ends_with('.')),
                        "{language:?}: {text}"
                    );
                }
            }
        }
    }

    #[test]
    fn russian_plural_forms_and_untranslated_names() {
        set(Language::Russian);
        assert_eq!(tr("Scan"), "Сканировать");
        assert_eq!(tr("Foo"), "Foo");
        assert_eq!(
            [1, 2, 11, 14, 23, 25].map(|n| count(n, "rule").unwrap()),
            [
                "правило",
                "правила",
                "правил",
                "правил",
                "правила",
                "правил"
            ]
        );
        assert_eq!(count(1, "other"), None);
        assert_eq!(
            message("From {}: {}", &[&"{}", &"a{b}"]),
            "Источник {} · a{b}"
        );
        let path = r"C:\Tools\.NET\1.2.3\cache.db";
        assert_eq!(
            message("`{}` is protected and no rule may clean it", &[&path]),
            format!("Путь `{path}` защищён от очистки всеми правилами")
        );
        set(Language::English);
    }

    #[test]
    fn languages_use_distinct_forms_for_zero_and_twenty_one() {
        for (language, forms) in [
            (Language::German, [1, 0, 1, 1, 1, 1]),
            (Language::Italian, [1, 0, 1, 1, 1, 1]),
            (Language::Turkish, [0; 6]),
            (Language::Chinese, [0; 6]),
            (Language::Japanese, [0; 6]),
            (Language::Korean, [0; 6]),
            (Language::French, [0, 0, 1, 1, 1, 1]),
            (Language::Portuguese, [0, 0, 1, 1, 1, 1]),
            (Language::Polish, [2, 0, 1, 2, 2, 1]),
            (Language::Ukrainian, [2, 0, 1, 2, 0, 1]),
        ] {
            assert_eq!([0, 1, 2, 12, 21, 22].map(|n| language.form(n)), forms);
        }
    }
}
