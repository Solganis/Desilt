//! A rule base that was downloaded, judged before anything uses it.

use std::collections::HashMap;

use desilt_core::base::{Base, Trust};
use desilt_core::class::Class;
use desilt_core::layer;
use desilt_core::reviewed;
use desilt_core::rule::{Origin, Rule};

use crate::Edition;

/// How a downloaded rule base differs from the one in use, rule by rule of one name.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Change {
    pub added: usize,
    pub removed: usize,
    pub changed: usize,
    /// Junk rules of a base that was looked through which are not as they were then, so they
    /// get no tick at first.
    pub waiting: usize,
}

/// A newer rule base, whole and read through, that nothing uses yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    base: Base,
    edition: Edition,
    text: String,
    rules: usize,
    change: Change,
    differences: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("what came is not text")]
    NotText,
    #[error("what came does not say which edition it is")]
    NoEdition,
    #[error("the edition must appear in the first {0} bytes of the rule base")]
    LateEdition(usize),
    #[error("more than one rule is named `{0}`")]
    Duplicate(String),
    #[error("what came is the edition of {}, no newer than that of {}", found.day(), held.day())]
    NotNewer { found: Edition, held: Edition },
    #[error("what came has {found} rules where the rule base in use has {held}")]
    TooFew { found: usize, held: usize },
    #[error("what came has no rule in it")]
    NoRules,
    #[error("what came says it is {}, not {}", found.name(), asked.name())]
    AnotherBase { found: Base, asked: Base },
}

impl Candidate {
    #[must_use]
    pub fn base(&self) -> Base {
        self.base
    }

    #[must_use]
    pub fn edition(&self) -> Edition {
        self.edition
    }

    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// How many rules it has.
    #[must_use]
    pub fn rules(&self) -> usize {
        self.rules
    }

    #[must_use]
    pub fn change(&self) -> Change {
        self.change
    }

    #[must_use]
    pub fn differences(&self) -> &[String] {
        &self.differences
    }

    /// `held` is the newest edition of the base at hand and `current` its rules as they are in
    /// use. A base that says it is another one, is no newer, has no rule, or has lost more than
    /// a quarter of the rules, is refused.
    pub fn judge(
        bytes: Vec<u8>,
        base: Base,
        held: Edition,
        current: &[Rule],
    ) -> Result<Self, Refusal> {
        let text = String::from_utf8(bytes).map_err(|_| Refusal::NotText)?;
        let edition = Edition::of(&text).ok_or(Refusal::NoEdition)?;
        if Edition::in_opening(text.as_bytes()) != Some(edition) {
            return Err(Refusal::LateEdition(crate::fetch::OPENING));
        }
        if let Some(found) = Base::said_by(&text).filter(|found| *found != base) {
            let asked = base;
            return Err(Refusal::AnotherBase { found, asked });
        }
        if edition <= held {
            let found = edition;
            return Err(Refusal::NotNewer { found, held });
        }
        let rules = base.parse(&text).rules;
        if let Some(name) = layer::duplicate_name(&rules) {
            return Err(Refusal::Duplicate(name.to_owned()));
        }
        let (found, held) = (rules.len(), current.len());
        if found == 0 {
            return Err(Refusal::NoRules);
        }
        if found * 4 < held * 3 {
            return Err(Refusal::TooFew { found, held });
        }
        let (before, after) = (named(current), named(&rules));
        let mut differences: Vec<_> = after
            .iter()
            .filter_map(|(key, rule)| {
                let kind = match before.get(key) {
                    None => "+",
                    Some(old) if *old != *rule => "±",
                    Some(_) => return None,
                };
                Some(format!("{kind} {}", rule.name))
            })
            .chain(
                before
                    .iter()
                    .filter(|(key, _)| !after.contains_key(*key))
                    .map(|(_, rule)| format!("− {}", rule.name)),
            )
            .collect();
        differences.sort_unstable();
        Ok(Self {
            differences,
            base,
            edition,
            change: Change::between(current, &rules),
            rules: found,
            text,
        })
    }
}

impl Change {
    fn between(current: &[Rule], new: &[Rule]) -> Self {
        let (before, after) = (named(current), named(new));
        let is_reviewed = |rule: &Rule| matches!(rule.origin, Origin::Base(base) if base.trust() == Trust::Reviewed);
        let is_waiting = |rule: &&&Rule| {
            is_reviewed(rule) && Class::of(rule) == Class::Junk && !reviewed::holds(rule)
        };
        let kept = after
            .iter()
            .filter_map(|(name, rule)| Some((before.get(name)?, rule)));
        Self {
            added: after
                .keys()
                .filter(|name| !before.contains_key(*name))
                .count(),
            removed: before
                .keys()
                .filter(|name| !after.contains_key(*name))
                .count(),
            changed: kept.filter(|(before, after)| before != after).count(),
            waiting: after.values().filter(is_waiting).count(),
        }
    }
}

fn named(rules: &[Rule]) -> HashMap<String, &Rule> {
    let named = rules
        .iter()
        .map(|rule| (rule.name.to_ascii_lowercase(), rule));
    named.collect()
}

#[cfg(test)]
mod tests {
    use desilt_core::winapp2;

    use super::*;

    const CURRENT: &str = "; Version: 260915\n\n\
                           [Stays Caches *]\nDetectFile=C:\\\nFileKey1=C:\\Stays|*\n\n\
                           [Changes Caches *]\nDetectFile=C:\\\nFileKey1=C:\\Changes|*.tmp\n\n\
                           [Goes *]\nDetectFile=C:\\\nFileKey1=C:\\Goes|*\n\n\
                           [Other *]\nDetectFile=C:\\\nFileKey1=C:\\Other|*\n";
    const NEWER: &str = "; Version: 261001\n\n\
                         [Stays Caches *]\nDetectFile=C:\\\nFileKey1=C:\\Stays|*\n\n\
                         [Changes Caches *]\nDetectFile=C:\\\nFileKey1=C:\\Changes|*\n\n\
                         [Comes Cookies *]\nDetectFile=C:\\\nFileKey1=C:\\Comes|*\n\n\
                         [Other *]\nDetectFile=C:\\\nFileKey1=C:\\Other|*\n";

    fn edition(text: &str) -> Edition {
        text.parse().unwrap()
    }

    fn current() -> Vec<Rule> {
        winapp2::parse(CURRENT).rules
    }

    #[test]
    fn an_extra_target_cannot_hide_behind_a_rule_of_the_same_name() {
        for name in ["Other", "OTHER"] {
            let extra = format!("[{name} *]\nDetectFile=C:\\\nFileKey1=C:\\Extra|*\n");
            let text = format!("{NEWER}\n{extra}");
            let judged =
                Candidate::judge(text.into(), Base::Winapp2, Edition::EARLIEST, &current());
            assert_eq!(judged, Err(Refusal::Duplicate(name.to_owned())));
        }
    }

    #[test]
    fn newer_rule_base_is_taken_with_what_it_changes() {
        let held = edition("260915");
        let candidate = Candidate::judge(NEWER.into(), Base::Winapp2, held, &current()).unwrap();
        let further = Candidate::judge(NEWER.into(), Base::Winapp3, held, &[]).unwrap();

        let change = Change {
            added: 1,
            removed: 1,
            changed: 1,
            waiting: 2,
        };
        assert_eq!(candidate.change(), change);
        assert_eq!(
            (candidate.edition(), candidate.rules()),
            (edition("261001"), 4)
        );
        assert_eq!(candidate.text(), NEWER);
        let all_new = Change {
            added: 4,
            ..Change::default()
        };
        assert_eq!((further.change(), further.rules()), (all_new, 4));
        assert_eq!(
            (candidate.base(), further.base()),
            (Base::Winapp2, Base::Winapp3)
        );
    }

    #[test]
    fn rule_base_that_is_no_newer_or_no_rule_base_is_refused() {
        let judge = |bytes: &[u8], held: &str| {
            let held = edition(held);
            let refused = Candidate::judge(bytes.to_vec(), Base::Winapp2, held, &current());
            refused.unwrap_err().to_string()
        };

        let same = judge(NEWER.as_bytes(), "261001");
        let older = judge(NEWER.as_bytes(), "261002");
        let not_text = judge(&[b';', 0xFF, 0xFE], "260915");
        let empty = judge(b"; Version: 261001\n", "260915");
        let unnamed = judge(b"[Stays Caches *]\nFileKey1=C:\\Stays|*\n", "260915");

        assert_eq!(
            same,
            "what came is the edition of 1 Oct 2026, no newer than that of 1 Oct 2026"
        );
        assert_eq!(
            older,
            "what came is the edition of 1 Oct 2026, no newer than that of 2 Oct 2026"
        );
        assert_eq!(not_text, "what came is not text");
        assert_eq!(empty, "what came has no rule in it");
        let further = "; Version: 261001\n; Winapp3.ini is the advanced Winapp2.ini\n";
        let another = judge(format!("{further}{NEWER}").as_bytes(), "260915");
        assert_eq!(another, "what came says it is Winapp3, not Winapp2");
        let held = edition("260915");
        let its_own =
            Candidate::judge(format!("{further}{NEWER}").into(), Base::Winapp3, held, &[]);
        assert_eq!(its_own.unwrap().rules(), 4);
        assert_eq!(unnamed, "what came does not say which edition it is");
    }

    #[test]
    fn rule_base_that_lost_more_than_a_quarter_of_the_rules_is_refused() {
        let entry = |name: &str| format!("[{name} *]\nDetectFile=C:\\\nFileKey1=C:\\{name}|*\n\n");
        let base = |rules: usize| {
            let entries: String = (0..rules).map(|rule| entry(&format!("R{rule}"))).collect();
            format!("; Version: 261001\n\n{entries}")
        };
        let judge = |rules: usize| {
            let held = edition("260915");
            Candidate::judge(base(rules).into(), Base::Winapp2, held, &current())
        };

        let cut_short = judge(2).unwrap_err();
        let three_quarters = judge(3).unwrap();
        let (rules, removed) = (three_quarters.rules(), three_quarters.change().removed);

        let said = "what came has 2 rules where the rule base in use has 4";
        assert_eq!(cut_short.to_string(), said);
        assert_eq!((rules, removed), (3, 4));
    }
}
