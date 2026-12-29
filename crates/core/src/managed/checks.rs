use serde_json::json;

use super::*;
use crate::journal::testing::{flaky_journal, written};

#[test]
fn only_explicit_idle_models_are_removable_and_aliases_share_load_state() {
    let active = json!({"name":"model:latest","size":10,"digest":"a".repeat(64)});
    let alias = json!({"name":"alias:v2","size":10,"digest":"a".repeat(64)});
    let idle = json!({"name":"gemma4","size":32,"digest":"b".repeat(64)});
    let tags = json!({"models":[active,alias,idle,{"remote_model":"remote"}]});
    let running = json!({"models":[active]});
    let models = ollama::models(&tags, &running).unwrap();
    assert_eq!(models.len(), 3);
    assert_eq!(models[2].size, 32);
    let preview = Preview {
        owner: Owner::Ollama,
        inventory: Inventory::Models(models),
    };
    for index in [None, Some(0), Some(1), Some(3)] {
        assert_eq!(preview.target(index), Err(Error::Changed));
    }
    assert_eq!(
        preview.target(Some(2)).unwrap(),
        format!("Ollama delete {}", "b".repeat(64))
    );
}

#[test]
fn invalid_or_incomplete_model_lists_never_produce_a_partial_preview() {
    let tag = json!({"name":"local:v2","size":10,"digest":"c".repeat(64)});
    let tags = json!({"models":[tag]});
    let idle = json!({"models":[]});
    assert!(ollama::models(&tags, &json!({})).is_err());
    for extra in [
        tag.clone(),
        json!({"name":"bad"}),
        json!({"name":"../other:v1","size":2,"digest":"d".repeat(64)}),
    ] {
        assert_eq!(
            ollama::models(&json!({"models":[tag,extra]}), &idle),
            Err(Error::Invalid)
        );
    }
}

#[test]
fn only_the_build_cache_estimate_is_presented() {
    let usage = "Images\t32GB\t2GB (6%)\nBuild Cache\t845.9MB\t45MB\nLocal Volumes\t1.2GB\t0B\n";
    assert_eq!(command::build_cache(usage).unwrap(), "845.9MB");
    assert_eq!(command::build_cache("Build Cache\t6GB\t0B").unwrap(), "");
    for invalid in [
        "Images\t1GB",
        "Build Cache\tNaNGB\t1GB",
        "Build Cache\t-1GB\t1GB",
        "Build Cache\t1GB\t1GB\nBuild Cache\t2GB\t1GB",
    ] {
        assert_eq!(command::build_cache(invalid), Err(Error::Invalid));
    }
}

#[test]
fn conda_estimate_requires_complete_success_without_warnings() {
    let mut report = json!({"success":true,"tarballs":{"warnings":[],"total_size":52,"pkgs_dirs":{"pkgs":["a.conda"]}}});
    let cache = Path::new("pkgs");
    assert_eq!(command::archives(&report.to_string(), cache), Ok(52));
    assert_eq!(
        command::archives(&report.to_string(), Path::new("other")),
        Err(Error::Invalid)
    );
    report["tarballs"]["warnings"] = json!(["unreadable"]);
    assert_eq!(
        command::archives(&report.to_string(), cache),
        Err(Error::Invalid)
    );
}

#[test]
fn failure_to_record_intent_prevents_dispatch() {
    let failed = flaky_journal(1024, 1).unwrap();
    let called = std::cell::Cell::new(0);
    let outcome = std::cell::Cell::new(Ok(()));
    let dispatch = || {
        called.set(called.get() + 1);
        outcome.get()
    };
    let result = recorded(&failed, "uv cache prune", dispatch);
    assert_eq!(result, Err(Error::Record));
    assert_eq!(called.get(), 0);
    let writable = flaky_journal(1024, 3).unwrap();
    assert_eq!(recorded(&writable, "uv cache prune", dispatch), Ok(()));
    assert_eq!(called.get(), 1);
    let log = flaky_journal(1024, 3).unwrap();
    outcome.set(Err(Error::Timeout));
    assert_eq!(
        recorded(&log, "uv cache prune", dispatch),
        Err(Error::Timeout)
    );
    assert_eq!(called.get(), 2);
    assert!(written(&log).ends_with("managed: requested uv cache prune\nmanaged: failed\n"));
}

#[cfg(feature = "testing")]
#[test]
fn sample_previews_never_dispatch_even_when_the_estimate_is_positive() {
    let journal = flaky_journal(1024, 3).unwrap();
    let initial = written(&journal);
    for tool in [Tool::Uv, Tool::Conda, Tool::Docker, Tool::Ollama] {
        let preview = Preview::sample(tool);
        let index = (tool == Tool::Ollama).then_some(1);
        assert!(preview.target(index).is_ok());
        assert_eq!(
            preview.dispatch(index, &AtomicBool::new(false)),
            Err(Error::Changed)
        );
        assert_eq!(preview.location(), None);
        assert_eq!(
            preview.remove(index, &journal, &AtomicBool::new(false)),
            Err(Error::Changed)
        );
    }
    assert_eq!(written(&journal), initial);
}

#[test]
fn cancellation_precedes_tool_discovery() {
    assert_eq!(
        Tool::Uv.inspect(Path::new("relative"), None, &AtomicBool::new(false)),
        Err(Error::Missing)
    );
    let stopped = AtomicBool::new(true);
    assert_eq!(
        Tool::Conda.inspect(Path::new("relative"), None, &stopped),
        Err(Error::Changed)
    );
}
