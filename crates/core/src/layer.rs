//! How rules of several files come together: a further rule base beside the first, and the
//! user's own rules over them all.

use std::collections::HashSet;
use std::path::Path;

use crate::rule::{Origin, Rule};
use crate::{cleanerml, winapp2};

/// How many own rules stand among the rules, and how many of those replaced a rule of the base.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Laid {
    pub own: usize,
    pub replacing: usize,
}

/// What a file of own rules gave: its rules and, a line each, what of it was left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Own {
    pub rules: Vec<Rule>,
    pub left_out: Vec<String>,
    /// Why a command that names the file is not to go on: a part of a Winapp2 file was left out,
    /// or the `CleanerML` file has no usable option for this platform.
    pub refusal: Option<String>,
}

#[must_use]
pub fn is_cleanerml(file: &Path) -> bool {
    file.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("xml"))
}

/// A file whose name ends in `.xml` is read as `CleanerML`, any other as Winapp2.
#[must_use]
pub fn read(file: &Path, source: &str) -> Own {
    if is_cleanerml(file) {
        let read = cleanerml::parse(source);
        let of_the_file = read
            .left_out
            .iter()
            .find(|left| read.rules.is_empty() || left.why.is_of_the_file());
        return Own {
            rules: read.rules,
            refusal: of_the_file.map(ToString::to_string),
            left_out: read.left_out.iter().map(ToString::to_string).collect(),
        };
    }
    let read = winapp2::parse(source);
    let left_out: Vec<String> = read.diagnostics.iter().map(ToString::to_string).collect();
    Own {
        rules: read.rules,
        refusal: left_out.first().cloned(),
        left_out,
    }
}

/// Adds the rules of a further rule base after the rules there are. One whose name, ASCII case
/// aside, a rule before it has is left out: the count of those is what comes back.
pub fn lay_beside(rules: &mut Vec<Rule>, further: Vec<Rule>) -> usize {
    let taken: HashSet<String> = rules.iter().map(|rule| lowered(&rule.name)).collect();
    let (before, offered) = (rules.len(), further.len());
    let free = further.into_iter();
    rules.extend(free.filter(|rule| !taken.contains(&lowered(&rule.name))));
    offered - (rules.len() - before)
}

fn lowered(name: &str) -> String {
    name.to_ascii_lowercase()
}

#[must_use]
pub fn duplicate_name(rules: &[Rule]) -> Option<&str> {
    let mut seen = HashSet::with_capacity(rules.len());
    let mut names = rules.iter().map(|rule| rule.name.as_str());
    names.find(|name| !seen.insert(lowered(name)))
}

/// An own rule replaces every rule of its name, ASCII case aside, where the first of them stood,
/// or follows the last rule. Of own rules of one name the last stands.
pub fn lay_over(rules: &mut Vec<Rule>, own: Vec<Rule>) -> Laid {
    for mut rule in own {
        let named_so = |other: &Rule| other.name.eq_ignore_ascii_case(&rule.name);
        let place = rules.iter().position(named_so);
        let is_of_base = |other: &Rule| named_so(other) && other.origin != Origin::Own;
        let replaces_base = rules.iter().any(is_of_base);
        rules.retain(|other| !named_so(other));
        rule.origin = if replaces_base {
            Origin::OwnOverBase
        } else {
            Origin::Own
        };
        rules.insert(place.unwrap_or(rules.len()), rule);
    }
    let count = |origin| rules.iter().filter(|rule| rule.origin == origin).count();
    let replacing = count(Origin::OwnOverBase);
    Laid {
        own: count(Origin::Own) + replacing,
        replacing,
    }
}

/// An own rule of the name stands. No rule is added to none, so a window without rules says so.
pub fn lay_built_in(rules: &mut Vec<Rule>, built_in: Vec<Rule>) {
    for rule in built_in {
        let named_so = |other: &Rule| other.name.eq_ignore_ascii_case(&rule.name);
        let is_own = |origin: Origin| matches!(origin, Origin::Own | Origin::OwnOverBase);
        let has_an_own = rules
            .iter()
            .any(|other| named_so(other) && is_own(other.origin));
        if rules.is_empty() || has_an_own {
            continue;
        }
        let place = rules.iter().position(named_so);
        rules.retain(|other| !named_so(other));
        rules.insert(place.unwrap_or(rules.len()), rule);
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::base::Base;

    fn named(names: &[&str]) -> Vec<Rule> {
        names.iter().map(|name| Rule::new(*name)).collect()
    }

    fn told(rules: &[Rule]) -> Vec<(&str, Origin)> {
        let told = rules.iter();
        told.map(|rule| (rule.name.as_str(), rule.origin)).collect()
    }

    #[test]
    fn rule_of_a_further_base_is_left_out_when_a_rule_before_it_has_its_name() {
        let mut rules = named(&["Alpha", "Beta", "alpha"]);
        let mut further = named(&["ALPHA", "Gamma", "gamma", "beta"]);
        for rule in &mut further {
            rule.origin = Origin::Base(Base::Winapp3);
        }
        let mut alone = Vec::new();

        let left_out = lay_beside(&mut rules, further.clone());
        let none_left_out = lay_beside(&mut alone, further);

        let (first, further) = (Origin::Base(Base::Winapp2), Origin::Base(Base::Winapp3));
        let expected = [
            ("Alpha", first),
            ("Beta", first),
            ("alpha", first),
            ("Gamma", further),
            ("gamma", further),
        ];
        assert_eq!(told(&rules), expected);
        assert_eq!((left_out, none_left_out, alone.len()), (2, 0, 4));
    }

    #[test]
    fn rule_of_the_program_takes_the_place_of_a_rule_of_a_base_and_yields_to_an_own_one() {
        let of_the_program = |names: &[&str]| {
            let mut rules = named(names);
            for rule in &mut rules {
                rule.origin = Origin::BuiltIn;
            }
            rules
        };
        let mut rules = named(&["Alpha", "Bin", "bin", "Gamma"]);
        let mut with_an_own = named(&["Alpha", "Bin"]);
        lay_over(&mut with_an_own, named(&["bin", "Mine"]));
        let mut none = Vec::new();

        lay_built_in(&mut rules, of_the_program(&["BIN", "Delta"]));
        lay_built_in(&mut with_an_own, of_the_program(&["Bin", "MINE"]));
        lay_built_in(&mut none, of_the_program(&["Bin"]));
        let mut only_own = Vec::new();
        lay_over(&mut only_own, named(&["Mine"]));
        lay_built_in(&mut only_own, of_the_program(&["Bin"]));

        let base = Origin::Base(Base::Winapp2);
        let expected = [
            ("Alpha", base),
            ("BIN", Origin::BuiltIn),
            ("Gamma", base),
            ("Delta", Origin::BuiltIn),
        ];
        assert_eq!(told(&rules), expected);
        let kept = [
            ("Alpha", base),
            ("bin", Origin::OwnOverBase),
            ("Mine", Origin::Own),
        ];
        assert_eq!(told(&with_an_own), kept);
        assert_eq!(told(&none), []);
        let beside_an_own = [("Mine", Origin::Own), ("Bin", Origin::BuiltIn)];
        assert_eq!(told(&only_own), beside_an_own);
    }

    #[test]
    fn own_rule_takes_the_place_of_the_rules_of_its_name_and_a_new_one_follows_the_last() {
        let mut rules = named(&["Alpha", "Beta", "alpha", "Gamma"]);
        let mut beta = Rule::new("BETA");
        beta.warning = Some("mine".to_owned());

        let laid = lay_over(
            &mut rules,
            vec![Rule::new("ALPHA"), Rule::new("Delta"), beta],
        );

        let expected = [
            ("ALPHA", Origin::OwnOverBase),
            ("BETA", Origin::OwnOverBase),
            ("Gamma", Origin::Base(Base::Winapp2)),
            ("Delta", Origin::Own),
        ];
        assert_eq!(told(&rules), expected);
        assert_eq!(rules[1].warning.as_deref(), Some("mine"));
        assert_eq!((laid.own, laid.replacing), (3, 2));
    }

    #[test]
    fn of_own_rules_that_share_a_name_the_last_stands_and_it_remembers_the_base() {
        let mut over_base = named(&["Alpha", "Beta"]);
        let mut beside_base = named(&["Alpha"]);
        let twice = |warning: &str| {
            let mut rule = Rule::new("Beta");
            rule.warning = Some(warning.to_owned());
            rule
        };

        let over = lay_over(&mut over_base, vec![twice("first"), twice("second")]);
        let beside = lay_over(&mut beside_base, vec![twice("first"), twice("second")]);
        let nothing = lay_over(&mut beside_base, Vec::new());

        let expected = [
            ("Alpha", Origin::Base(Base::Winapp2)),
            ("Beta", Origin::OwnOverBase),
        ];
        assert_eq!(told(&over_base), expected);
        assert_eq!(over_base[1].warning.as_deref(), Some("second"));
        assert_eq!((over.own, over.replacing), (1, 1));
        let expected = [
            ("Alpha", Origin::Base(Base::Winapp2)),
            ("Beta", Origin::Own),
        ];
        assert_eq!(told(&beside_base), expected);
        assert_eq!(beside_base[1].warning.as_deref(), Some("second"));
        assert_eq!(
            (beside, nothing),
            (
                Laid {
                    own: 1,
                    replacing: 0
                },
                beside
            )
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 128,
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        /// The model: of the own rules of a name the last, where the first rule of that name
        /// stood in the base, or after the base in the order the names first came.
        #[test]
        fn rules_laid_over_are_what_a_model_of_laying_says_whatever_the_names(
            base in prop::collection::vec("[a-dA-D]{1,2}", 0..12),
            own in prop::collection::vec("[a-dA-D]{1,2}", 0..12),
        ) {
            let marked = |names: &[String], from: &str| {
                let marked = names.iter().enumerate().map(|(place, name)| {
                    let mut rule = Rule::new(name);
                    rule.warning = Some(format!("{from} {place}"));
                    rule
                });
                marked.collect::<Vec<Rule>>()
            };
            let same = |left: &str, right: &str| left.to_lowercase() == right.to_lowercase();
            let last_of = |name: &str| own.iter().rposition(|other| same(other, name));
            let mut expected = Vec::new();
            for (place, name) in base.iter().enumerate() {
                let is_first = !base[..place].iter().any(|before| same(before, name));
                match last_of(name) {
                    Some(last) if is_first => {
                        expected.push((own[last].clone(), format!("own {last}"), Origin::OwnOverBase));
                    }
                    Some(_) => {}
                    None => expected.push((name.clone(), format!("base {place}"), Origin::Base(Base::Winapp2))),
                }
            }
            for (place, name) in own.iter().enumerate() {
                let is_first = !own[..place].iter().any(|before| same(before, name));
                let is_new = !base.iter().any(|other| same(other, name));
                let last = last_of(name).filter(|_| is_first && is_new);
                expected.extend(last.map(|last| (own[last].clone(), format!("own {last}"), Origin::Own)));
            }

            let mut rules = marked(&base, "base");
            let laid = lay_over(&mut rules, marked(&own, "own"));

            let told = rules.iter().map(|rule| {
                (rule.name.clone(), rule.warning.clone().unwrap_or_default(), rule.origin)
            });
            prop_assert_eq!(told.collect::<Vec<_>>(), expected.clone());
            let count = |origin| expected.iter().filter(|rule| rule.2 == origin).count();
            let replacing = count(Origin::OwnOverBase);
            let own = count(Origin::Own) + replacing;
            prop_assert_eq!(laid, Laid { own, replacing });
        }
    }

    #[test]
    fn file_of_own_rules_is_read_as_cleanerml_when_its_name_ends_in_xml_and_as_winapp2_otherwise() {
        let winapp2 = "[Mine *]\nDetectFile=C:\\\nFileKey1=C:\\Mine|*\n\n[Wrong *]\nBogus=1\n";
        let action = r#"<action command="delete" search="walk.files" path="~/Mine/Cache"/>"#;
        let registry = r#"<action command="winreg" path="HKCU\Software\Mine"/>"#;
        let cleanerml = format!(
            "<cleaner id=\"mine\"><option id=\"cache\"><label>Cache</label>{action}{registry}\
             </option></cleaner>"
        );

        let ini = read(Path::new(r"C:\Rules\Mine.ini"), winapp2);
        let xml = read(Path::new(r"C:\Rules\Mine.XML"), &cleanerml);
        let misnamed = read(Path::new(r"C:\Rules\Mine.ini"), &cleanerml);

        let names = |own: &Own| -> Vec<String> {
            let names = own.rules.iter().map(|rule| rule.name.clone());
            names.collect()
        };
        assert_eq!(
            (names(&ini), ini.left_out.len(), ini.refusal.as_ref()),
            (vec!["Mine".to_owned()], 1, ini.left_out.first())
        );
        assert!(
            ini.left_out[0].starts_with("line 6 [Wrong]: "),
            "{:?}",
            ini.left_out
        );
        assert_eq!(
            (names(&xml), xml.refusal.as_ref()),
            (vec!["mine Cache".to_owned()], None)
        );
        let said = "line 1 [mine Cache]: the command `winreg` is not one this program carries \
                    out, only `delete` is";
        assert_eq!(xml.left_out, [said]);
        assert!(misnamed.rules.is_empty() && misnamed.refusal.is_some());
        let unsupported = read(Path::new("empty.xml"), "<cleaner id=\"empty\"/>");
        assert_eq!(unsupported.rules, []);
        assert_eq!(unsupported.refusal.as_ref(), unsupported.left_out.first());
        assert!(unsupported.refusal.is_some());
        let no_cleaner = read(Path::new(r"C:\Rules\Mine.xml"), "<rules/>");
        let said = "line 1 [cleaner]: the file does not open with a `cleaner`";
        assert_eq!(no_cleaner.refusal.as_deref(), Some(said));
        assert_eq!(no_cleaner.left_out, [said]);
    }
}
