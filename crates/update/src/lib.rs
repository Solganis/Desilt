//! A check for a newer edition of a rule base and the download of one.

mod candidate;
mod edition;
mod fetch;
mod shelf;

use desilt_core::rule::Rule;

pub use candidate::{Candidate, Change, Refusal};
pub use edition::{Edition, NotAnEdition};
pub use fetch::{FetchError, Source, page};
pub use shelf::{keep, newest, said_by};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    #[error(transparent)]
    Fetch(#[from] FetchError),
    #[error(transparent)]
    Refusal(#[from] Refusal),
}

/// The edition the rule base is published in now, read from its opening alone.
pub fn published(source: &Source) -> Result<Edition, Failure> {
    let opening = source.opening()?;
    let said = Edition::in_opening(&opening);
    Ok(said.ok_or(Refusal::NoEdition)?)
}

/// Downloads the rule base and judges it against the edition of it at hand and its rules in use.
pub fn download(source: &Source, held: Edition, current: &[Rule]) -> Result<Candidate, Failure> {
    Ok(Candidate::judge(
        source.whole()?,
        source.base(),
        held,
        current,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fetch::testing::{answer, serve, source};

    const BASE: &str =
        "; Version: 261001\n\n[Some Caches *]\nDetectFile=C:\\\nFileKey1=C:\\Some|*\n";

    #[test]
    fn published_edition_is_read_from_the_opening_and_a_base_that_names_none_is_refused() {
        let (named, served) = serve(answer("206 Partial Content", BASE.as_bytes()));
        let (unnamed, also_served) = serve(answer("200 OK", b"[Some Caches *]\n"));

        let (silent, hung_up) = serve(Vec::new());

        let edition = published(&source(&named, 1000));
        let refused = published(&source(&unnamed, 1000));
        let unreachable = published(&source(&silent, 1000));
        served.join().unwrap();
        hung_up.join().unwrap();

        assert_eq!(edition.unwrap().to_string(), "261001");
        assert_eq!(refused, Err(Failure::Refusal(Refusal::NoEdition)));
        let said = "what came does not say which edition it is";
        assert_eq!(refused.unwrap_err().to_string(), said);
        assert!(matches!(unreachable, Err(Failure::Fetch(_))));
        also_served.join().unwrap();
    }

    #[test]
    fn download_gives_a_rule_base_that_is_newer_and_tells_why_another_is_not_taken() {
        let held = |edition: &str| edition.parse::<Edition>().unwrap();
        let (newer, served) = serve(answer("200 OK", BASE.as_bytes()));
        let (same, also_served) = serve(answer("200 OK", BASE.as_bytes()));
        let (missing, served_nothing) = serve(answer("404 Not Found", b""));

        let taken = download(&source(&newer, 1000), held("260915"), &[]).unwrap();
        let refused = download(&source(&same, 1000), held("261001"), &[]);
        let failed = download(&source(&missing, 1000), held("260915"), &[]);

        assert_eq!((taken.edition(), taken.rules()), (held("261001"), 1));
        assert_eq!((taken.change().added, taken.change().waiting), (1, 1));
        let said = "what came is the edition of 1 Oct 2026, no newer than that of 1 Oct 2026";
        assert_eq!(refused.unwrap_err().to_string(), said);
        assert_eq!(failed, Err(Failure::Fetch(FetchError::Refused(404))));
        for server in [served, also_served, served_nothing] {
            server.join().unwrap();
        }
    }
}
