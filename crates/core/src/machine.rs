//! The fixed drives of the machine, as the registry has them, and the account the program runs as.

use std::path::Path;

use windows_registry::{CURRENT_USER, Key, LOCAL_MACHINE};

use crate::handle;
use crate::resolve::{self, Purpose};
use crate::wildcard::{Syntax, Wildcard};

const MOUNTED: &str = r"SYSTEM\MountedDevices";
/// A subkey for every letter the user keeps mapped to a network share.
const MAPPED: &str = "Network";
/// A subkey for every account that has a profile on this computer.
const PROFILES: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList";
/// What a key that is not there is refused with: the `HRESULT` of `ERROR_FILE_NOT_FOUND`.
const NOT_THERE: i32 = 0x8007_0002_u32.cast_signed();

/// The letter of a `\DosDevices\X:` value whose data names a partition of a disk.
fn letter_of_a_disk(name: &str, data: &[u8]) -> Option<char> {
    let letter = name.strip_prefix(r"\DosDevices\")?.strip_suffix(':')?;
    let &[letter] = letter.as_bytes() else {
        return None;
    };
    // 12 bytes: disk signature and offset. `DMIO:ID:` and 16 more: a partition GUID. Else a device path.
    let is_of_a_disk = data.len() == 12 || (data.len() == 24 && data.starts_with(b"DMIO:ID:"));
    let is_a_letter = letter.is_ascii_alphabetic();
    (is_a_letter && is_of_a_disk).then_some(char::from(letter.to_ascii_uppercase()))
}

/// `C:` and the like in the order of the letters, without the letters in `mapped`.
fn drives(letters: impl Iterator<Item = char>, mapped: &[String]) -> Vec<String> {
    let is_mapped = |letter: char| {
        let named = |name: &String| name.eq_ignore_ascii_case(letter.encode_utf8(&mut [0; 4]));
        mapped.iter().any(named)
    };
    let mut letters: Vec<char> = letters.filter(|letter| !is_mapped(*letter)).collect();
    letters.sort_unstable();
    letters.dedup();
    letters.iter().map(|letter| format!("{letter}:")).collect()
}

fn names_under(hive: &Key, path: &str) -> Vec<String> {
    let key = hive.open(path);
    let names = key.as_ref().ok().and_then(|key| key.keys().ok());
    names.into_iter().flatten().collect()
}

/// A letter mapped to a network share is left out: a share that does not answer holds a scan up.
#[must_use]
pub fn fixed_drives() -> Vec<String> {
    let mounted = LOCAL_MACHINE.open(MOUNTED);
    let values = mounted.as_ref().ok().and_then(|key| key.values().ok());
    let letters = values.into_iter().flatten();
    let letters = letters.filter_map(|(name, data)| letter_of_a_disk(&name, &data));
    drives(letters, &names_under(CURRENT_USER, MAPPED))
}

/// Whether `id` is `S-1-5-21`, the three numbers of a machine or a domain and one of an account.
fn is_of_an_account(id: &str) -> bool {
    // As Windows writes a number: no sign, no zero before it, nothing a `u32` cannot hold.
    let is_a_number = |part: &str| {
        part.parse::<u32>()
            .is_ok_and(|number| number.to_string() == part)
    };
    let numbers = id.strip_prefix("S-1-5-21-").map(|rest| rest.split('-'));
    numbers.is_some_and(|numbers| numbers.clone().count() == 4 && numbers.clone().all(is_a_number))
}

/// Whether `HKLM` has the key. `None` where it does not say: only a key not found is not there.
fn is_a_key_there(path: &str) -> Option<bool> {
    match LOCAL_MACHINE.open(path) {
        Ok(_) => Some(true),
        Err(refusal) => (refusal.code().0 == NOT_THERE).then_some(false),
    }
}

fn has_a_profile(is_there: impl Fn(&str) -> Option<bool>, id: &str) -> Option<bool> {
    let of_the_id = format!(r"{PROFILES}\{id}");
    let put_aside = format!("{of_the_id}.bak");
    // Windows moves a profile that went wrong to the second name and back. Asked twice, a move is seen.
    Some(is_there(&of_the_id)? || is_there(&put_aside)? || is_there(&of_the_id)?)
}

/// The accounts among `folders` that surely have no profile. None unless `own` surely has one.
fn without_a_profile(
    folders: Vec<String>,
    has_a_profile: impl Fn(&str) -> Option<bool>,
    own: &str,
) -> Vec<String> {
    let is_removed =
        |id: &String| id != own && is_of_an_account(id) && has_a_profile(id) == Some(false);
    let mut removed: Vec<String> = folders.into_iter().filter(is_removed).collect();
    removed.sort_unstable();
    removed.dedup();
    // Asked last: a registry that cannot answer for the user by then answers for nobody.
    let is_trusted = has_a_profile(own) == Some(true);
    removed.into_iter().filter(|_| is_trusted).collect()
}

fn names_in(directory: &str) -> Vec<String> {
    if Wildcard::is_pattern(directory) {
        return Vec::new();
    }
    let mut buffer = handle::Buffer::default();
    let Ok(bins) = resolve::directories(
        Path::new(directory),
        Purpose::Target(Syntax::Winapp2),
        handle::Hold::Shared,
        &mut buffer,
    ) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for bin in bins {
        let result = bin
            .directory
            .each_entry(&mut buffer, |entry| names.push(entry.name.to_owned()));
        if result.is_err() {
            return Vec::new();
        }
    }
    names
}

/// The accounts with a folder in a Recycle Bin of `drives` and no profile on this computer.
#[must_use]
pub fn removed_accounts<'a>(drives: impl Iterator<Item = &'a str>, own: &str) -> Vec<String> {
    let folders = drives.flat_map(|drive| names_in(&format!(r"{drive}\$Recycle.Bin")));
    // The folders are read before the registry is asked, so a profile made meanwhile is seen.
    let folders: Vec<String> = folders.collect();
    without_a_profile(folders, |id| has_a_profile(is_a_key_there, id), own)
}

/// The id a `TOKEN_USER` copied from the address `base` points to, as the text Windows writes it.
fn id_in_a_token(bytes: &[u8], base: usize) -> Option<String> {
    let pointer = usize::from_ne_bytes(*bytes.first_chunk()?);
    let id = bytes.get(pointer.checked_sub(base)?..)?;
    let (&[revision, count], rest) = id.split_first_chunk()?;
    let (authority, rest) = rest.split_first_chunk::<6>()?;
    let (parts, _) = rest.get(..usize::from(count) * 4)?.as_chunks::<4>();
    let authority = authority
        .iter()
        .fold(0, |whole, byte| whole << 8 | u64::from(*byte));
    // Windows writes an authority of more than four bytes another way. No account has one.
    let authority = u32::try_from(authority).ok()?;
    let parts = parts.iter().map(|part| u32::from_ne_bytes(*part));
    let numbers = [u32::from(revision), authority].into_iter().chain(parts);
    let numbers: Vec<String> = numbers.map(|number| number.to_string()).collect();
    (revision == 1).then(|| format!("S-{}", numbers.join("-")))
}

/// The account in the token of the process. A Recycle Bin names the folder of an account by it.
#[must_use]
pub fn account() -> Option<String> {
    let mut storage = [0_u64; 16];
    handle::user_of_the_process(&mut storage).ok()?;
    let bytes: Vec<u8> = storage.iter().flat_map(|word| word.to_ne_bytes()).collect();
    id_in_a_token(&bytes, storage.as_ptr().addr())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::env;

    use rstest::rstest;

    use super::*;
    use crate::testing::Tree;

    const OF_A_PARTITION: &[u8] = b"DMIO:ID:0123456789abcdef";
    const OF_A_DEVICE: &[u8] = b"\\\0?\0?\0\\\0U\0S\0B\0S\0T\0O\0R\0#\0C\0d\0R\0o\0m\0";
    const OWN: &str = "S-1-5-21-1866-2-3-1001";
    const GONE: &str = "S-1-5-21-7-8-9-1001";
    const NOT_TOLD: &str = "S-1-5-21-1866-2-3-1003";
    const OF_THE_SYSTEM: &[u8] = &[1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];
    const OF_A_USER: &[u8] = &[
        1, 5, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0, 0x4A, 0x07, 0, 0, 255, 255, 255, 255, 3, 0, 0, 0,
        0xE9, 0x03, 0, 0,
    ];

    #[rstest]
    #[case::signature_and_offset(r"\DosDevices\D:", &[7; 12], Some('D'))]
    #[case::partition_by_its_guid(r"\DosDevices\c:", OF_A_PARTITION, Some('C'))]
    #[case::device_that_media_go_into(r"\DosDevices\G:", OF_A_DEVICE, None)]
    #[case::guid_without_its_mark(r"\DosDevices\E:", &[7; 24], None)]
    #[case::volume_without_a_letter(r"\??\Volume{6f1c0e3a}", &[7; 12], None)]
    #[case::no_letter(r"\DosDevices\1:", &[7; 12], None)]
    #[case::more_than_a_letter(r"\DosDevices\CD:", &[7; 12], None)]
    #[case::no_colon(r"\DosDevices\C", &[7; 12], None)]
    fn letter_is_taken_only_from_what_names_a_partition_of_a_disk(
        #[case] name: &str,
        #[case] data: &[u8],
        #[case] expected: Option<char>,
    ) {
        assert_eq!(letter_of_a_disk(name, data), expected);
    }

    #[test]
    fn drives_come_in_the_order_of_their_letters_once_each_and_without_network_shares() {
        let mapped = ["z".to_owned(), "Network".to_owned()];

        let found = drives("DZCDN".chars(), &mapped);

        assert_eq!(found, ["C:", "D:", "N:"]);
    }

    #[test]
    fn this_machine_has_its_system_drive_among_the_fixed_ones_and_no_key_gives_no_name() {
        let system = env::var("SystemDrive").unwrap().to_uppercase();

        let found = fixed_drives();

        assert!(found.contains(&system), "{found:?}");
        assert_eq!(names_under(CURRENT_USER, "NoSuchKey7f3a9c"), [""; 0]);
    }

    #[rstest]
    #[case("S-1-5-21-1866-2-3-1001", true)]
    #[case::largest_number("S-1-5-21-4294967295-2-3-1001", true)]
    #[case::id_of_a_machine("S-1-5-21-1866-2-3", false)]
    #[case::one_number_more("S-1-5-21-1866-2-3-1001-5", false)]
    #[case::account_of_the_system("S-1-5-18", false)]
    #[case::profile_put_aside("S-1-5-21-1866-2-3-1001.bak", false)]
    #[case::way_out_of_the_folder(r"S-1-5-21-1866-2-3-..", false)]
    #[case::number_left_out("S-1-5-21-1866--3-1001", false)]
    #[case::zero_before_a_number("S-1-5-21-01866-2-3-1001", false)]
    #[case::sign_before_a_number("S-1-5-21-+1866-2-3-1001", false)]
    #[case::number_too_large("S-1-5-21-4294967296-2-3-1001", false)]
    #[case::small_letter("s-1-5-21-1866-2-3-1001", false)]
    #[case::not_an_id("Administrator", false)]
    fn id_of_an_account_is_the_start_and_four_numbers_as_windows_writes_them(
        #[case] id: &str,
        #[case] expected: bool,
    ) {
        assert_eq!(is_of_an_account(id), expected);
    }

    #[test]
    fn key_is_there_or_is_not_only_where_the_registry_says_so() {
        assert_eq!(is_a_key_there("SOFTWARE"), Some(true));
        assert_eq!(
            is_a_key_there("software"),
            Some(true),
            "letter case is not looked at"
        );
        assert_eq!(is_a_key_there("NoSuchKey7f3a9c"), Some(false));
        assert_eq!(
            is_a_key_there(r"SAM\SAM\Domains"),
            None,
            "a key that may not be read"
        );
    }

    #[rstest]
    #[case::under_the_id(&["P1"], &[], Some(true))]
    #[case::put_aside(&["P1.bak"], &[], Some(true))]
    #[case::neither(&["P2", "P2.bak"], &[], Some(false))]
    #[case::id_not_told(&["P1.bak"], &["P1"], None)]
    #[case::put_aside_not_told(&[], &["P1.bak"], None)]
    #[case::there_and_what_is_put_aside_not_told(&["P1"], &["P1.bak"], Some(true))]
    fn profile_is_looked_for_under_the_id_and_under_what_it_is_put_aside_as(
        #[case] there: &[&str],
        #[case] not_told: &[&str],
        #[case] expected: Option<bool>,
    ) {
        let key = |name: &&str| format!(r"{PROFILES}\{}", name.replace('P', "S-1-5-21-7-8-9-"));
        let (there, not_told): (Vec<_>, Vec<_>) = (
            there.iter().map(key).collect(),
            not_told.iter().map(key).collect(),
        );
        let is_there = |path: &str| {
            let is_told = !not_told.iter().any(|key| key == path);
            is_told.then(|| there.iter().any(|key| key == path))
        };

        assert_eq!(has_a_profile(is_there, "S-1-5-21-7-8-9-1"), expected);
    }

    #[rstest]
    #[case::with_a_profile_of_the_user(OWN, &[GONE, "S-1-5-21-7-8-9-500"])]
    #[case::without_a_profile_of_the_user("S-1-5-21-1866-2-3-1999", &[])]
    #[case::with_a_profile_of_the_user_not_told(NOT_TOLD, &[])]
    #[case::without_a_user("", &[])]
    fn accounts_are_removed_only_where_the_registry_says_so_of_them_and_knows_the_user(
        #[case] own: &str,
        #[case] expected: &[&str],
    ) {
        let has_a_profile = |id: &str| match id {
            OWN | "S-1-5-21-1866-2-3-1002" => Some(true),
            NOT_TOLD => None,
            _ => Some(false),
        };
        let folders = [GONE, OWN, "S-1-5-21-7-8-9-500", "S-1-5-18"];
        let folders = folders
            .into_iter()
            .chain(["S-1-5-21-1866-2-3-1002", NOT_TOLD]);
        let folders = folders.chain([GONE, "S-1-5-21-7", "Stray"]);

        let found = without_a_profile(folders.map(str::to_owned).collect(), has_a_profile, own);

        assert_eq!(found, expected);
    }

    #[test]
    fn profile_moved_from_one_name_to_the_other_while_it_is_looked_for_is_found() {
        let asked = Cell::new(0);
        let put_aside = format!(r"{PROFILES}\S-1-5-21-7-8-9-1.bak");
        // Put aside at first, and under the id from the third question on.
        let is_there = |path: &str| {
            asked.set(asked.get() + 1);
            Some((path == put_aside) == (asked.get() < 2))
        };

        let found = has_a_profile(is_there, "S-1-5-21-7-8-9-1");

        assert_eq!((found, asked.get()), (Some(true), 3));
    }

    #[test]
    fn account_of_the_user_is_never_removed_though_its_profile_comes_only_while_others_are_asked() {
        let is_asked_of_another = Cell::new(false);
        let has_a_profile = |id: &str| {
            is_asked_of_another.set(is_asked_of_another.get() || id == GONE);
            Some(id == OWN && is_asked_of_another.get())
        };
        let folders = [OWN, GONE].map(str::to_owned).to_vec();

        let found = without_a_profile(folders, has_a_profile, OWN);

        assert_eq!(found, [GONE]);
    }

    #[test]
    fn an_exclusively_held_recycle_bin_contributes_names_only_after_release() {
        use std::fs;
        use std::os::windows::fs::OpenOptionsExt;

        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;

        let tree = Tree::new();
        let bin = tree.directory(r"C\$Recycle.Bin");
        tree.directory(&format!(r"C\$Recycle.Bin\{GONE}"));
        let path = bin.to_str().unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&bin)
            .unwrap();
        assert_eq!(names_in(path), [""; 0]);
        drop(held);
        assert_eq!(names_in(path), [GONE]);
    }

    #[test]
    fn removed_accounts_are_read_from_the_recycle_bins_of_the_drives_and_the_profiles_here() {
        let tree = Tree::new();
        let own = account().unwrap();
        for folder in [own.as_str(), GONE, "S-1-5-18", "Stray"] {
            tree.directory(&format!(r"C\$Recycle.Bin\{folder}"));
        }
        tree.file(&format!(r"D\$Recycle.Bin\{GONE}\$RA1B2C3.txt"), 5);
        tree.file(r"D\$Recycle.Bin\S-1-5-21-7-8-9-500", 5);
        tree.directory("E");
        tree.directory(r"G\$Recycle.Bin\S-1-5-21-7-8-9-777");
        let _denied = tree.deny_listing(r"G\$Recycle.Bin");
        tree.directory("H");
        tree.directory(r"Elsewhere\S-1-5-21-7-8-9-888");
        tree.junction(r"H\$Recycle.Bin", &tree.path("Elsewhere"));
        let drives =
            ["C", "D", "E", "F", "G", "H"].map(|drive| tree.path(drive).display().to_string());
        assert_eq!(
            names_in(&format!(r"{}\*\$Recycle.Bin", tree.root.display())),
            [""; 0]
        );
        let drives = || drives.iter().map(String::as_str);

        let found = removed_accounts(drives(), &own);
        let of_nobody_here = removed_accounts(drives(), GONE);

        assert_eq!(found, [GONE, "S-1-5-21-7-8-9-500"]);
        assert_eq!(of_nobody_here, [""; 0]);
        let in_small_letters = own.to_lowercase();
        assert_eq!(has_a_profile(is_a_key_there, &in_small_letters), Some(true));
    }

    #[test]
    fn account_is_the_one_of_the_token_and_has_the_profile_of_this_user() {
        let profile = env::var("UserProfile").unwrap();

        let found = account().unwrap();

        assert!(found.starts_with("S-1-5-"), "{found}");
        let listed = format!(r"{PROFILES}\{found}");
        let of_the_machine = LOCAL_MACHINE
            .open(listed)
            .unwrap()
            .get_string("ProfileImagePath");
        assert!(of_the_machine.unwrap().eq_ignore_ascii_case(&profile));
        let too_small = handle::user_of_the_process(&mut [0; 1]);
        assert!(
            too_small.is_err(),
            "storage that cannot hold the answer is refused"
        );
    }

    #[test]
    fn account_leaves_no_handle_open_however_often_it_is_asked_for() {
        let asked_once = account();
        let refused_once = handle::user_of_the_process(&mut [0; 1]).is_err();
        let before = handle::handles();

        let all_alike = (0..300).all(|_| account() == asked_once);
        let all_refused = (0..300).all(|_| handle::user_of_the_process(&mut [0; 1]).is_err());

        let after = handle::handles();
        assert!(all_alike && asked_once.is_some() && refused_once && all_refused);
        assert_eq!(after, before, "handles of the process before and after");
    }

    /// The bytes of a `TOKEN_USER` at the address 1000 whose pointer is `aim` past its id.
    fn token(aim: isize, id: &[u8]) -> Vec<u8> {
        let header = size_of::<usize>() + 8;
        let points_at = (1000 + header).wrapping_add_signed(aim);
        [&points_at.to_ne_bytes()[..], &[0; 8], id].concat()
    }

    #[rstest]
    #[case::account_of_the_system(0, OF_THE_SYSTEM, Some("S-1-5-18"))]
    #[case::account_of_a_user(0, OF_A_USER, Some("S-1-5-21-1866-4294967295-3-1001"))]
    #[case::authority_of_two_bytes(0, &[1, 1, 0, 0, 0, 0, 1, 2, 7, 0, 0, 0], Some("S-1-258-7"))]
    #[case::authority_of_five_bytes(0, &[1, 1, 0, 1, 0, 0, 0, 5, 18, 0, 0, 0], None)]
    #[case::pointer_at_the_end_of_the_storage(12, OF_THE_SYSTEM, None)]
    #[case::pointer_past_the_storage(13, OF_THE_SYSTEM, None)]
    #[case::fewer_numbers_than_counted(0, &OF_A_USER[..27], None)]
    #[case::cut_inside_the_authority(0, &OF_THE_SYSTEM[..5], None)]
    #[case::another_revision(0, &[2, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0], None)]
    fn id_of_a_token_is_read_only_where_it_lies_whole_inside_the_storage(
        #[case] aim: isize,
        #[case] id: &[u8],
        #[case] expected: Option<&str>,
    ) {
        let bytes = token(aim, id);

        assert_eq!(id_in_a_token(&bytes, 1000).as_deref(), expected);
        assert_eq!(id_in_a_token(&bytes[..size_of::<usize>() - 1], 1000), None);
    }

    #[test]
    fn id_of_a_token_is_not_read_from_before_the_storage_though_an_id_lies_at_its_start() {
        let like_an_id = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0, 0, 0, 0, 0];
        let pointer = usize::from_ne_bytes(*like_an_id.first_chunk().unwrap());

        let from_the_start = id_in_a_token(&like_an_id, pointer);
        let from_before = id_in_a_token(&like_an_id, pointer + 1);

        assert_eq!(from_the_start.as_deref(), Some("S-1-5-18"));
        assert_eq!(from_before, None);
    }
}
