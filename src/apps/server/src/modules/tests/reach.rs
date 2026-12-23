#![cfg(test)]
//! What xlarge opens to a stranger, describes to a client, and sends.

use super::*;

/// `CONTRIBUTING.md` tells an arriving contributor how many rules the
/// contract has, and the number is the first promise they check. It went
/// stale within a day of being written — three rules were added the same
/// night — so it is counted rather than remembered.
/// The API document is committed, and a build whose actions differ from
/// it fails here until somebody regenerates it on purpose (`just api`).
///
/// An action renamed, a permission widened, a confirmation dropped: each is
/// a change to what every client and agent may rely on, and each used to be
/// visible only to somebody who thought to diff the served document. Now it
/// is a line in a review.
/// xlarge lets no guest in (spec 032): the one action in the build a pass
/// may call is the platform's ticket for a guest's stream, and nothing in
/// xlarge opens a pass. A stranger may call exactly two reads, both
/// esign's, since it joined the core (spec 207 step 3.B): the published key
/// and a signature's check, which `/verify/signature/<id>` answers with no
/// session (spec 098, decision 4; `verify.rs`). They show the signer's name
/// and nothing else about the person. Any other open action is refused here.
#[test]
fn nothing_of_xlarge_is_open_to_a_stranger_or_a_guest() {
    use std::path::Path;
    use xlarge_platform::permission::{is_for_a_guest, is_public};
    let registry = registry().expect("the registry");
    let open: Vec<&str> = registry
        .iter()
        .filter(|def| is_public(def.permission) || is_for_a_guest(def.permission))
        .map(|def| def.name)
        .collect();
    assert_eq!(
        open,
        ["esign.public_key", "esign.verify", "notify.guest_ticket"]
    );
    for def in registry.iter().filter(|def| is_public(def.permission)) {
        assert_eq!(
            def.kind,
            xlarge_platform::registry::ActionKind::Read,
            "{} is open to a stranger and writes",
            def.name
        );
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut opening = Vec::new();
    for folder in ["apps", "modules", "verticals", "enterprise"] {
        let mut stack = vec![root.join(folder)];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if path.is_dir() {
                    if !matches!(name, "target" | "node_modules" | "web") {
                        stack.push(path);
                    }
                } else if name.ends_with(".rs")
                    && std::fs::read_to_string(&path)
                        .is_ok_and(|text| text.contains(&["open_guest", "_pass("].concat()))
                {
                    opening.push(path.display().to_string());
                }
            }
        }
    }
    assert!(opening.is_empty(), "these open a guest's pass: {opening:?}");
}

#[test]
fn the_committed_api_description_matches_a_fresh_build() {
    use std::path::Path;
    let registry = crate::modules::registry_with_scripts(true).expect("the registry");
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/api/openapi.json");
    let fresh = serde_json::to_string_pretty(&registry.openapi()).expect("serialises") + "\n";
    if std::env::var_os("XLARGE_WRITE_API").is_some() {
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("docs/api");
        std::fs::write(&path, &fresh).expect("written");
        return;
    }
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        committed == fresh,
        "the actions this build serves differ from docs/api/openapi.json. If that is \
             intended, run `just api` and commit the file; the diff is the review"
    );
}

/// A download may carry the word. A send may not (spec 184): the dated
/// despatch package is still not in the repository.
fn sends_a_despatch_or_a_berat(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let named = lower.contains("despatch")
        || lower.contains("eirsaliye")
        || lower.contains("e_defter")
        || lower.contains("edefter")
        || lower.contains("berat");
    named && !lower.contains("download")
}

#[test]
fn a_download_is_not_a_send() {
    assert!(!sends_a_despatch_or_a_berat("edocument.download_despatch"));
    assert!(sends_a_despatch_or_a_berat("edocument.send_despatch"));
    assert!(sends_a_despatch_or_a_berat("edocument.send_eirsaliye"));
    assert!(sends_a_despatch_or_a_berat("accounting.berat"));
}

/// No action in this build sends an e-despatch or a berat (spec 163, spec 186).
/// e-Defter moved to enterprise filing. The dated packages are not in the
/// repository, so the screens say so and offer the PDF and the trial balance.
#[test]
fn this_build_does_not_send_a_despatch_or_a_berat() {
    let registry = super::registry().expect("the registry");
    let sending: Vec<String> = registry
        .names()
        .filter(|name| sends_a_despatch_or_a_berat(name))
        .map(|name| (*name).to_string())
        .collect();
    assert!(
        sending.is_empty(),
        "this build sends no despatch and no berat: {sending:?}"
    );
    let surfaces = super::surfaces();
    let delivery = surfaces
        .iter()
        .find(|(name, _)| *name == "stock.delivery")
        .expect("the note")
        .1;
    assert!(delivery.contains("stock.despatch_not_written"));
    assert!(delivery.contains("export:stock.delivery_sheet?shape=pdf"));
    let trial = surfaces
        .iter()
        .find(|(name, _)| *name == "accounting.trial_balance")
        .expect("the trial balance")
        .1;
    assert!(trial.contains("accounting.edefter_is_enterprise"));
    assert!(
        !trial.contains("type = \"Button\""),
        "the trial balance grows no send button"
    );
}
