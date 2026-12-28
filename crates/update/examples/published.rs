//! Asks the Winapp2 repository which edition of each rule base it publishes and downloads it,
//! over the real network.

use desilt_core::base::Base;
use desilt_update::{Edition, Source, download, published};

fn main() {
    let sources = Base::ALL.into_iter().filter_map(Source::official);
    for source in sources {
        let name = source.base().name();
        match published(&source) {
            Ok(edition) => println!("{name} published: {edition}"),
            Err(failure) => println!("{name} no answer: {failure}"),
        }
        let long_ago: Edition = "200101".parse().unwrap_or_else(|_| unreachable!());
        match download(&source, long_ago, &[]) {
            Ok(candidate) => {
                let (edition, rules, bytes) = (
                    candidate.edition(),
                    candidate.rules(),
                    candidate.text().len(),
                );
                println!("{name} downloaded: edition {edition}, {rules} rules, {bytes} bytes");
            }
            Err(failure) => println!("{name} no download: {failure}"),
        }
    }
}
