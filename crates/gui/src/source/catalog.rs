//! Large rule bases stay as validated text until a worker needs their targets.

use std::sync::OnceLock;

use desilt_core::base::Base;
use desilt_core::layer;
use desilt_core::rule::{Origin, Rule};
use desilt_core::winapp2::{self, ParseOutcome};

use super::LoadError;

// Catalogs containing only small bases stay expanded.
const DEFER_AT: usize = 128 * 1024;

#[derive(Debug, Clone, Default)]
pub(super) struct Sources {
    bases: Vec<(Base, String)>,
    own: Vec<Rule>,
    built_in: Vec<Rule>,
}

impl Sources {
    pub(super) fn read(&mut self, base: Base, text: String) -> Result<ParseOutcome, LoadError> {
        let found = if text.len() < DEFER_AT {
            base.parse(&text)
        } else {
            // Only names and origins participate in layering. Never pass these headers to a scanner.
            winapp2::parse_with(&text, |rule| Rule {
                origin: Origin::Base(base),
                ..Rule::new(rule.name)
            })
        };
        if let Some(name) = layer::duplicate_name(&found.rules) {
            return Err(LoadError::Duplicate(name.to_owned()));
        }
        self.bases.push((base, text));
        Ok(found)
    }

    #[cfg(unix)]
    pub(super) fn native(&mut self, base: Base, text: String) -> ParseOutcome {
        let found = base.parse(&text);
        self.bases.push((base, text));
        found
    }

    fn deferred(&self) -> bool {
        self.bases.iter().any(|(_, text)| text.len() >= DEFER_AT)
    }

    pub(super) fn lay_over(&mut self, rules: &mut Vec<Rule>, own: Vec<Rule>) -> layer::Laid {
        if self.deferred() {
            self.own.clone_from(&own);
        }
        layer::lay_over(rules, own)
    }

    pub(super) fn finish(mut self, mut rules: Vec<Rule>, built_in: &[Rule]) -> Catalog {
        layer::lay_built_in(&mut rules, built_in.to_vec());
        if !self.deferred() {
            return rules.into();
        }
        self.built_in = built_in.to_vec();
        Catalog {
            count: rules.len(),
            sources: self,
            expanded: OnceLock::new(),
        }
    }

    fn expand(&self) -> Vec<Rule> {
        let mut rules = Vec::new();
        for (base, text) in &self.bases {
            layer::lay_beside(&mut rules, base.parse(text).rules);
        }
        layer::lay_over(&mut rules, self.own.clone());
        layer::lay_built_in(&mut rules, self.built_in.clone());
        rules
    }
}

#[derive(Debug, Clone)]
pub struct Catalog {
    count: usize,
    sources: Sources,
    expanded: OnceLock<Vec<Rule>>,
}

impl From<Vec<Rule>> for Catalog {
    fn from(rules: Vec<Rule>) -> Self {
        Self {
            count: rules.len(),
            sources: Sources::default(),
            expanded: OnceLock::from(rules),
        }
    }
}

impl Catalog {
    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Rebuild from the same bytes even if files changed after the user reviewed the scan.
    pub fn expanded(&self) -> &[Rule] {
        self.expanded.get_or_init(|| self.sources.expand())
    }

    #[cfg(test)]
    pub(crate) fn is_expanded(&self) -> bool {
        self.expanded.get().is_some()
    }

    pub fn release(&mut self) {
        if self.sources.deferred() {
            self.expanded.take();
        }
    }
}
