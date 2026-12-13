//! customer_portal.
//!
//! Copied from `src/modules/_template` by `just module new customer_portal`. Everything
//! below is a working shape, not a placeholder: it compiles, it has one action,
//! one screen and tests that try to break its rules. Replace the parts that are
//! about customer_portal and keep the shape.

pub mod account;
pub mod actions;
pub mod approvals;
pub mod events;
pub mod hooks;
pub mod invoices;
pub mod model;
pub mod projects;
pub mod quotes;

use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity;
use xlarge_platform::manifest::ModuleManifest;
use xlarge_platform::{db::Handle, schema};

/// This module's declaration, parsed from the file next to the code.
pub fn manifest() -> Result<ModuleManifest> {
    ModuleManifest::parse(include_str!("../module.toml"))
}

/// What this module adds to other modules' tables. Applied after every module's
/// own schema, so the owner's `DEFINE TABLE OVERWRITE` has already run.
pub const EXTENDS: &str = include_str!("../extends.surql");

/// The schema this module owns.
pub const SCHEMA: &str = include_str!("../schema.surql");

/// The screens this module ships, as data.
pub const SURFACES: [(&str, &str); 7] = [
    // The customer's orders and addresses (spec 178, B14).
    (
        "customer_portal.account",
        include_str!("../surfaces/account.toml"),
    ),
    // The customer's issued invoices (spec 020).
    (
        "customer_portal.invoices",
        include_str!("../surfaces/invoices.toml"),
    ),
    // The customer's quotes and their decision (spec 018).
    (
        "customer_portal.quotes",
        include_str!("../surfaces/quotes.toml"),
    ),
    (
        "customer_portal.quote",
        include_str!("../surfaces/quote.toml"),
    ),
    (
        "customer_portal.links",
        include_str!("../surfaces/links.toml"),
    ),
    (
        "customer_portal.home",
        include_str!("../surfaces/home.toml"),
    ),
    (
        "customer_portal.report",
        include_str!("../surfaces/report.toml"),
    ),
];

/// Dictionaries, compiled in so a missing one is a build error.
pub const EN: &str = include_str!("../i18n/en.toml");
pub const TR: &str = include_str!("../i18n/tr.toml");
pub const DE: &str = include_str!("../i18n/de.toml");

/// How to do things in this module (spec 036): one article per file and
/// language in `help/`, read by YerlyBot's bubble.
pub const HELP: [&str; 3] = [
    include_str!("../help/links.de.md"),
    include_str!("../help/links.en.md"),
    include_str!("../help/links.tr.md"),
];

pub fn dictionary(language: &str) -> &'static str {
    match language {
        "tr" => TR,
        "de" => DE,
        _ => EN,
    }
}

/// What a workspace is given when it is granted this module, and what it is
/// given again at every boot. The server asks every module in the build for
/// both, so this is declared even when there is nothing to give — a reader
/// should not have to wonder whether one was forgotten.
///
/// **Two halves that look alike and are not, and this is the line a module
/// author gets wrong.**
///
/// *Starting data* goes inside `seed::once`, which runs its body once per
/// workspace ever. Write it as `actions::seed`, guard every row so that writing
/// it twice changes nothing, and list it in `module.toml` under `seeds`:
///
/// ```ignore
/// pub async fn seed(handle: &Handle) -> Result<Option<usize>> {
///     xlarge_platform::seed::once(handle, "customer_portal", || actions::seed(handle)).await
/// }
/// ```
///
/// *The work the module runs by itself* goes here, **outside** the once, so
/// that it is applied again every time this is called:
///
/// ```ignore
///     xlarge_platform::jobs::ensure(
///         handle,
///         xlarge_platform::jobs::NewJob {
///             key: "customer_portal.sweep".into(),
///             action: "customer_portal.sweep".into(),
///             input: None,
///             schedule: xlarge_platform::jobs::Schedule::Every,
///             every_seconds: Some(3600),
///             at_hour: None,
///             at_minute: None,
///         },
///         "UTC",
///     )
///     .await?;
/// ```
///
/// Put it outside and the interval you change tomorrow reaches the workspaces
/// that already run the job, the way a changed schema reaches their tables.
/// Put it inside and the build that first granted the module fixes its schedule
/// for good — which is what `equipment` did for a phase, invisibly, because
/// every development database is new.
/// `no_module_declares_a_job_inside_its_seed` is the check that says so now.
pub async fn seed(handle: &Handle) -> Result<Option<usize>> {
    let _ = handle;
    Ok(None)
}

/// Bring one tenant's database up to this module's schema version.
///
/// Version 6 gives a link a company. A row written before that has none, so
/// the pass after the schema assigns it from the issuing member: exactly one
/// company takes that company, and every other row takes `company:the`. An
/// open portal session is ended, because it was opened before a link named a
/// company and cannot be given the right scope.
///
/// Whether that is left to do is asked of the links at every start, not of
/// `applied`: the schema is recorded before the pass runs, so a pass that
/// failed was otherwise never run again.
pub async fn migrate(handle: &Handle) -> Result<bool> {
    let manifest = manifest()?;
    // A link's company is `give_old_links_a_company`'s to write, from who
    // issued it: the default fill would send every old link to `company:the`
    // and leave its sessions open.
    let applied = schema::apply_leaving(
        handle,
        &manifest.key,
        manifest.schema_version,
        SCHEMA,
        &[("portal_link", "company")],
    )
    .await?;
    give_old_links_a_company(handle).await?;
    Ok(applied)
}

/// The company each link written before version 6 belongs to, once every open
/// portal session is ended.
///
/// The sessions go first. A failure there or in the links then leaves a link
/// with no company, which is what the next start looks for, and it does both
/// again. With no such link nobody is signed out: a later version (7, the
/// sign-up's tables) ends no session.
async fn give_old_links_a_company(handle: &Handle) -> Result<()> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id,
                    IF issued_by = NONE THEN NONE ELSE record::id(issued_by) END AS issued_by
             FROM portal_link WHERE company = NONE",
        )
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    if rows.is_empty() {
        return Ok(());
    }
    identity::end_all_portal_sessions(handle).await?;
    for row in rows {
        let id = row["id"].as_str().unwrap_or_default().to_string();
        let company = match row["issued_by"].as_str().filter(|user| !user.is_empty()) {
            Some(user) => {
                let mine = identity::companies_of(handle, user).await?;
                if mine.len() == 1 {
                    mine[0].clone()
                } else {
                    identity::DEFAULT_COMPANY.to_string()
                }
            }
            None => identity::DEFAULT_COMPANY.to_string(),
        };
        handle
            .conn()
            .query(
                "UPDATE type::record('portal_link', $id)
                     SET company = type::record('company', $company)",
            )
            .bind(("id", id))
            .bind(("company", company))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }
    handle
        .conn()
        .query(
            "UPDATE portal_link SET company = type::record('company', 'the')
             WHERE company = NONE",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// Apply what this module adds to other modules' tables.
///
/// A second pass, after every module's own schema, so the owner's
/// `DEFINE TABLE OVERWRITE` has already run.
///
/// There is no version number here, and that is the fix for a real failure: it
/// used to be applied at `manifest.schema_version`, the module's own number, so
/// editing this file alone applied nothing to any workspace that already
/// existed — while the comment here said the opposite. What decides now is the
/// file itself: `apply_when_changed` keeps a hash of what it applied, so an
/// edited `extends.surql` ships, and an unedited one is skipped.
pub async fn extend(handle: &Handle) -> Result<bool> {
    let manifest = manifest()?;
    schema::apply_when_changed(handle, &format!("{}__extends", manifest.key), EXTENDS).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A decision's code is mailed in this module's words: looked up in the
    /// shell's dictionary, the code's own name went out instead (spec 076).
    #[test]
    fn a_decision_code_is_mailed_in_words() {
        for code in [
            "customer_portal.mail.code.subject",
            "customer_portal.mail.code.body",
        ] {
            let said = xlarge_platform::i18n::in_every_language_from(
                dictionary,
                code,
                &[("code", "482913"), ("minutes", "10")],
            );
            assert!(!said.contains("customer_portal."), "{said}");
            assert!(!said.contains("{code}"), "{said}");
        }
    }

    #[test]
    fn the_manifest_parses_and_matches_what_the_module_ships() {
        let manifest = manifest().expect("module.toml");
        assert_eq!(manifest.key, "customer_portal");

        let defined: Vec<&str> = actions::definitions().iter().map(|d| d.name).collect();
        for promised in &manifest.extends.actions {
            assert!(
                defined.contains(&promised.as_str()),
                "{promised} is declared but not written"
            );
        }
        assert_eq!(defined.len(), manifest.extends.actions.len());

        let shipped: Vec<&str> = SURFACES.iter().map(|(name, _)| *name).collect();
        for promised in &manifest.extends.surfaces {
            assert!(
                shipped.contains(&promised.as_str()),
                "{promised} is declared but not written"
            );
        }
        assert_eq!(shipped.len(), manifest.extends.surfaces.len());
    }

    /// The portal tables are schema version 9. The header says the same number
    /// the module declares. Version 8 is a sign-up mail once a day per address;
    /// version 9 changes comments only.
    #[test]
    fn the_schema_header_says_version_9() {
        let manifest = manifest().expect("module.toml");
        assert_eq!(manifest.schema_version, 9);
        let header = SCHEMA.lines().next().unwrap_or("");
        assert!(
            header.contains("schema version 9"),
            "schema header: {header}"
        );
        assert!(
            manifest
                .personal
                .iter()
                .any(|one| one.table == "portal_code"
                    && one.fields.iter().any(|field| field == "email")),
            "portal_code.email is not personal"
        );
    }

    /// The sign-up page points at the privacy page and writes no statute.
    #[test]
    fn the_sign_up_page_links_to_the_privacy_page_and_writes_no_statute() {
        for language in ["en", "tr", "de"] {
            let page = account::sign_up_page(language, None);
            assert!(page.contains("href=\"/privacy\""), "{language}: {page}");
            assert!(page.contains("name=\"accepted\""), "{language}");
            assert!(page.contains("type=\"checkbox\""), "{language}");
            let lower = page.to_lowercase();
            assert!(!page.contains("6698"), "{language}");
            assert!(!lower.contains("kvkk"), "{language}");
        }
    }
}
