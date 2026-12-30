use super::*;
use crate::Error;
use crate::plan::Language;

/// An ordinary local account, `S-1-5-21-1-2-3-<last>`.
fn account(last: u8) -> Vec<u8> {
    let mut sid = vec![1, 5, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0];
    for part in [1, 2, 3, last] {
        sid.extend([part, 0, 0, 0]);
    }
    sid
}

#[test]
fn a_private_folder_belongs_to_this_account_administrators_or_system() {
    let me = account(10);
    let decide = |owner: &[u8]| {
        refusal(
            Found {
                link: false,
                folder: true,
                owner,
            },
            &me,
        )
    };
    for owner in [&me[..], &ADMINISTRATORS, &SYSTEM] {
        assert_eq!(decide(owner), None, "{owner:?}");
    }
    let users = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 33, 2, 0, 0];
    let everyone = [1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0];
    for owner in [
        &account(11)[..],
        &users,
        &everyone,
        &me[..me.len() - 1],
        &[],
    ] {
        assert_eq!(
            decide(owner),
            Some("harbor.error.folder.owner"),
            "{owner:?}"
        );
    }
}

#[test]
fn a_link_or_a_file_is_refused_whoever_owns_it() {
    let me = account(10);
    for (link, folder, code) in [
        (true, false, "harbor.error.folder.link"),
        (true, true, "harbor.error.folder.link"),
        (false, false, "harbor.error.folder.file"),
    ] {
        let found = Found {
            link,
            folder,
            owner: &me,
        };
        assert_eq!(refusal(found, &me), Some(code));
    }
}

#[test]
fn a_refusal_names_the_folder_in_both_languages() {
    for code in ["owner", "link", "file", "closed"] {
        let error = Error::Folder {
            path: r"C:\ProgramData\Kept".into(),
            code: match code {
                "owner" => "harbor.error.folder.owner",
                "link" => "harbor.error.folder.link",
                "file" => "harbor.error.folder.file",
                _ => "harbor.error.folder.closed",
            },
        };
        let english = error.words(Language::En);
        let turkish = error.words(Language::Tr);
        assert_eq!(error.to_string(), english);
        assert_ne!(english, turkish);
        for said in [english, turkish] {
            assert!(said.starts_with(r"C:\ProgramData\Kept "), "{said}");
            assert!(!said.contains("harbor."), "{said}");
        }
    }
}

#[cfg(windows)]
mod on_windows {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use crate::Error;
    use crate::install::private_folder;
    use crate::private::windows::{Private, make};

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
        let error = private_folder(path).expect_err("refused");
        assert!(
            matches!(&error, Error::Folder { code, .. } if *code == expected),
            "{error}"
        );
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

    /// Guests stands in for a second account. Giving a folder away needs a
    /// right an ordinary account does not have; GitHub's machine has it.
    #[test]
    fn a_folder_of_another_owner_is_refused_and_left_as_it_is() {
        let root = temp_folder("theirs");
        let folder = root.join("backups");
        std::fs::create_dir(&folder).expect("folder");
        let given = Command::new("icacls.exe")
            .arg(&folder)
            .args(["/setowner", "*S-1-5-32-546"])
            .output()
            .expect("icacls");
        if !given.status.success() {
            assert!(
                std::env::var_os("GITHUB_ACTIONS").is_none(),
                "{}",
                String::from_utf8_lossy(&given.stderr)
            );
            eprintln!("not proven here: this account cannot give a folder to another owner");
            std::fs::remove_dir_all(&root).ok();
            return;
        }
        refused(&folder, "harbor.error.folder.owner");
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
        let made = Command::new("cmd.exe")
            .args(["/C", "mklink", "/J"])
            .args([&link, &target])
            .output()
            .expect("mklink");
        assert!(made.status.success(), "{made:?}");
        refused(&link, "harbor.error.folder.link");
        holds(&target, "!$acl.AreAccessRulesProtected");
        assert_eq!(std::fs::read_dir(&target).expect("read").count(), 0);
        // A junction whose target is gone is still a junction.
        std::fs::remove_dir(&target).expect("remove the target");
        refused(&link, "harbor.error.folder.link");
        assert!(!target.exists());

        let file = root.join("file");
        std::fs::write(&file, "kept").expect("file");
        refused(&file, "harbor.error.folder.file");
        assert_eq!(std::fs::read(&file).expect("read"), b"kept");
        std::fs::remove_dir_all(&root).expect("clean up");
    }
}
