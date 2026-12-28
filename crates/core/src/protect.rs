//! Names no rule may clean, whatever the rule file says.

use std::path::{Component, Path};

pub(crate) const QUARANTINE: &str = ".desilt-quarantine";

/// Browser storage that holds extension data, what a site keeps in a profile beyond its
/// cache, and stores of passwords, keys and certificates.
const NAMES: [&str; 14] = [
    QUARANTINE,
    "Local Extension Settings",
    "Service Worker",
    "File System",
    "GCM Store",
    "Platform Notifications",
    "Download Service",
    "Sync Extension Settings",
    "Managed Extension Settings",
    "browser-extension-data",
    ".ssh",
    ".gnupg",
    "logins.json",
    "logins-backup.json",
];

/// A prefix also covers the journal files a database keeps beside itself.
const PREFIXES: [&str; 7] = [
    ".desilt-pending-",
    "moz-extension+++",
    "key4.db",
    "cert9.db",
    "Login Data",
    "webappsstore.sqlite",
    "storage.sqlite",
];

/// Protected only inside a directory of the first name. The second is a prefix.
const INSIDE: [(&str, &str); 7] = [
    ("IndexedDB", "chrome-extension_"),
    ("Local Storage", "leveldb"),
    ("storage", "temporary"),
    ("User Data", "Local State"),
    ("Microsoft", "Vault"),
    ("Microsoft", "Credentials"),
    ("Microsoft", "Protect"),
];

/// Whether the entry `name` of a directory named `parent` is one no rule may clean.
#[must_use]
pub fn is_protected(parent: &str, name: &str) -> bool {
    let starts_with = |prefix: &str| {
        let head = name.get(..prefix.len());
        head.is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    };
    NAMES.iter().any(|known| name.eq_ignore_ascii_case(known))
        || PREFIXES.iter().any(|prefix| starts_with(prefix))
        || INSIDE
            .iter()
            .any(|(inside, prefix)| parent.eq_ignore_ascii_case(inside) && starts_with(prefix))
}

#[must_use]
pub fn lies_in_protected(path: &Path) -> bool {
    let names: Vec<&str> = path
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect();
    names.first().is_some_and(|name| is_protected("", name))
        || names.windows(2).any(|pair| is_protected(pair[0], pair[1]))
}

#[must_use]
pub fn name_of(path: &Path) -> &str {
    let name = path.file_name().and_then(|name| name.to_str());
    name.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case::local_settings("Default", "Local Extension Settings", true)]
    #[case::letter_case("Default", "local extension settings", true)]
    #[case::sync_settings("Default", "Sync Extension Settings", true)]
    #[case::managed_settings("Default", "Managed Extension Settings", true)]
    #[case::firefox_storage("default", "moz-extension+++0a1b", true)]
    #[case::firefox_data("profile", "browser-extension-data", true)]
    #[case::indexed_db("IndexedDB", "chrome-extension_abc_0.indexeddb.leveldb", true)]
    #[case::indexed_db_letter_case("indexeddb", "Chrome-Extension_abc", true)]
    #[case::same_prefix_elsewhere("Cache", "chrome-extension_abc", false)]
    #[case::site_storage("IndexedDB", "https_example.com_0.indexeddb.leveldb", false)]
    #[case::shorter_than_the_prefix("IndexedDB", "chrome", false)]
    #[case::multibyte_name_cut_inside_a_character("IndexedDB", "chrome-extensionя", false)]
    #[case::extension_state("Default", "Extension State", false)]
    #[case::service_workers("Default", "Service Worker", true)]
    #[case::service_workers_letter_case("Profile 1", "service worker", true)]
    #[case::other_workers("Default", "Service Worker Old", false)]
    #[case::database_elsewhere("Default", "Database", false)]
    #[case::files_of_sites("Default", "File System", true)]
    #[case::push_registration("Default", "GCM Store", true)]
    #[case::notifications("Default", "Platform Notifications", true)]
    #[case::downloads_under_way("Default", "Download Service", true)]
    #[case::other_store("Default", "GCM Store Old Things", false)]
    #[case::blobs("Default", "blob_storage", false)]
    #[case::local_storage_database("Local Storage", "leveldb", true)]
    #[case::local_storage_letter_case("local storage", "LevelDB", true)]
    #[case::other_database_of_that_name("Sync Data", "LevelDB", false)]
    #[case::local_storage_itself("Default", "Local Storage", false)]
    #[case::ssh_keys("Administrator", ".ssh", true)]
    #[case::gpg_keys("Roaming", ".GnuPG", true)]
    #[case::firefox_key_store("abcd.default", "key4.db", true)]
    #[case::firefox_key_store_journal("abcd.default", "key4.db-journal", true)]
    #[case::firefox_passwords("abcd.default", "logins.json", true)]
    #[case::firefox_passwords_backup("abcd.default", "Logins-Backup.json", true)]
    #[case::firefox_certificates("abcd.default", "cert9.db", true)]
    #[case::firefox_old_site_storage("abcd.default", "webappsstore.sqlite-wal", true)]
    #[case::firefox_storage_index("abcd.default", "storage.sqlite", true)]
    #[case::firefox_temporary_storage("storage", "temporary", true)]
    #[case::temporary_elsewhere("Cache", "temporary", false)]
    #[case::chromium_passwords("Default", "Login Data", true)]
    #[case::chromium_passwords_journal("Default", "Login Data For Account-journal", true)]
    #[case::chromium_password_key("User Data", "Local State", true)]
    #[case::local_state_elsewhere("G HUB", "Local State", false)]
    #[case::windows_vault("Microsoft", "Vault", true)]
    #[case::windows_credentials("microsoft", "Credentials", true)]
    #[case::windows_master_keys("Microsoft", "Protect", true)]
    #[case::vault_of_another_vendor("Vendor", "Vault", false)]
    #[case::cookies("Default", "cookies.sqlite", false)]
    #[case::form_history("abcd.default", "formhistory.sqlite", false)]
    #[case::other_json("abcd.default", "logins.json.txt", false)]
    fn protected_names_are_recognised(
        #[case] parent: &str,
        #[case] name: &str,
        #[case] expected: bool,
    ) {
        assert_eq!(is_protected(parent, name), expected);
    }

    #[rstest]
    #[case::the_storage_itself(r"C:\Profile\Local Extension Settings", true)]
    #[case::below_the_storage(r"C:\Profile\Local Extension Settings\wallet\data", true)]
    #[case::verbatim_form(r"\\?\C:\Profile\Sync Extension Settings\wallet", true)]
    #[case::storage_right_under_the_root(r"C:\browser-extension-data", true)]
    #[case::indexed_db_child(r"C:\Profile\IndexedDB\chrome-extension_abc", true)]
    #[case::local_storage_database(r"C:\Profile\Local Storage\leveldb\000003.log", true)]
    #[case::below_the_keys(r"C:\Users\Someone\.ssh\old", true)]
    #[case::worker_registration_file(r"C:\Profile\Service Worker\Database\000003.log", true)]
    #[case::worker_script(
        r"C:\Profile\Service Worker\ScriptCache\index-dir\the-real-index",
        true
    )]
    #[case::worker_cache_entry(r"C:\Profile\Service Worker\CacheStorage\ab12\index.txt", true)]
    #[case::notification(r"C:\Profile\Platform Notifications\000003.log", true)]
    #[case::download_under_way(r"C:\Profile\Download Service\EntryDB\LOG", true)]
    #[case::file_of_a_site(r"C:\Profile\File System\000\p\00\00000001", true)]
    #[case::push_registration_file(r"C:\Profile\GCM Store\Encryption\000003.log", true)]
    #[case::ordinary_profile(r"C:\Profile\Cache\Cache_Data", false)]
    #[case::root_only(r"C:\", false)]
    fn path_inside_a_protected_directory_is_recognised(#[case] path: &str, #[case] expected: bool) {
        #[cfg(not(windows))]
        let local = path.replace('\\', "/");
        #[cfg(not(windows))]
        let path = local.as_str();
        assert_eq!(lies_in_protected(Path::new(path)), expected);
    }

    #[test]
    fn name_of_a_path_is_its_last_component() {
        let root = std::env::temp_dir();
        assert_eq!(name_of(&root.join("Profile").join("Cache")), "Cache");
        assert_eq!(name_of(root.ancestors().last().unwrap()), "");
    }
}
