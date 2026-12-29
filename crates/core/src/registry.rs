#[cfg(windows)]
use crate::rule::Hive;
use crate::rule::RegistryKey;

pub trait Registry {
    fn key_exists(&self, key: &RegistryKey) -> bool;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemRegistry;

#[cfg(unix)]
impl Registry for SystemRegistry {
    fn key_exists(&self, _: &RegistryKey) -> bool {
        false
    }
}

#[cfg(unix)]
#[test]
fn windows_detection_never_applies_on_unix() {
    let key = r"HKCU\Software\Example".parse().unwrap();
    assert!(!SystemRegistry.key_exists(&key));
}

#[cfg(windows)]
impl Registry for SystemRegistry {
    fn key_exists(&self, key: &RegistryKey) -> bool {
        let hive = match key.hive() {
            Hive::ClassesRoot => windows_registry::CLASSES_ROOT,
            Hive::CurrentUser => windows_registry::CURRENT_USER,
            Hive::LocalMachine => windows_registry::LOCAL_MACHINE,
            Hive::Users => windows_registry::USERS,
        };
        hive.open(key.subkey()).is_ok()
    }
}

#[cfg(windows)]
#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case::classes_root(r"HKCR\.txt")]
    #[case::current_user(r"HKCU\Software\Microsoft\Windows\CurrentVersion")]
    #[case::local_machine(r"HKLM\Software\Microsoft\Windows\CurrentVersion")]
    #[case::users(r"HKU\.DEFAULT\Software")]
    #[case::letter_case_is_ignored(r"HKLM\SOFTWARE\MICROSOFT\WINDOWS")]
    fn key_that_every_windows_has_exists(#[case] raw: &str) {
        assert!(SystemRegistry.key_exists(&raw.parse().unwrap()));
    }

    #[rstest]
    #[case::classes_root(r"HKCR\.no-such-extension-7f3a9c")]
    #[case::current_user(r"HKCU\Software\NoSuchVendor7f3a9c")]
    #[case::local_machine(r"HKLM\Software\NoSuchVendor7f3a9c")]
    #[case::users(r"HKU\NoSuchUser7f3a9c")]
    #[case::right_key_in_the_wrong_hive(r"HKU\Software\Microsoft\Windows\CurrentVersion")]
    fn key_that_is_not_there_does_not_exist(#[case] raw: &str) {
        assert!(!SystemRegistry.key_exists(&raw.parse().unwrap()));
    }
}
