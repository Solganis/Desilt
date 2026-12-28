//! The rules that are part of the program itself, for what no rule base can say.

use crate::rule::{Origin, Rule};
use crate::winapp2;

const SOURCE: &str = include_str!("../../../rules/Desilt.ini");

#[must_use]
pub fn rules() -> Vec<Rule> {
    let mut rules = winapp2::parse(SOURCE).rules;
    for rule in &mut rules {
        rule.origin = Origin::BuiltIn;
    }
    rules
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};

    use rstest::rstest;

    use super::*;
    use crate::class::Class;
    use crate::environment::Environment;
    use crate::registry::SystemRegistry;
    use crate::rule::Recursion;
    use crate::scan::{ScanProblem, Scanner};
    use crate::testing::Tree;

    const OWN: &str = "S-1-5-21-1866-2-3-1001";
    const ANOTHER: &str = "S-1-5-21-1866-2-3-1002";
    const REMOVED: &str = "S-1-5-21-7-8-9-500";
    /// The variable each rule of the file takes its accounts from, in the order of the file.
    const VARIABLES: [&str; 2] = ["UserSid", "RemovedSid"];
    /// What was thrown away, from the folder of an account in a bin, with its size.
    const THROWN: [(&str, usize); 6] = [
        (r"$IA1B2C3.txt", 30),
        (r"$ID4E5F6", 40),
        (r"$IG7H8I9.d", 20),
        (r"$RA1B2C3.txt", 500),
        (r"$RD4E5F6\inside\deep.bin", 700),
        (r"$RG7H8I9.d\file.txt", 60),
    ];
    /// What lies in that folder and is no item of a bin, though some of it is named nearly so.
    const NOT_ITEMS: [&str; 6] = [
        r"$Important.txt",
        r"$R.txt",
        r"$Recovery\notes.txt",
        r"Other\note.txt",
        "desktop.ini",
        "stray.txt",
    ];
    const OF_ANOTHER: [&str; 2] = [r"$RTHEIR1\inside.txt", r"$RTHEIRS.txt"];

    fn scanner(drives: &[PathBuf]) -> Scanner<SystemRegistry> {
        let drives = drives.iter().map(|drive| drive.to_str().unwrap());
        let environment = Environment::default().with("FixedDrive", drives);
        let environment = environment.with("UserSid", [OWN]);
        Scanner::new(environment.with("RemovedSid", [REMOVED]), SystemRegistry)
    }

    /// Two drives with a Recycle Bin of the user, of a removed account and of another account
    /// that is there, and a third drive without one.
    fn machine() -> (Tree, Scanner<SystemRegistry>) {
        let tree = Tree::new();
        for drive in ["C", "D"] {
            for account in [OWN, REMOVED] {
                let folder = format!(r"{drive}\$Recycle.Bin\{account}");
                for (name, size) in THROWN {
                    tree.file(&format!(r"{folder}\{name}"), size);
                }
                tree.directory(&format!(r"{folder}\$RD4E5F6\empty"));
                for name in NOT_ITEMS {
                    tree.file(&format!(r"{folder}\{name}"), 7);
                }
            }
            for name in OF_ANOTHER {
                tree.file(&format!(r"{drive}\$Recycle.Bin\{ANOTHER}\{name}"), 900);
            }
            tree.file(&format!(r"{drive}\Users\kept.txt"), 5);
        }
        tree.directory("E");
        let drives = ["C", "D", "E"].map(|drive| tree.path(drive));
        (tree, scanner(&drives))
    }

    /// Every file and every empty directory below `root`. Links are not gone through.
    fn left(root: &Path) -> Vec<String> {
        let mut seen = Vec::new();
        let mut pending = vec![root.to_owned()];
        while let Some(directory) = pending.pop() {
            let entries = fs::read_dir(&directory).unwrap();
            let entries: Vec<PathBuf> = entries.map(|entry| entry.unwrap().path()).collect();
            let is_walked = |path: &PathBuf| path.is_dir() && !path.is_symlink();
            let is_empty = |path: &PathBuf| fs::read_dir(path).unwrap().next().is_none();
            let is_a_leaf = |path: &PathBuf| !is_walked(path) || is_empty(path);
            let named = |path: &PathBuf| path.strip_prefix(root).unwrap().display().to_string();
            seen.extend(entries.iter().filter(|path| is_a_leaf(path)).map(named));
            pending.extend(entries.into_iter().filter(is_walked));
        }
        seen.sort_unstable();
        seen
    }

    /// What a rule takes from the folder of `account` on `drive`, as `left` names it.
    fn items(drive: &str, account: &str) -> Vec<String> {
        let names = THROWN.map(|(name, _)| name).into_iter();
        let names = names.chain([r"$RD4E5F6\empty"]);
        let items = names.map(|name| format!(r"{drive}\$Recycle.Bin\{account}\{name}"));
        items.collect()
    }

    fn found(tree: &Tree, scan: &crate::scan::RuleScan) -> Vec<(String, u64)> {
        let from_the_root =
            |path: PathBuf| path.strip_prefix(&tree.root).unwrap().display().to_string();
        let files = scan
            .files()
            .map(|file| (from_the_root(file.path()), file.size));
        let mut files: Vec<(String, u64)> = files.collect();
        files.sort_unstable();
        files
    }

    #[test]
    fn program_has_two_rules_of_its_own_that_take_the_same_things_and_their_text_reads_whole() {
        let read = winapp2::parse(SOURCE);
        let rules = rules();

        assert_eq!(read.diagnostics, []);
        let names: Vec<&str> = rules.iter().map(|rule| rule.name.as_str()).collect();
        assert_eq!(
            names,
            ["Windows Recycle Bin", "Recycle Bin of Removed Accounts"]
        );
        for rule in &rules {
            assert_eq!(
                (rule.origin, Class::of(rule)),
                (Origin::BuiltIn, Class::Personal)
            );
            let warning = rule.warning.as_deref();
            assert!(warning.is_some_and(|warning| warning.contains("cannot be restored")));
            let targets = rule.file_targets.iter();
            let recursions: Vec<Recursion> = targets.map(|target| target.recursion).collect();
            let whole = Recursion::RemoveSelf;
            assert_eq!(recursions, [Recursion::Flat, whole, whole]);
            assert_eq!((rule.detections.len(), rule.exclusions.len()), (1, 0));
        }
        let taken = |rule: &Rule| {
            let taken = format!("{:?}", (&rule.detections, &rule.file_targets));
            taken.replace("%RemovedSid%", "%UserSid%")
        };
        assert!(taken(&rules[0]).contains(r"%UserSid%"));
        assert_eq!(taken(&rules[0]), taken(&rules[1]));
    }

    #[rstest]
    #[case::of_the_user(0, OWN)]
    #[case::of_removed_accounts(1, REMOVED)]
    fn rule_lists_what_was_thrown_away_in_the_folders_of_its_accounts_on_every_drive(
        #[case] place: usize,
        #[case] account: &str,
    ) {
        let (tree, scanner) = machine();
        let rule = &rules()[place];
        let before = left(&tree.root);

        let scan = scanner.scan(rule);

        let of_a_drive = |drive: &str| {
            let thrown = THROWN.map(|(name, size)| {
                let path = format!(r"{drive}\$Recycle.Bin\{account}\{name}");
                (path, u64::try_from(size).unwrap())
            });
            thrown.to_vec()
        };
        assert_eq!(scan.problems, []);
        assert_eq!(
            found(&tree, &scan),
            [of_a_drive("C"), of_a_drive("D")].concat()
        );
        assert!(scanner.applies(rule));
        assert_eq!(left(&tree.root), before, "a scan changes nothing");
    }

    #[rstest]
    #[case::of_the_user(0, OWN)]
    #[case::of_removed_accounts(1, REMOVED)]
    fn rule_removes_what_was_thrown_away_in_the_folders_of_its_accounts_and_nothing_else(
        #[case] place: usize,
        #[case] account: &str,
    ) {
        let (tree, scanner) = machine();
        let rule = &rules()[place];
        let before = left(&tree.root);

        let cleaned = scanner.clean(rule);

        let gone = [items("C", account), items("D", account)].concat();
        let kept = before.iter().filter(|path| !gone.contains(path));
        let kept: Vec<String> = kept.cloned().collect();
        assert_eq!(cleaned.problems, []);
        assert_eq!(cleaned.files().count(), 2 * THROWN.len());
        assert_eq!(kept.len() + gone.len(), before.len());
        assert_eq!(left(&tree.root), kept);
    }

    #[test]
    fn rule_of_removed_accounts_takes_the_folders_of_each_of_them() {
        let tree = Tree::new();
        let too = "S-1-5-21-7-8-9-1001";
        for account in [REMOVED, too, OWN, ANOTHER] {
            tree.file(&format!(r"C\$Recycle.Bin\{account}\$RA1B2C3.txt"), 9);
        }
        let drive = tree.path("C");
        let environment = Environment::default().with("FixedDrive", [drive.to_str().unwrap()]);
        let environment = environment.with("UserSid", [OWN]);
        let scanner = Scanner::new(
            environment.with("RemovedSid", [REMOVED, too]),
            SystemRegistry,
        );

        let cleaned = scanner.clean(&rules()[1]);

        let kept = [ANOTHER, OWN].map(|account| format!(r"C\$Recycle.Bin\{account}\$RA1B2C3.txt"));
        let emptied = [too, REMOVED].map(|account| format!(r"C\$Recycle.Bin\{account}"));
        let mut expected = [kept, emptied].concat();
        expected.sort_unstable();
        assert_eq!(cleaned.problems, []);
        assert_eq!(left(&tree.root), expected);
    }

    #[rstest]
    #[case::of_the_user(0, OWN)]
    #[case::of_removed_accounts(1, REMOVED)]
    fn rule_goes_through_no_link_that_was_thrown_away_or_lies_in_what_was(
        #[case] place: usize,
        #[case] account: &str,
    ) {
        let (tree, scanner) = machine();
        let rule = &rules()[place];
        let elsewhere = tree.file(r"Elsewhere\precious.txt", 9);
        let thrown = format!(r"C\$Recycle.Bin\{account}\$RLINKED");
        let inside = format!(r"C\$Recycle.Bin\{account}\$RD4E5F6\inside\link");
        for link in [&thrown, &inside] {
            tree.junction(link, elsewhere.parent().unwrap());
        }

        let listed = scanner.scan(rule);
        let cleaned = scanner.clean(rule);

        let is_through_a_link = |(path, _): &(String, u64)| path.contains("precious");
        assert!(!found(&tree, &listed).iter().any(is_through_a_link));
        assert!(!found(&tree, &cleaned).iter().any(is_through_a_link));
        assert_eq!(fs::read(&elsewhere).unwrap(), b"xxxxxxxxx");
        assert!(
            tree.path(&thrown).is_symlink(),
            "a link that was thrown away is left where it is"
        );
    }

    #[rstest]
    #[case::of_the_user(0, OWN)]
    #[case::of_removed_accounts(1, REMOVED)]
    fn rule_takes_nothing_where_the_bin_or_the_folder_of_the_account_is_a_link(
        #[case] place: usize,
        #[case] account: &str,
    ) {
        let tree = Tree::new();
        let thrown = tree.file(r"Elsewhere\$RKEEPER.txt", 9);
        let below = tree.file(r"Elsewhere\$RFOLDER\deep.txt", 9);
        let of_the_account = tree.file(&format!(r"Bins\{account}\$RKEEPER.txt"), 9);
        tree.directory(r"C\$Recycle.Bin");
        tree.junction(
            &format!(r"C\$Recycle.Bin\{account}"),
            &tree.path("Elsewhere"),
        );
        tree.directory("D");
        tree.junction(r"D\$Recycle.Bin", &tree.path("Bins"));
        let scanner = scanner(&[tree.path("C"), tree.path("D")]);
        let rule = &rules()[place];

        let listed = scanner.scan(rule);
        let cleaned = scanner.clean(rule);

        assert_eq!((listed.files().count(), cleaned.files().count()), (0, 0));
        assert!(thrown.is_file() && below.is_file() && of_the_account.is_file());
    }

    #[rstest]
    #[case::of_the_user_on_the_first_drive(0, OWN, ["C", "D"])]
    #[case::of_the_user_on_the_last_drive(0, OWN, ["D", "C"])]
    #[case::of_removed_accounts_on_the_first_drive(1, REMOVED, ["C", "D"])]
    #[case::of_removed_accounts_on_the_last_drive(1, REMOVED, ["D", "C"])]
    fn rule_tells_of_a_folder_it_may_not_read_and_still_empties_the_folders_it_may(
        #[case] place: usize,
        #[case] account: &str,
        #[case] drives: [&str; 2],
    ) {
        let [denied_on, read_on] = drives;
        let (tree, scanner) = machine();
        let rule = &rules()[place];
        let before = left(&tree.root);
        let folder = format!(r"{denied_on}\$Recycle.Bin\{account}");
        let denied = tree.deny_listing(&folder);

        let listed = scanner.scan(rule);
        let cleaned = scanner.clean(rule);
        drop(denied);

        // Each of the three targets of the rule tells of the folder.
        let unreadable = vec![ScanProblem::Unreadable(tree.path(&folder)); 3];
        let gone = items(read_on, account);
        let kept = before.iter().filter(|path| !gone.contains(path));
        let kept: Vec<String> = kept.cloned().collect();
        assert_eq!(listed.files().count(), THROWN.len());
        assert_eq!(
            (listed.problems, cleaned.problems),
            (unreadable.clone(), unreadable)
        );
        assert_eq!(left(&tree.root), kept);
    }

    #[rstest]
    #[case::of_the_user(0, OWN)]
    #[case::of_removed_accounts(1, REMOVED)]
    fn rule_that_cannot_delete_what_lies_in_a_folder_that_was_thrown_away_finds_it_again(
        #[case] place: usize,
        #[case] account: &str,
    ) {
        let (tree, scanner) = machine();
        let rule = &rules()[place];
        let folder = format!(r"C\$Recycle.Bin\{account}");
        let held = tree.path(&format!(r"{folder}\$RD4E5F6\inside\deep.bin"));
        let mut options = fs::OpenOptions::new();
        let holder = options.read(true).share_mode(0).open(&held).unwrap();

        let cleaned = scanner.clean(rule);
        drop(holder);
        let again = scanner.scan(rule);

        // The record of the folder is gone by then: Windows shows the item no more, a scan does.
        assert_eq!(cleaned.problems, [ScanProblem::Undeletable(held.clone())]);
        assert!(held.is_file() && !tree.path(&format!(r"{folder}\$ID4E5F6")).exists());
        let left_behind = format!(r"{folder}\$RD4E5F6\inside\deep.bin");
        assert_eq!(found(&tree, &again), [(left_behind, 700)]);
    }

    #[rstest]
    #[case::of_the_user(0, OWN)]
    #[case::of_removed_accounts(1, REMOVED)]
    fn rule_does_not_apply_where_its_accounts_or_the_drives_are_not_known(
        #[case] place: usize,
        #[case] account: &str,
    ) {
        let (tree, _) = machine();
        let rule = &rules()[place];
        let drive = tree.path("C");
        let drives = Environment::default().with("FixedDrive", [drive.to_str().unwrap()]);
        let accounts = Environment::default().with(VARIABLES[place], [account]);
        let of_nobody = drives
            .clone()
            .with(VARIABLES[place], ["S-1-5-21-1866-2-3-1999"]);
        let of_the_other_rule = drives.clone().with(VARIABLES[1 - place], [account]);
        let before = left(&tree.root);

        for environment in [drives, accounts, of_nobody, of_the_other_rule] {
            let scanner = Scanner::new(environment, SystemRegistry);
            assert!(!scanner.applies(rule));
            assert_eq!(scanner.clean(rule).files().count(), 0);
        }
        assert_eq!(left(&tree.root), before);
    }
}
