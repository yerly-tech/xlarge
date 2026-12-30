use super::*;

#[test]
fn windows_installs_services_acls_and_a_firewall_plan() {
    let world = held_on("win-install", b"server-1", OsKind::Windows);
    let runtime = native(&world);
    let installed = runtime.perform("install", &world.env).expect("install");
    assert!(installed["admin_password"].is_string());
    assert!(
        world
            .host
            .commands()
            .iter()
            .all(|(program, _)| program != "useradd"),
        "a virtual service account is not a useradd"
    );
    assert!(world.host.ran(
        "sc.exe",
        &[
            "create",
            "xlarge-database",
            "binPath=",
            &format!(
                "\"{}\" start --bind 127.0.0.1:8000 --import-file \"{}\" \"surrealkv://{}\"",
                world.places.install.join("bin").join("surreal").display(),
                world.places.install.join("secrets").join("namespace.surql").display(),
                world.places.data.join("database").display(),
            ),
            "start=",
            "auto",
            "obj=",
            r"NT SERVICE\xlarge-database",
            "password=",
            "",
            "DisplayName=",
            "Yerly XL database",
        ]
    ));
    assert!(world.host.commands().iter().any(|(program, args)| {
        program == "sc.exe"
            && args
                .iter()
                .any(|arg| arg == "restart/5000/restart/5000/restart/5000")
    }));
    assert!(world.host.ran("sc.exe", &["start", "xlarge-caddy"]));
    let secrets = world
        .host
        .commands()
        .into_iter()
        .find(|(program, args)| program == "icacls.exe" && args[0].ends_with("secrets"))
        .expect("secrets acl");
    let text = secrets.1.join(" ");
    assert!(
        text.contains(r"NT SERVICE\xlarge-database:(OI)(CI)R"),
        "{text}"
    );
    assert!(!text.contains("xlarge-caddy"), "{text}");
    let script =
        std::fs::read_to_string(world.places.install.join("firewall-plan.ps1")).expect("plan");
    assert!(script.contains("New-NetFirewallRule"));
    assert!(script.contains("-LocalPort 443"));
    assert!(script.contains("-Profile Domain,Private"));
    assert!(world.host.commands().iter().any(|(program, args)| {
        program == "powershell.exe" && args.iter().any(|arg| arg == "-File")
    }));
    assert_eq!(
        std::fs::read(world.places.install.join("bin").join("surreal")).expect("bytes"),
        b"surreal-bytes"
    );
    let again = runtime.perform("install", &world.env).expect("second");
    assert_eq!(installed["admin_password"], again["admin_password"]);
    let status = runtime.perform("status", &world.env).expect("status");
    assert!(
        status["services"]
            .as_array()
            .expect("services")
            .iter()
            .all(|service| service["healthy"] == true)
    );
    let env_text = world
        .host
        .commands()
        .into_iter()
        .filter(|(program, _)| program == "reg.exe")
        .map(|(_, args)| args.join(" "))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(env_text.contains("SURREAL_USER=root"), "{env_text}");
    assert!(
        env_text.contains("XLARGE_PUBLIC_URL=https://xl.example.com"),
        "{env_text}"
    );
    assert!(
        env_text.contains("XLARGE_DB=ws://127.0.0.1:8000"),
        "{env_text}"
    );
}

#[test]
fn the_windows_firewall_stays_a_plan_until_yes() {
    let mut world = held_on("win-plan", b"server-1", OsKind::Windows);
    world.env.yes = false;
    native(&world)
        .perform("install", &world.env)
        .expect("install");
    let script =
        std::fs::read_to_string(world.places.install.join("firewall-plan.ps1")).expect("plan");
    assert!(script.contains("New-NetFirewallRule"));
    assert!(
        world
            .host
            .commands()
            .iter()
            .all(|(program, _)| program != "powershell.exe")
    );
}

#[test]
fn windows_trust_store_is_certutil() {
    let world = held_on("win-trust", b"server-1", OsKind::Windows);
    let cert = Path::new(r"C:\ProgramData\Yerly XL\caddy\root.crt");
    native(&world).trust_root(cert).expect("trust");
    assert!(world.host.ran(
        "certutil.exe",
        &[
            "-addstore",
            "Root",
            r"C:\ProgramData\Yerly XL\caddy\root.crt"
        ]
    ));
}

#[test]
fn windows_check_names_iis_and_offers_the_proxy() {
    let mut world = held_on("win-iis", b"server-1", OsKind::Windows);
    world.system.busy_ports = vec![80, 443];
    world.system.listeners = vec![(80, "w3wp.exe".into()), (443, "w3wp.exe".into())];
    let report = native(&world).perform("check", &world.env).expect("check");
    let checks = report["checks"].as_array().expect("checks");
    let ports = checks
        .iter()
        .find(|check| check["id"] == "ports")
        .expect("ports");
    let detail = ports["detail"].as_str().expect("detail");
    assert!(detail.contains("w3wp.exe"), "{detail}");
    assert!(detail.contains("8080/8443"), "{detail}");
    assert!(detail.contains("system.webServer"), "{detail}");
    assert_eq!(ports["level"], "fail");
    let manager = checks
        .iter()
        .find(|check| check["id"] == "service_manager")
        .expect("manager");
    assert_eq!(manager["detail"], "Service Control Manager");
}

#[test]
fn windows_uninstall_deletes_the_services_and_keeps_the_data() {
    let world = held_on("win-uninstall", b"server-1", OsKind::Windows);
    let runtime = native(&world);
    runtime.perform("install", &world.env).expect("install");
    std::fs::write(world.places.data.join("files").join("note.txt"), b"kept\n").expect("note");
    let removed = runtime.perform("uninstall", &world.env).expect("uninstall");
    assert_eq!(removed["data_kept"], true);
    assert!(world.host.ran("sc.exe", &["delete", "xlarge-database"]));
    assert!(!world.places.install.join("bin").exists());
    assert_eq!(
        std::fs::read(world.places.data.join("files").join("note.txt")).expect("kept"),
        b"kept\n"
    );
}

/// The data is as private as the secrets on Windows, and the service user's
/// elsewhere.
#[test]
fn the_private_folders_of_each_system() {
    let root = Path::new("root");
    let backups = root.join("backups");
    for places in [
        Places::under(root),
        Places::macos_under(root),
        Places::windows_under(root),
    ] {
        let made = setup::folders(&places, &backups);
        let private: Vec<_> = made
            .iter()
            .filter_map(|(folder, holds)| holds.map(|holds| (folder.clone(), holds)))
            .collect();
        let mut expected = vec![(places.install.join("secrets"), Holds::Secrets)];
        if places.kind == OsKind::Windows {
            expected.push((places.data.clone(), Holds::Data));
            for name in ["database", "files", "caddy"] {
                expected.push((places.data.join(name), Holds::Data));
            }
        }
        expected.push((backups.clone(), Holds::Backups));
        assert_eq!(private, expected, "{:?}", places.kind);
        // A parent is made, and taken, before what is in it.
        for (index, (folder, _)) in made.iter().enumerate() {
            let earlier = || made[..index].iter().map(|(folder, _)| folder);
            assert!(
                earlier().any(|other| other == folder)
                    || !earlier().any(|other| other.starts_with(folder)),
                "{} is made after what is in it",
                folder.display()
            );
        }
    }
}

/// What the commands since `start` let the services into before the database
/// was started, by the folder's name.
fn let_in_before_the_start(world: &Held, start: usize) -> Vec<String> {
    world.host.commands()[start..]
        .iter()
        .take_while(|(program, args)| !(program == "sc.exe" && args[0] == "start"))
        .filter(|(program, _)| program == "icacls.exe")
        .filter_map(|(_, args)| args[0].rsplit(['/', '\\']).next().map(str::to_string))
        .collect()
}

/// An installation made by the version before this one has its folders with
/// whatever rights their parents gave. It is installed over and updated, what
/// is in it stays, and the services are let in again before they start.
#[test]
fn an_installation_that_is_there_goes_on_and_its_services_keep_their_folders() {
    let mut world = held_on("win-goes-on", b"server-1", OsKind::Windows);
    let data = world.places.data.clone();
    for name in ["database", "files/tenants", "caddy", "logs"] {
        std::fs::create_dir_all(data.join(name)).expect("folder");
    }
    std::fs::create_dir_all(world.places.install.join("secrets")).expect("secrets");
    std::fs::create_dir_all(&world.env.backup_dir).expect("backups");
    std::fs::write(data.join("database/store"), "rows").expect("store");
    std::fs::write(data.join("files/note.txt"), "kept").expect("note");
    native(&world)
        .perform("install", &world.env)
        .expect("install");

    let start = world.host.commands().len();
    world.system.clock += Duration::from_secs(60);
    native(&world)
        .perform("update", &world.env)
        .expect("update");
    let folders = let_in_before_the_start(&world, start);
    for name in ["database", "files", "caddy", "secrets"] {
        assert!(
            folders.iter().any(|folder| folder == name),
            "{name}: {folders:?}"
        );
    }
    assert_eq!(
        std::fs::read(data.join("database/store")).expect("store"),
        b"rows"
    );
    assert_eq!(
        std::fs::read(data.join("files/note.txt")).expect("note"),
        b"kept"
    );
}

#[cfg(windows)]
mod on_windows {
    use super::*;
    use crate::private::tests::on_windows::{GUESTS, Services, give};

    /// `C:\ProgramData` lets every account make a folder. One of another
    /// account is named before anything is written, by every action.
    #[test]
    fn a_data_folder_of_another_account_stops_an_action_before_it_begins() {
        for (index, name) in ["", "database", "files", "caddy", "files/note.txt"]
            .into_iter()
            .enumerate()
        {
            let world = held_on(&format!("win-owner-{index}"), b"server-1", OsKind::Windows);
            native(&world)
                .perform("install", &world.env)
                .expect("install");
            let theirs = world.places.data.join(name);
            if name.ends_with(".txt") {
                std::fs::write(&theirs, "theirs").expect("file");
            }
            if !give(&theirs, GUESTS) {
                return;
            }
            let commands = world.host.commands().len();
            for action in ["install", "update", "restore", "backup", "rollback"] {
                let error = native(&world)
                    .perform(action, &world.env)
                    .expect_err("another account's");
                assert!(
                    matches!(&error, Error::Folder { path, code }
                        if *path == theirs && *code == "harbor.error.folder.owner"),
                    "{action} {name}: {error}"
                );
            }
            assert_eq!(world.host.commands().len(), commands, "nothing was run");
            assert!(!world.places.data.join("files/maintenance").exists());
            assert!(theirs.exists());
        }
    }

    /// The services have run: the store and the files are theirs.
    #[test]
    fn an_update_goes_on_when_the_services_own_their_files() {
        let _services = Services::made();
        let mut world = held_on("win-services", b"server-1", OsKind::Windows);
        native(&world)
            .perform("install", &world.env)
            .expect("install");
        for (folder, sid) in [
            (
                "database",
                "S-1-5-80-3000182573-897002514-1581508431-1549435883-1863203870",
            ),
            (
                "files",
                "S-1-5-80-1393885301-184337598-3279281169-2546831525-3359203616",
            ),
        ] {
            let written = world.places.data.join(folder).join("written");
            std::fs::write(&written, "rows").expect("file");
            if !give(&written, sid) {
                return;
            }
        }
        world.system.clock += Duration::from_secs(60);
        native(&world)
            .perform("update", &world.env)
            .expect("update");
        assert!(world.places.data.join("database/written").exists());
    }
}
