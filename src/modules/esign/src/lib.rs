//! esign: a workspace's signing keys, and a signature made two ways that is
//! never changed (spec 098).

pub mod actions;
pub mod approvals;
mod company;
pub mod events;
pub mod halves;
pub mod hooks;
mod keys;
pub mod matrix;
pub mod model;
pub mod published;
pub mod reports;
pub mod signing;

use xlarge_platform::error::Result;
use xlarge_platform::{db::Handle, schema};

/// This module's declaration, parsed from the file next to the code.
pub fn manifest() -> Result<xlarge_platform::manifest::ModuleManifest> {
    xlarge_platform::manifest::ModuleManifest::parse(include_str!("../module.toml"))
}

/// What this module adds to other modules' tables. Nothing.
pub const EXTENDS: &str = include_str!("../extends.surql");

/// The schema this module owns.
pub const SCHEMA: &str = include_str!("../schema.surql");

/// The screens: the signatures, one signature, and who may sign.
pub const SURFACES: &[(&str, &str)] = &[
    ("esign.list", include_str!("../surfaces/list.toml")),
    ("esign.one", include_str!("../surfaces/one.toml")),
    ("esign.rights", include_str!("../surfaces/rights.toml")),
];

pub const EN: &str = include_str!("../i18n/en.toml");
pub const TR: &str = include_str!("../i18n/tr.toml");
pub const DE: &str = include_str!("../i18n/de.toml");

/// One article, in the three languages the product speaks (spec 098).
pub const HELP: &[&str] = &[
    include_str!("../help/about.en.md"),
    include_str!("../help/about.tr.md"),
    include_str!("../help/about.de.md"),
];

pub fn dictionary(language: &str) -> &'static str {
    match language {
        "tr" => TR,
        "de" => DE,
        _ => EN,
    }
}

/// Nothing to seed. The key is generated when an administrator asks.
pub async fn seed(_handle: &Handle) -> Result<()> {
    Ok(())
}

/// Bring one tenant's database up to this module's schema version.
pub async fn migrate(handle: &Handle) -> Result<bool> {
    let manifest = manifest()?;
    // The company of a signature from before is its record's: the default fill
    // would send every one to `company:the`.
    let applied = schema::apply_leaving(
        handle,
        &manifest.key,
        manifest.schema_version,
        SCHEMA,
        &[("signature", "company")],
    )
    .await?;
    let give = company::give_old_signatures_a_company(handle);
    schema::backfill(handle, &manifest, 1, give).await?;
    Ok(applied)
}

/// Apply what this module adds to other modules' tables.
pub async fn extend(handle: &Handle) -> Result<bool> {
    let manifest = manifest()?;
    schema::apply_when_changed(handle, &format!("{}__extends", manifest.key), EXTENDS).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn both_audit_lookups_use_the_subject_index() -> Result<()> {
        use xlarge_platform::db::{Db, TenantId};
        let db = Db::in_memory().await?;
        let handle = db.tenant(&TenantId::parse("acme")?).await?;
        xlarge_platform::identity::migrate(&handle).await?;
        for query in [keys::GENERATED, signing::NEWER] {
            let plan: Option<String> = handle
                .conn()
                .query(format!("EXPLAIN {query}"))
                .bind(("id", "one"))
                .bind(("ids", vec!["one", "two"]))
                .bind(("algorithm", halves::TWO_WAYS))
                .await?
                .take(0)?;
            let plan = plan.expect("a plan");
            assert!(
                plan.contains("audit_subject") && !plan.contains("TableScan"),
                "{plan}"
            );
        }
        Ok(())
    }

    #[test]
    fn the_manifest_parses_and_names_its_permissions() {
        let manifest = manifest().expect("module.toml");
        assert_eq!(manifest.key, "esign");
        // The core's since spec 207 step 3.B: any vertical signs.
        assert_eq!(
            manifest.edition,
            xlarge_platform::manifest::Edition::Community
        );
        assert_eq!(
            manifest.extends.permissions,
            vec![
                "esign.read".to_string(),
                "esign.sign".to_string(),
                "esign.admin".to_string(),
                "esign.public".to_string(),
            ]
        );
        let defined: Vec<&str> = actions::definitions().iter().map(|d| d.name).collect();
        for promised in &manifest.extends.actions {
            assert!(
                defined.contains(&promised.as_str()),
                "{promised} is declared but not written"
            );
        }
        assert_eq!(defined.len(), manifest.extends.actions.len());
        let shipped: Vec<&str> = SURFACES.iter().map(|(name, _)| *name).collect();
        assert_eq!(shipped, manifest.extends.surfaces);
        assert!(
            xlarge_platform::permission::allows(
                xlarge_platform::identity::Role::Operator,
                "esign.sign"
            ),
            "signing is the person's own"
        );
        assert!(
            !xlarge_platform::permission::allows(
                xlarge_platform::identity::Role::Operator,
                "esign.admin"
            ),
            "the key is the owner's and the manager's"
        );
        assert!(xlarge_platform::permission::allows(
            xlarge_platform::identity::Role::Manager,
            "esign.admin"
        ));
    }

    #[test]
    fn the_screens_parse_and_the_help_names_them_in_three_languages() {
        for (name, source) in SURFACES {
            xlarge_catalog::surface::SurfaceDef::parse(source).expect(name);
        }
        let mut langs = Vec::new();
        for source in HELP {
            let article = xlarge_platform::help::parse(source).expect("help");
            assert_eq!(article.id, "esign.about");
            assert_eq!(article.module, "esign");
            assert_eq!(
                article.screens,
                vec![
                    "esign.list".to_string(),
                    "esign.rights".to_string(),
                    "esign.one".to_string(),
                ]
            );
            langs.push(article.lang);
        }
        assert_eq!(
            langs,
            vec!["en".to_string(), "tr".to_string(), "de".to_string()]
        );
    }
}
