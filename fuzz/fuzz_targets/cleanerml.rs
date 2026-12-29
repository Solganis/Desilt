#![no_main]

use std::path::Path;

use desilt_core::layer::{duplicate_name, read};
use desilt_core::rule::{Origin, RuleFormat};
use libfuzzer_sys::fuzz_target;

fuzz_target!(
    init: {
        let sample = read(Path::new("rules.XML"), include_str!("../seeds/cleanerml/options.xml"));
        assert_eq!(sample.rules.len(), 1);
        let rule = &sample.rules[0];
        assert_eq!(rule.name, "editor cache");
        assert_eq!(rule.file_targets.len(), 1);
        let target = &rule.file_targets[0];
        assert!(target.directory.as_str().ends_with("Cache"));
        assert_eq!(target.masks.len(), 1);
        assert_eq!(target.masks[0].as_str(), "*.tmp");
        assert!(sample.left_out.iter().any(|message| message.contains("[editor other]")));
        assert!(sample.refusal.is_none());
    },
    |data: &[u8]| {
        let Ok(source) = str::from_utf8(data) else {
            return;
        };

        let imported = read(Path::new("rules.XML"), source);
        assert_eq!(imported.refusal.is_some(), imported.rules.is_empty());
        assert!(duplicate_name(&imported.rules).is_none());
        for rule in imported.rules {
            assert_eq!(rule.origin, Origin::Own);
            assert_eq!(rule.format, RuleFormat::CleanerMl);
            assert!(!rule.file_targets.is_empty());
            assert!(!rule.detections.is_empty());
            assert!(rule.registry_targets.is_empty());
        }
    }
);
