//! Which rules of a rule file a command works on.

use anyhow::{Result, bail};
use desilt_core::class::Class;
use desilt_core::layer;
use desilt_core::rule::Rule;

#[derive(Debug, Default)]
pub struct Selection {
    pub names: Vec<String>,
    pub classes: Vec<Class>,
    pub except: Vec<String>,
}

impl Selection {
    pub fn names(&self, rule: &Rule) -> bool {
        self.names
            .iter()
            .any(|name| rule.name.eq_ignore_ascii_case(name.trim()))
    }

    /// `true` when neither a rule nor a class was named, which stands for every rule.
    pub fn is_everything(&self) -> bool {
        self.names.is_empty() && self.classes.is_empty()
    }

    /// The chosen rules, in the order of the rule file. A name that fits no rule is an error.
    pub fn of(&self, mut rules: Vec<Rule>) -> Result<Vec<Rule>> {
        let is_named = |rule: &Rule, name: &String| rule.name.eq_ignore_ascii_case(name.trim());
        let mut named = self.names.iter().chain(&self.except);
        let unknown = named.find(|name| !rules.iter().any(|rule| is_named(rule, name)));
        if let Some(unknown) = unknown {
            bail!("there is no rule named `{unknown}`");
        }
        rules.retain(|rule| {
            let is_chosen =
                self.is_everything() || self.names(rule) || self.classes.contains(&Class::of(rule));
            is_chosen && !self.except.iter().any(|name| is_named(rule, name))
        });
        if let Some(name) = layer::duplicate_name(&rules) {
            bail!("more than one selected rule is named `{name}`");
        }
        Ok(rules)
    }
}

#[cfg(test)]
mod tests {
    use desilt_core::winapp2;

    use super::*;

    const RULES: &str = "\
[Browser Caches *]\nDetectFile=C:\\\nFileKey1=C:\\A|*\n
[Browser Cookies *]\nDetectFile=C:\\\nFileKey1=C:\\B|*\n
[Program *]\nDetectFile=C:\\\nFileKey1=C:\\C|*\n
[Program Logs *]\nDetectFile=C:\\\nFileKey1=C:\\D|*\n";

    fn chosen(names: &[&str], classes: &[Class], except: &[&str]) -> Result<Vec<String>> {
        let owned = |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect();
        let selection = Selection {
            names: owned(names),
            classes: classes.to_vec(),
            except: owned(except),
        };
        let rules = selection.of(winapp2::parse(RULES).rules)?;
        Ok(rules.into_iter().map(|rule| rule.name).collect())
    }

    #[test]
    fn nothing_named_stands_for_every_rule() {
        let all = [
            "Browser Caches",
            "Browser Cookies",
            "Program",
            "Program Logs",
        ];

        assert_eq!(chosen(&[], &[], &[]).unwrap(), all);
        assert!(Selection::default().is_everything());
    }

    #[test]
    fn rules_are_chosen_by_name_and_by_class_and_keep_the_order_of_the_file() {
        let by_class = chosen(&[], &[Class::Junk], &[]).unwrap();
        let by_both = chosen(&[" program "], &[Class::Personal, Class::Junk], &[]).unwrap();
        let by_name = chosen(&["PROGRAM LOGS", "Browser Caches"], &[], &[]).unwrap();

        assert_eq!(by_class, ["Browser Caches", "Program Logs"]);
        assert_eq!(
            by_both,
            [
                "Browser Caches",
                "Browser Cookies",
                "Program",
                "Program Logs"
            ]
        );
        assert_eq!(by_name, ["Browser Caches", "Program Logs"]);
    }

    #[test]
    fn excepted_rule_is_left_out_of_whatever_chose_it() {
        let from_a_class = chosen(&[], &[Class::Junk], &["program logs"]).unwrap();
        let from_everything = chosen(&[], &[], &["Program", "Browser Cookies"]).unwrap();
        let from_its_own_name = chosen(&["Program"], &[], &["Program"]).unwrap();

        assert_eq!(from_a_class, ["Browser Caches"]);
        assert_eq!(from_everything, ["Browser Caches", "Program Logs"]);
        assert_eq!(from_its_own_name, Vec::<String>::new());
    }

    #[test]
    fn only_duplicates_remaining_in_the_selection_are_ambiguous() {
        let rules = || vec![Rule::new("Cache"), Rule::new("CACHE"), Rule::new("Other")];
        let mut selection = Selection::default();
        let error = selection.of(rules()).unwrap_err();
        assert_eq!(
            error.to_string(),
            "more than one selected rule is named `CACHE`"
        );
        selection.except.push("cache".to_owned());
        assert_eq!(selection.of(rules()).unwrap(), [Rule::new("Other")]);
    }

    #[test]
    fn name_that_fits_no_rule_is_an_error_wherever_it_is_given() {
        let chosen_name = chosen(&["Missing"], &[], &[]).unwrap_err();
        let excepted_name = chosen(&[], &[Class::Junk], &["Gone"]).unwrap_err();

        assert_eq!(chosen_name.to_string(), "there is no rule named `Missing`");
        assert_eq!(excepted_name.to_string(), "there is no rule named `Gone`");
    }
}
