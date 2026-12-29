#![no_main]

use desilt_core::winapp2::{Problem, parse};
use libfuzzer_sys::fuzz_target;

fuzz_target!(
    init: {
        let sample = parse(include_str!("../seeds/winapp2/mixed.ini"));
        assert_eq!(sample.rules.len(), 1);
        assert_eq!(sample.rules[0].name, "Example Cache");
        assert_eq!(sample.diagnostics.len(), 1);
        let issue = &sample.diagnostics[0];
        assert_eq!(issue.entry.as_deref(), Some("Incomplete"));
        assert_eq!(issue.line, 7);
        assert_eq!(issue.problem, Problem::NoTargets);
    },
    |data: &[u8]| {
        let Ok(source) = str::from_utf8(data) else {
            return;
        };

        // A leading comment moves every diagnostic by one line without changing the rules.
        let mut expected = parse(source);
        for diagnostic in &mut expected.diagnostics {
            diagnostic.line += 1;
        }
        let body = source.strip_prefix('\u{feff}').unwrap_or(source);
        let annotated = format!("\u{feff}; Desilt\r\n{body}");
        assert_eq!(parse(&annotated), expected);
    }
);
