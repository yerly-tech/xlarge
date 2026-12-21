//! The screen where a person signs a report (spec 159).
//!
//! A separate binary installs this module. The community server does not
//! depend on this crate, and this crate does not put a qualified signature
//! or a timestamp account into the community build.

mod actions;
mod fixture;
mod helper;
mod stamps;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use xlarge::extras::{BoxFuture, ExtraModule};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;
use xlarge_platform::event::SubscriberDef;
use xlarge_platform::manifest::ModuleManifest;
use xlarge_platform::registry::{HookDef, SubjectDef};
use xlarge_platform::schema;

/// The schema version the tests in this crate apply. `migrate` reads `module.toml`, the one source
/// at run time; `the_manifest_is_enterprise_and_the_help_parses` fails if the two numbers differ,
/// and `src/platform/tests/schema_versions.rs` hashes the schema beside it.
pub const SCHEMA_VERSION: u32 = 1;
const SCHEMA: &str = include_str!("../schema.surql");
const EXTENDS: &str = include_str!("../extends.surql");
const SURFACES: &[(&str, &str)] = &[
    ("qualified.sign", include_str!("../surfaces/sign.toml")),
    (
        "qualified.report_mark",
        include_str!("../surfaces/report-mark.toml"),
    ),
];
pub(crate) const EN: &str = include_str!("../i18n/en.toml");
pub(crate) const TR: &str = include_str!("../i18n/tr.toml");
pub(crate) const DE: &str = include_str!("../i18n/de.toml");
const HELP: &[&str] = &[
    include_str!("../help/sign.en.md"),
    include_str!("../help/sign.tr.md"),
    include_str!("../help/sign.de.md"),
];

/// The first timestamp provider's stand-in. Not that provider.
pub(crate) const TURKTRUST_PORT: u16 = 9471;
/// The second timestamp provider's stand-in. Not that provider.
pub(crate) const ETUGRA_PORT: u16 = 9472;

/// The qualified-signature module, installed only by `xlarge-sign`.
pub struct Qualified;

impl ExtraModule for Qualified {
    fn manifest(&self) -> Result<ModuleManifest> {
        ModuleManifest::parse(include_str!("../module.toml"))
    }

    fn schema(&self) -> &'static str {
        SCHEMA
    }

    fn extends(&self) -> &'static str {
        EXTENDS
    }

    fn surfaces(&self) -> &'static [(&'static str, &'static str)] {
        SURFACES
    }

    fn help(&self) -> &'static [&'static str] {
        HELP
    }

    fn dictionary(&self, language: &str) -> &'static str {
        match language {
            "tr" => TR,
            "de" => DE,
            _ => EN,
        }
    }

    fn actions(&self) -> Vec<xlarge_platform::registry::ActionDef> {
        actions::definitions()
    }

    fn subjects(&self) -> &'static [SubjectDef] {
        &[]
    }

    fn hooks(&self) -> Vec<HookDef> {
        Vec::new()
    }

    fn approvals(&self) -> Vec<xlarge_platform::approval::EffectDef> {
        Vec::new()
    }

    fn events(&self) -> Vec<SubscriberDef> {
        Vec::new()
    }

    fn migrate<'a>(&'a self, handle: &'a Handle) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async move {
            let manifest = self.manifest()?;
            schema::apply(handle, &manifest.key, manifest.schema_version, SCHEMA).await
        })
    }

    fn extend<'a>(&'a self, handle: &'a Handle) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async move {
            let manifest = self.manifest()?;
            schema::apply_when_changed(handle, &format!("{}__extends", manifest.key), EXTENDS).await
        })
    }

    fn seed<'a>(&'a self, _handle: &'a Handle) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn report_marks<'a>(
        &'a self,
        ctx: &'a Ctx,
        sample: &'a str,
        language: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(actions::marks(ctx, sample, language))
    }
}

static MODULE: Qualified = Qualified;
static LIST: [&'static dyn ExtraModule; 1] = [&MODULE];

/// The modules `serve_with` installs. One, this screen.
pub fn modules() -> &'static [&'static dyn ExtraModule] {
    &LIST
}

/// Start the signer stand-in and the two timestamp stand-ins, then return.
/// The server that follows does not receive the card's key.
pub fn boot() -> std::result::Result<(), String> {
    let minted = fixture::mint().map_err(|err| err.to_string())?;
    actions::remember(&minted);
    // Unset means the stand-ins answer and the laboratory account is present.
    // A process that never booted still has no account, below.
    set_stamps_silent(env_flag("XLARGE_SIGN_STAMPS", &["silent", "off"]));
    set_account_missing(env_flag("XLARGE_SIGN_ACCOUNT", &["missing", "off"]));
    let silent = stamps_flag();
    stamps::start_shared(TURKTRUST_PORT, Arc::clone(&silent))?;
    stamps::start_shared(ETUGRA_PORT, silent)?;
    helper::start(minted.cards)?;
    Ok(())
}

fn env_flag(name: &str, on: &[&str]) -> bool {
    std::env::var(name)
        .ok()
        .is_some_and(|value| on.contains(&value.as_str()))
}

fn stamps_flag() -> Arc<AtomicBool> {
    static FLAG: OnceLock<Arc<AtomicBool>> = OnceLock::new();
    Arc::clone(FLAG.get_or_init(|| Arc::new(AtomicBool::new(false))))
}

/// Both timestamp stand-ins read this on the next request.
pub(crate) fn set_stamps_silent(silent: bool) {
    stamps_flag().store(silent, Ordering::Relaxed);
}

/// No boot means no account, so this process never calls a real timestamp
/// server by accident. Boot with the variable unset records an account.
static ACCOUNT_MISSING: AtomicBool = AtomicBool::new(true);

pub(crate) fn set_account_missing(missing: bool) {
    ACCOUNT_MISSING.store(missing, Ordering::Relaxed);
}

pub(crate) fn account_missing() -> bool {
    ACCOUNT_MISSING.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use xlarge_platform::context::Ctx;
    use xlarge_platform::db::{Db, TenantId};
    use xlarge_platform::files::Store;
    use xlarge_platform::help;
    use xlarge_platform::identity::{self, NewUser, Role};
    use xlarge_platform::manifest::Edition;
    use xlarge_platform::registry::Registry;
    use xlarge_platform::tenant::{self, NewTenant};
    use xlarge_qualified::{
        Card, DocumentKind, FakeCard, FakeTimestamp, Presented, Request, Roots, Signer, SignerList,
        card_digest, check_signed_pdf, issue, still_the_file,
    };

    #[test]
    fn the_screen_says_the_same_sentences_as_the_qualified_crate() {
        for (ours, theirs) in [
            (EN, include_str!("../../../qualified/i18n/en.toml")),
            (TR, include_str!("../../../qualified/i18n/tr.toml")),
            (DE, include_str!("../../../qualified/i18n/de.toml")),
        ] {
            let ours: toml::Table = toml::from_str(ours).expect("our dictionary");
            let theirs: toml::Table = toml::from_str(theirs).expect("the qualified dictionary");
            for (key, sentence) in &theirs {
                assert_eq!(ours.get(key), Some(sentence), "{key}");
            }
        }
    }

    #[test]
    fn the_community_server_does_not_name_this_crate() {
        let text = include_str!("../../server/Cargo.toml");
        assert!(!text.contains("xlarge-qualified"));
        assert!(!text.contains("xlarge-sign"));
        assert!(!text.contains("xlarge_qualified"));
        assert!(!text.contains("xlarge_sign"));
    }

    #[test]
    fn the_schema_names_no_community_refusal() {
        assert!(
            !SCHEMA.contains("\"code\":\""),
            "a community scan would treat a written code as its own sentence"
        );
        for dictionary in [EN, TR, DE] {
            let table: toml::Table = toml::from_str(dictionary).expect("a dictionary");
            assert!(table.contains_key("qualified.stale"));
            assert!(table.contains_key("qualified.failed"));
        }
    }

    #[tokio::test]
    async fn a_skipped_version_is_refused_as_stale() {
        let db = xlarge_platform::db::Db::in_memory()
            .await
            .expect("a database");
        let tenant = xlarge_platform::db::TenantId::parse("acme").expect("a tenant id");
        let handle = db.tenant(&tenant).await.expect("a workspace");
        schema::apply(&handle, "qualified", SCHEMA_VERSION, SCHEMA)
            .await
            .expect("the schema applies");
        handle
            .conn()
            .query("CREATE qualified_signer SET person = 'Ada', national_id = '1', kind = 'report'")
            .await
            .expect("the create ran")
            .check()
            .expect("a signer");
        let err = handle
            .conn()
            .query("UPDATE qualified_signer SET version = 5")
            .await
            .expect("the update ran")
            .check()
            .expect_err("a skipped version is refused");
        let err = xlarge_platform::error::AppError::from(err);
        assert_eq!(err.code, "qualified.stale");
        assert_eq!(err.field.as_deref(), Some("version"));
    }

    #[test]
    fn the_manifest_is_enterprise_and_the_help_parses() {
        let manifest = ModuleManifest::parse(include_str!("../module.toml")).expect("module.toml");
        assert_eq!(
            manifest.schema_version, SCHEMA_VERSION,
            "module.toml and SCHEMA_VERSION agree"
        );
        assert_eq!(manifest.key, "qualified");
        assert_eq!(manifest.edition, Edition::Enterprise);
        assert!(manifest.extends.nav.is_empty());
        for article in HELP {
            let parsed = help::parse(article).expect("an article");
            assert_eq!(parsed.module, "qualified");
            assert!(
                parsed
                    .screens
                    .iter()
                    .any(|screen| screen == "qualified.sign")
            );
        }
        assert!(HELP[0].contains("The key stays on the card."));
    }

    #[test]
    fn a_report_page_takes_a_signature_made_on_the_card() {
        let minted = fixture::mint().expect("the fixture");
        let note = fixture::public_note(&minted);
        assert!(!note.contains("PRIVATE KEY"));
        assert!(!note.contains("a-card-pin"));
        let good = minted
            .cards
            .iter()
            .find(|card| card.code == "good")
            .expect("the good card");
        assert!(!note.contains(&hex::encode(&good.pkcs8)));
        let pdf = actions::page("DR-1").expect("a page");
        let revocation = fixture::stand_in(good.mode);
        let digest = card_digest(&pdf, 1_700_000_000, &good.cert, &revocation).expect("the digest");
        let card = FakeCard::from_pkcs8(&good.pkcs8).expect("the card");
        let signature = card.sign_digest(&digest).expect("the card signed");
        let presented = Presented::new(signature);
        let tsa_key =
            rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("a timestamp key");
        let tsa_cert = fixture::timestamp_certificate(&tsa_key)
            .expect("a timestamp certificate")
            .der()
            .to_vec();
        let timestamp =
            FakeTimestamp::with_key(tsa_key.serialized_der(), &tsa_cert).expect("a timestamp");
        let signers = SignerList::new(vec![Signer {
            person: "Walk signer".into(),
            national_id: fixture::NAMED.into(),
            kind: DocumentKind::Report,
        }]);
        let chain: &[&[u8]] = &[minted.root.as_slice()];
        let roots = Roots::treating(chain);
        let issued = issue(Request {
            pdf: &pdf,
            cert_der: &good.cert,
            chain,
            roots: &roots,
            signers: &signers,
            kind: DocumentKind::Report,
            at: 1_700_000_000,
            revocation: &revocation,
            card: &presented,
            timestamp: &timestamp,
        })
        .expect("issued");
        assert!(check_signed_pdf(&issued.pdf).is_ok());
        assert!(still_the_file(&issued.row, &issued.pdf));
        assert!(
            !issued
                .pdf
                .windows(good.pkcs8.len())
                .any(|window| window == good.pkcs8.as_slice()),
            "the signed file carries the private key"
        );
        let mut tampered = issued.pdf.clone();
        tampered[0] ^= 1;
        assert!(check_signed_pdf(&tampered).is_err());
        assert!(!still_the_file(&issued.row, &tampered));
    }

    /// A workspace with this module in it, and one person holding `role`.
    async fn signed_in_as(role: Role) -> xlarge_platform::error::Result<(Db, Ctx)> {
        let db = Db::in_memory().await?;
        tenant::create(
            &db,
            NewTenant {
                key: "acme".into(),
                name: "Acme".into(),
                timezone: None,
                base_currency: None,
                state: None,
            },
        )
        .await?;
        let handle = db.tenant(&TenantId::parse("acme")?).await?;
        identity::migrate(&handle).await?;
        xlarge_platform::entitlement::grant(
            &db,
            "acme",
            "qualified",
            Some("for a test".into()),
            None,
        )
        .await?;
        schema::apply(&handle, "qualified", SCHEMA_VERSION, SCHEMA).await?;
        // An owner has to exist before anybody else can.
        identity::create_user(
            &handle,
            NewUser {
                email: "owner@example.com".into(),
                name: "Owner".into(),
                role: Role::Owner,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
        let email = if role == Role::Owner {
            "owner@example.com".to_string()
        } else {
            let email = format!("{role}@example.com");
            identity::create_user(
                &handle,
                NewUser {
                    email: email.clone(),
                    name: format!("{role}"),
                    role,
                    password: Some("a long enough password".into()),
                },
            )
            .await?;
            email
        };
        let grant = identity::sign_in(&handle, &email, "a long enough password").await?;
        let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
        Ok((db, ctx))
    }

    fn registry() -> Registry {
        let mut registry = Registry::new();
        registry
            .add(actions::definitions())
            .expect("this module's actions");
        registry
    }

    fn a_signer() -> serde_json::Value {
        serde_json::json!({
            "person": "Ada Lovelace",
            "nationalId": "10000000146",
            "kind": "report",
        })
    }

    #[tokio::test]
    async fn naming_a_signer_is_the_laboratorys_act_and_not_the_persons_own() {
        for role in [Role::Staff, Role::Operator] {
            let (_db, ctx) = signed_in_as(role).await.expect("a workspace");
            let err = registry()
                .call(&ctx, "qualified.name", a_signer())
                .await
                .expect_err("a person may not name themselves");
            assert_eq!(err.code, "action.not_allowed", "{role}");
            assert_eq!(
                err.params.get("permission").map(String::as_str),
                Some("qualified.define"),
                "{role}"
            );
        }

        let (_db, owner) = signed_in_as(Role::Owner).await.expect("a workspace");
        registry()
            .call(&owner, "qualified.name", a_signer())
            .await
            .expect("the laboratory names its signers");
        let mut response = owner
            .handle()
            .conn()
            .query("SELECT person, national_id, kind FROM qualified_signer")
            .await
            .expect("the signer list");
        let rows: Vec<serde_json::Value> = response.take(0).expect("rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["person"], "Ada Lovelace");
    }

    #[tokio::test]
    async fn a_named_signer_still_finishes_their_own_signature() {
        // Naming the people is the laboratory's act; finishing is the named
        // person's own (spec 098 and spec 159), so the staff member keeps it.
        let (_db, staff) = signed_in_as(Role::Staff).await.expect("a workspace");
        registry()
            .authorize(&staff, "qualified.finish")
            .expect("a named signer may finish their own signature");
    }
}
