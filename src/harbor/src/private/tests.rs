use std::path::Path;

use super::rule::*;
use super::*;
use crate::plan::Language;

/// An ordinary local account, `S-1-5-21-1-2-3-<last>`.
fn account(last: u8) -> Vec<u8> {
    let mut sid = vec![1, 5, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0];
    for part in [1, 2, 3, last] {
        sid.extend([part, 0, 0, 0]);
    }
    sid
}

const USERS: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 33, 2, 0, 0];
const EVERYONE: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0];
const NTFS: Drive = Drive {
    keeps_owners: true,
    network: false,
};
const HOLDS: [Holds; 3] = [Holds::Secrets, Holds::Backups, Holds::Data];

fn found(what: What, owner: &[u8]) -> Found<'_> {
    Found { what, owner }
}

#[test]
fn a_private_folder_belongs_to_this_account_administrators_or_system() {
    let me = account(10);
    for owner in [&me[..], &ADMINISTRATORS, &SYSTEM] {
        assert_eq!(refusal(found(What::Folder, owner), &me), None, "{owner:?}");
    }
    let service = SERVICES[0].1;
    for owner in [
        &account(11)[..],
        &USERS,
        &EVERYONE,
        &service,
        &me[..me.len() - 1],
        &[],
    ] {
        let code = refusal(found(What::Folder, owner), &me);
        assert_eq!(code, Some(OWNER), "{owner:?}");
    }
}

#[test]
fn a_link_a_disk_or_a_file_is_refused_whoever_owns_it() {
    let me = account(10);
    for (what, code) in [(What::Link, LINK), (What::Disk, DISK), (What::File, FILE)] {
        for owner in [&me[..], &account(11)] {
            assert_eq!(refusal(found(what, owner), &me), Some(code));
            assert_eq!(refusal_on(found(what, owner), NTFS, &me), Some(code));
        }
    }
}

#[test]
fn what_is_in_a_private_folder_is_judged_as_the_folder_is() {
    let me = account(10);
    for holds in HOLDS {
        for what in [What::Folder, What::File] {
            for owner in [&me[..], &ADMINISTRATORS, &SYSTEM] {
                assert_eq!(refusal_in(found(what, owner), holds, &me), None);
            }
            for owner in [&account(11)[..], &USERS, &EVERYONE, &[]] {
                let code = refusal_in(found(what, owner), holds, &me);
                assert_eq!(code, Some(OWNER), "{holds:?} {what:?} {owner:?}");
            }
        }
        for (what, code) in [(What::Link, LINK), (What::Disk, DISK)] {
            assert_eq!(refusal_in(found(what, &me), holds, &me), Some(code));
        }
    }
}

/// An installation that has run holds files its services wrote, each as the
/// account of its own service. They are at home in the data and nowhere else.
#[test]
fn what_the_services_wrote_is_at_home_in_the_data_only() {
    let me = account(10);
    for (name, sid) in SERVICES {
        for what in [What::Folder, What::File] {
            assert_eq!(
                refusal_in(found(what, &sid), Holds::Data, &me),
                None,
                "{name}"
            );
            for holds in [Holds::Secrets, Holds::Backups] {
                assert_eq!(refusal_in(found(what, &sid), holds, &me), Some(OWNER));
            }
        }
        assert_eq!(
            refusal_in(found(What::Link, &sid), Holds::Data, &me),
            Some(LINK)
        );
    }
    // `S-1-5-80` and another service's name.
    let mut other = SERVICES[0].1;
    other[31] ^= 1;
    assert_eq!(
        refusal_in(found(What::File, &other), Holds::Data, &me),
        Some(OWNER)
    );
}

#[test]
fn what_a_backup_copied_is_judged_by_its_owner_alone() {
    let me = account(10);
    for what in [What::Folder, What::File, What::Link] {
        assert_eq!(refusal_copied(found(what, &me), &me), None);
        assert_eq!(refusal_copied(found(what, &account(11)), &me), Some(OWNER));
        assert_eq!(refusal_copied(found(what, &[]), &me), Some(OWNER));
    }
}

#[test]
fn a_drive_that_keeps_no_owners_or_not_ours_is_named_as_the_reason() {
    let me = account(10);
    let drive = |keeps_owners, network| Drive {
        keeps_owners,
        network,
    };
    for (owner, on, code) in [
        (&me[..], NTFS, None),
        (&EVERYONE, NTFS, Some(OWNER)),
        (&EVERYONE, drive(false, false), Some(DRIVE)),
        (&me, drive(false, false), Some(DRIVE)),
        (&me, drive(true, true), None),
        (&account(11), drive(true, true), Some(NETWORK)),
        (&EVERYONE, drive(false, true), Some(NETWORK)),
        (&me, drive(false, true), Some(NETWORK)),
    ] {
        assert_eq!(
            refusal_on(found(What::Folder, owner), on, &me),
            code,
            "{on:?}"
        );
    }
    // The folder could not even be made there.
    for error in [1, 5, 50, 1307, 1336, 1337, 1338] {
        assert_eq!(not_kept(Some(error), true), Some(NETWORK), "{error}");
        assert_eq!(not_kept(Some(error), false), None, "{error}");
    }
    // A full disk, or a name that is not one, is said as Windows says it.
    for error in [Some(112), Some(123), None] {
        assert_eq!(not_kept(error, true), None);
    }
}

#[test]
fn a_folder_that_does_not_let_this_account_in_says_who_may() {
    let me = account(10);
    assert_eq!(closed(&ADMINISTRATORS, &me), ELEVATE);
    assert_eq!(closed(&account(11), &me), OWNER);
    for owner in [&SYSTEM[..], &me, &[]] {
        assert_eq!(closed(owner, &me), CLOSED);
    }
}

#[test]
fn a_mounted_disk_is_told_from_a_junction() {
    let volume = r"Volume{0a1b2c3d-0000-0000-0000-100000000000}\";
    for start in [r"\\?\", r"\??\"] {
        assert!(is_disk(Path::new(&format!("{start}{volume}"))));
        assert!(is_disk(Path::new(&format!(
            "{start}{}",
            volume.to_uppercase()
        ))));
    }
    for target in [
        r"C:\Volume{0a1b2c3d}",
        r"D:\Backups",
        r"\\?\D:\Backups",
        r"\\?\Vol",
        r"\\server\share",
        "",
    ] {
        assert!(!is_disk(Path::new(target)), "{target}");
    }
}

#[test]
fn a_refusal_names_the_folder_in_both_languages() {
    let mut said = std::collections::BTreeSet::new();
    let codes = [LINK, DISK, FILE, OWNER, CLOSED, ELEVATE, DRIVE, NETWORK];
    for code in codes {
        let error = Error::Folder {
            path: r"C:\ProgramData\Kept".into(),
            code,
        };
        let english = error.words(Language::En);
        assert_eq!(error.to_string(), english);
        for words in [english, error.words(Language::Tr)] {
            assert!(words.starts_with(r"C:\ProgramData\Kept "), "{words}");
            assert!(!words.contains("harbor."), "{words}");
            assert!(!words.contains('{'), "{words}");
            said.insert(words);
        }
    }
    assert_eq!(said.len(), codes.len() * 2, "each reason has its own words");
    let words = |code| {
        let path = r"D:\Backups".into();
        Error::Folder { path, code }.to_string()
    };
    assert!(words(ELEVATE).contains("Run as administrator"));
    assert!(words(DISK).contains(r"such as D:\Backups\Backups"));
    assert!(words(DRIVE).contains("NTFS"));
}

#[cfg(windows)]
pub(crate) mod on_windows {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use crate::Error;
    use crate::install::{private_file, private_folder, take_away};
    use crate::private::rule::{DISK, LINK, OWNER, SERVICES};
    use crate::private::windows::{Private, make};
    use crate::private::{Holds, look, take, whole};

    fn temp_folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("harbor-private-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&folder).ok();
        std::fs::create_dir_all(&folder).expect("temp folder");
        folder
    }

    /// Run a check on one path in Windows' own shell. `$acl`, `$rules` and
    /// `$me` are the path's rights, their entries and this account.
    fn holds(path: &Path, check: &str) {
        let script = format!(
            "$ErrorActionPreference = 'Stop'
             $me = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
             $acl = (Get-Item -LiteralPath $env:CHECKED -Force).GetAccessControl()
             $owner = $acl.GetOwner([Security.Principal.SecurityIdentifier]).Value
             $rules = @($acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier]))
             if (!({check})) {{ throw ($owner + ' ' + $acl.Sddl) }}"
        );
        let output = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .env("CHECKED", path)
            // Started from PowerShell 7 it would look for its modules there.
            .env_remove("PSModulePath")
            .output()
            .expect("read the rights");
        assert!(
            output.status.success(),
            "{}: {check}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    const ONLY_ME: &str = "$rules.Count -eq 1 -and $rules[0].IdentityReference.Value -eq $me \
        -and $rules[0].AccessControlType -eq 'Allow'";

    fn refused(path: &Path, expected: &str) {
        says(private_folder(path), path, expected);
    }

    /// The refusal names `path`, and why.
    fn says(result: Result<(), Error>, path: &Path, expected: &str) {
        let error = result.expect_err("refused");
        assert!(
            matches!(&error, Error::Folder { code, path: named }
                if *code == expected && named == path),
            "{error}"
        );
    }

    /// The path with the system's own separators: these programs read a slash
    /// as the start of an option.
    fn native(path: &Path) -> PathBuf {
        path.components().collect()
    }

    /// Give a file or a folder to another account, `sid`. That needs a right an
    /// ordinary account does not have; GitHub's machine has it, and there a
    /// test may not pass without it.
    ///
    /// A private folder lets this account write into it, not change its owner.
    /// So Administrators are let in first, on this one path.
    pub(crate) fn give(path: &Path, sid: &str) -> bool {
        Command::new("icacls.exe")
            .arg(native(path))
            .args(["/grant", "*S-1-5-32-544:(F)"])
            .output()
            .expect("icacls");
        let given = Command::new("icacls.exe")
            .arg(native(path))
            .args(["/setowner", &format!("*{sid}")])
            .output()
            .expect("icacls");
        if !given.status.success() {
            assert!(
                std::env::var_os("GITHUB_ACTIONS").is_none(),
                "{}",
                String::from_utf8_lossy(&given.stderr)
            );
            eprintln!("not proven here: this account cannot give a folder to another owner");
        }
        given.status.success()
    }

    /// The three services, made for one test and never started: Windows gives
    /// nothing to a service's account while there is no such service. One that
    /// was here before is left alone.
    pub(crate) struct Services {
        made: Vec<&'static str>,
        _alone: std::sync::MutexGuard<'static, ()>,
    }

    impl Services {
        pub(crate) fn made() -> Self {
            static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let alone = ALONE
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let made = SERVICES
                .iter()
                .map(|(name, _)| *name)
                .filter(|name| {
                    Command::new("sc.exe")
                        .args(["create", name, "binPath=", "xlarge-test.exe"])
                        .output()
                        .expect("sc.exe")
                        .status
                        .success()
                })
                .collect();
            Self {
                made,
                _alone: alone,
            }
        }
    }

    impl Drop for Services {
        fn drop(&mut self) {
            for name in &self.made {
                Command::new("sc.exe").args(["delete", name]).output().ok();
            }
        }
    }

    /// Guests stands in for a second account.
    pub(crate) const GUESTS: &str = "S-1-5-32-546";

    fn junction(link: &Path, target: &Path) {
        let made = Command::new("cmd.exe")
            .args(["/C", "mklink", "/J"])
            .args([native(link), native(target)])
            .output()
            .expect("mklink");
        assert!(made.status.success(), "{made:?}");
    }

    /// A backup by its files, as this account left it.
    fn a_backup(folder: &Path) {
        std::fs::create_dir_all(folder.join("files/deep")).expect("backup");
        for name in [
            "backup.json",
            "checksum",
            "database.xlarge",
            "files/deep/note",
        ] {
            std::fs::write(folder.join(name), "kept").expect("file");
        }
    }

    /// `make` alone: what the creating call left, before anything looks again.
    #[test]
    fn a_new_folder_and_its_new_parent_are_created_with_their_owner_and_list() {
        let root = temp_folder("new");
        let parent = root.join("parent");
        let folder = parent.join("backups");
        make(&folder, &Private::folder().expect("this account")).expect("create");
        for path in [&parent, &folder] {
            holds(path, "$owner -eq $me -and $acl.AreAccessRulesProtected");
            holds(path, ONLY_ME);
        }
        private_folder(&folder).expect("the folder it made is accepted");
        std::fs::write(folder.join("kept"), "kept").expect("this account writes");
        holds(&folder.join("kept"), ONLY_ME);
        std::fs::remove_dir_all(&root).expect("this account removes");
    }

    /// The folder an earlier version left: made with its parent's rights, by
    /// this account or, when it is elevated, by Administrators.
    #[test]
    fn a_folder_this_account_made_is_kept_and_its_children_follow_the_new_list() {
        let root = temp_folder("mine");
        let folder = root.join("backups");
        std::fs::create_dir_all(folder.join("old")).expect("folder");
        std::fs::write(folder.join("old/export"), "kept").expect("export");
        private_folder(&folder).expect("accepted");
        private_folder(&folder).expect("and accepted again");
        holds(&folder, "$acl.AreAccessRulesProtected");
        for path in [&folder, &folder.join("old"), &folder.join("old/export")] {
            holds(path, ONLY_ME);
        }
        assert_eq!(
            std::fs::read(folder.join("old/export")).expect("read"),
            b"kept"
        );
        std::fs::remove_dir_all(&root).expect("this account removes");
    }

    #[test]
    fn a_folder_of_another_owner_is_refused_and_left_as_it_is() {
        let root = temp_folder("theirs");
        let folder = root.join("backups");
        std::fs::create_dir(&folder).expect("folder");
        if !give(&folder, GUESTS) {
            std::fs::remove_dir_all(&root).ok();
            return;
        }
        refused(&folder, OWNER);
        says(look(&folder, Holds::Backups), &folder, OWNER);
        holds(
            &folder,
            "$owner -eq 'S-1-5-32-546' -and !$acl.AreAccessRulesProtected",
        );
        assert_eq!(std::fs::read_dir(&folder).expect("read").count(), 0);
        std::fs::remove_dir_all(&root).expect("clean up");
    }

    #[test]
    fn a_junction_and_a_file_are_refused_and_the_target_is_left_as_it_is() {
        let root = temp_folder("junction");
        let target = root.join("target");
        let link = root.join("backups");
        std::fs::create_dir(&target).expect("target");
        junction(&link, &target);
        refused(&link, LINK);
        holds(&target, "!$acl.AreAccessRulesProtected");
        assert_eq!(std::fs::read_dir(&target).expect("read").count(), 0);
        // A junction whose target is gone is still a junction.
        std::fs::remove_dir(&target).expect("remove the target");
        refused(&link, LINK);
        assert!(!target.exists());

        let file = root.join("file");
        std::fs::write(&file, "kept").expect("file");
        refused(&file, "harbor.error.folder.file");
        assert_eq!(std::fs::read(&file).expect("read"), b"kept");
        std::fs::remove_dir_all(&root).expect("clean up");
    }

    /// What is another account's in our own folder is named, nothing is written
    /// or changed, and it is still there afterwards.
    #[test]
    fn what_another_account_owns_in_our_folder_is_named_and_left_as_it_is() {
        for (name, inner) in [
            ("child-file", "20990101T000000Z.txt"),
            ("child-folder", "20990101T000000Z"),
            ("child-part", ".20990101T000000Z.part"),
            ("in-backup", "20260601T120000Z/backup.json"),
            ("in-part", ".20260601T120000Z.part/database.xlarge"),
        ] {
            let root = temp_folder(name);
            let folder = root.join("backups");
            a_backup(&folder.join("20260601T120000Z"));
            let theirs = folder.join(inner);
            if name == "child-folder" || name == "child-part" {
                std::fs::create_dir(&theirs).expect("folder");
            } else {
                std::fs::create_dir_all(theirs.parent().expect("parent")).expect("parent");
                std::fs::write(&theirs, "theirs").expect("file");
            }
            if !give(&theirs, GUESTS) {
                std::fs::remove_dir_all(&root).ok();
                return;
            }
            says(look(&folder, Holds::Backups), &theirs, OWNER);
            says(take(&folder, Holds::Backups), &theirs, OWNER);
            let listed = crate::backup::list(&folder).map(|_| ());
            says(listed, &theirs, OWNER);
            holds(&folder, "!$acl.AreAccessRulesProtected");
            holds(&theirs, "$owner -eq 'S-1-5-32-546'");
            std::fs::remove_dir_all(&root).expect("clean up");
        }
    }

    /// Deeper than the files a folder is judged by. It is found when that one
    /// backup is about to be read back or removed.
    #[test]
    fn what_another_account_owns_deep_in_a_backup_stops_its_removal() {
        let root = temp_folder("deep");
        let folder = root.join("backups");
        let backup = folder.join("20260601T120000Z");
        a_backup(&backup);
        let record = r#"{"id":"20260601T120000Z","time":"","version":null,"tenant":"acme","bytes":0,"files":0}"#;
        std::fs::write(backup.join("backup.json"), record).expect("record");
        let theirs = backup.join("files").join("deep").join("note");
        if !give(&theirs, GUESTS) {
            std::fs::remove_dir_all(&root).ok();
            return;
        }
        take(&folder, Holds::Backups).expect("nothing the folder is judged by is theirs");
        assert_eq!(crate::backup::list(&folder).expect("list").entries.len(), 1);
        says(whole(&backup), &theirs, OWNER);
        says(crate::backup::verify(&backup), &theirs, OWNER);
        let ids = ["20260601T120000Z".to_string()];
        says(crate::backup::remove(&folder, &ids), &theirs, OWNER);
        assert!(theirs.exists() && backup.join("database.xlarge").exists());
        says(take_away(&theirs), &theirs, OWNER);
        std::fs::remove_dir_all(&root).expect("clean up");
    }

    #[test]
    fn a_junction_in_our_folder_is_refused_and_its_target_is_left_as_it_is() {
        let root = temp_folder("inner-junction");
        let folder = root.join("backups");
        let target = root.join("target");
        a_backup(&target);
        for inner in ["20990101T000000Z", "20260601T120000Z/files"] {
            std::fs::create_dir_all(folder.join("20260601T120000Z")).expect("folder");
            let link = folder.join(inner);
            junction(&link, &target);
            says(look(&folder, Holds::Backups), &link, LINK);
            says(take(&folder, Holds::Backups), &link, LINK);
            holds(&folder, "!$acl.AreAccessRulesProtected");
            holds(&target, "!$acl.AreAccessRulesProtected");
            assert_eq!(std::fs::read_dir(&target).expect("target").count(), 4);
            std::fs::remove_dir(&link).expect("the junction alone");
        }
        std::fs::remove_dir_all(&root).expect("clean up");
    }

    /// The accounts of the services, as Windows itself works them out, and
    /// what an installation that has run looks like.
    #[test]
    fn the_services_accounts_are_theirs_and_their_files_stay_usable() {
        let _services = Services::made();
        for (name, sid) in SERVICES {
            let mut text = "S-1-5".to_string();
            for part in sid[8..].chunks(4) {
                let part = u32::from_le_bytes(part.try_into().expect("four bytes"));
                text.push_str(&format!("-{part}"));
            }
            let output = Command::new("sc.exe")
                .args(["showsid", name])
                .output()
                .expect("sc.exe");
            let said = String::from_utf8_lossy(&output.stdout).into_owned();
            assert!(said.contains(&text), "{name}: {text}: {said}");

            let root = temp_folder(name);
            let folder = root.join("database");
            std::fs::create_dir(&folder).expect("folder");
            let written = folder.join("store");
            std::fs::write(&written, "rows").expect("file");
            if give(&written, &text) {
                take(&folder, Holds::Data).expect("a service's own file");
                says(take(&folder, Holds::Secrets), &written, OWNER);
            }
            std::fs::remove_dir_all(&root).expect("clean up");
        }
    }

    /// Past the 260 characters a path may have without its prefix: made, taken
    /// again, written into, looked at and moved.
    #[test]
    fn a_long_path_opens_wherever_it_can_be_made() {
        let root = temp_folder("long");
        let mut folder = root.clone();
        while folder.as_os_str().len() < 320 {
            folder.push("a-name-of-thirty-characters-xx");
        }
        take(&folder, Holds::Backups).expect("made");
        take(&folder, Holds::Backups).expect("taken again");
        a_backup(&folder.join("20260601T120000Z"));
        private_file(&folder.join("20260601T120000Z/database.xlarge")).expect("a private file");
        take(&folder, Holds::Backups).expect("looked at");
        whole(&folder.join("20260601T120000Z")).expect("whole");
        std::fs::remove_dir_all(&root).expect("clean up");
    }

    /// This computer's own system disk, given a second name in a folder. Where
    /// it cannot be mounted the decision is still tested, above.
    #[test]
    fn a_disk_mounted_on_a_folder_is_told_what_to_give_instead() {
        let root = temp_folder("disk");
        let folder = root.join("disk");
        std::fs::create_dir(&folder).expect("folder");
        let drive = std::env::var("SystemDrive").unwrap_or("C:".into()) + r"\";
        let volume = Command::new("mountvol.exe")
            .args([&drive, "/L"])
            .output()
            .expect("mountvol");
        let volume = String::from_utf8_lossy(&volume.stdout).trim().to_string();
        let mounted = Command::new("mountvol.exe")
            .arg(&folder)
            .arg(&volume)
            .output()
            .expect("mountvol");
        if mounted.status.success() {
            let said = private_folder(&folder);
            let removed = Command::new("mountvol.exe")
                .arg(&folder)
                .arg("/D")
                .status()
                .expect("mountvol");
            assert!(removed.success(), "the disk is still mounted");
            says(said, &folder, DISK);
        } else {
            eprintln!("not proven here: this account cannot mount a disk on a folder");
        }
        std::fs::remove_dir(&folder).expect("an empty folder");
        std::fs::remove_dir_all(&root).expect("clean up");
    }
}
