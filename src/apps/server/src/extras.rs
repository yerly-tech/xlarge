//! Modules a build adds without naming them in the community workspace.
//!
//! The community binary installs none. `serve_with` installs whatever the
//! binary was given, before the module list is read (spec 097).

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;
use xlarge_platform::event::SubscriberDef;
use xlarge_platform::manifest::ModuleManifest;
use xlarge_platform::registry::{ActionDef, HookDef, PolicyGate, SubjectDef, WriteCompanies};

/// A future an extra module answers with. Named, so the trait stays object-safe.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// One enterprise module, as the community server asks for it.
///
/// Every method is what a community module already exposes as items in its
/// crate. An empty slice is this build with nothing added.
pub trait ExtraModule: Send + Sync + 'static {
    fn manifest(&self) -> Result<ModuleManifest>;
    fn schema(&self) -> &'static str;
    fn extends(&self) -> &'static str;
    fn surfaces(&self) -> &'static [(&'static str, &'static str)];
    fn help(&self) -> &'static [&'static str];
    fn dictionary(&self, language: &str) -> &'static str;
    fn actions(&self) -> Vec<ActionDef>;
    fn subjects(&self) -> &'static [SubjectDef];
    /// Whose managers its gated writes ask, beside its subjects.
    fn write_companies(&self) -> WriteCompanies {
        WriteCompanies {
            lookups: &[],
            records: &[],
            current: &[],
        }
    }
    fn hooks(&self) -> Vec<HookDef>;
    fn approvals(&self) -> Vec<xlarge_platform::approval::EffectDef>;
    fn events(&self) -> Vec<SubscriberDef>;
    fn migrate<'a>(&'a self, handle: &'a Handle) -> BoxFuture<'a, Result<bool>>;
    fn extend<'a>(&'a self, handle: &'a Handle) -> BoxFuture<'a, Result<bool>>;
    fn seed<'a>(&'a self, handle: &'a Handle) -> BoxFuture<'a, Result<()>>;
    /// Lines a printed report carries under its title, worked out for this
    /// sample and never stored (spec 097). Empty when the module has nothing
    /// to say, which is every extra until one does.
    fn report_marks<'a>(
        &'a self,
        ctx: &'a xlarge_platform::context::Ctx,
        sample: &'a str,
        language: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        let _ = (ctx, sample, language);
        Box::pin(async { Ok(Vec::new()) })
    }

    /// Read policies that hide only while a gate says so, by the policy's
    /// name. Empty when this module gates nothing. A policy with no gate
    /// still hides, so a gate that is off cannot uncover another module's
    /// fields (spec 099).
    fn policy_gates(&self) -> Vec<(&'static str, PolicyGate)> {
        Vec::new()
    }
}

static INSTALLED: OnceLock<Vec<&'static dyn ExtraModule>> = OnceLock::new();

/// Remember the extras for this process. A second call is ignored, as
/// `xlarge_door::install` ignores a second product.
pub fn install(extra: &'static [&'static dyn ExtraModule]) {
    let _ = INSTALLED.set(extra.to_vec());
}

/// The extras installed for this process. Empty until `install`, and empty
/// for good in the community binary.
pub fn all() -> &'static [&'static dyn ExtraModule] {
    INSTALLED.get().map(Vec::as_slice).unwrap_or(&[])
}

#[cfg(test)]
mod tests {
    /// No module, screen or article of the build is one of `keys`.
    fn holds_none_of(keys: &[&str], whose: &str) {
        let manifests = crate::modules::manifests().expect("the manifests");
        for manifest in &manifests {
            assert!(
                !keys.contains(&manifest.key.as_str()),
                "the community build holds {whose} module {}",
                manifest.key
            );
        }
        let theirs = |name: &str| keys.iter().any(|key| name.starts_with(&format!("{key}.")));
        for (name, _) in crate::modules::surfaces() {
            assert!(
                !theirs(name),
                "the community build ships {whose} screen {name}"
            );
        }
        for source in crate::modules::help() {
            let article = xlarge_platform::help::parse(source).expect("help");
            assert!(
                !keys.contains(&article.module.as_str()) && !theirs(&article.id),
                "a community article is {whose}: {}",
                article.id
            );
            for screen in &article.screens {
                assert!(
                    !theirs(screen),
                    "a community article names {whose} screen {screen}"
                );
            }
        }
    }

    /// The enterprise tier (spec 207, boundary map §1.4): the cross-vertical
    /// modules the hosted service grants that are not in the core yet. The
    /// laboratory's nine ISO modules are `xlarge-lims`'s, and refused below.
    /// `esign`, `procedures` and `stats` joined the core in step 3.B, `qms`
    /// and `recall` in step 3.C (amendment 1), and are community modules of
    /// this build. What is left is `einvoice`, `xlarge-cloud`'s contracted
    /// adapter, and `filing`, not built; the pinned module map
    /// (`src/platform/tests/module_map.rs`) holds the two here.
    #[test]
    fn this_build_holds_no_enterprise_key() {
        const TIER: [&str; 2] = ["einvoice", "filing"];
        let manifests = crate::modules::manifests().expect("the manifests");
        assert!(
            manifests
                .iter()
                .all(|manifest| manifest.edition != xlarge_platform::manifest::Edition::Enterprise),
            "a community build compiled an enterprise module"
        );
        holds_none_of(&TIER, "an enterprise");
        assert!(
            super::all().is_empty(),
            "the community build installed an extra module"
        );
    }

    /// Spec 207 step 2.5: the laboratory's modules and its kind left the
    /// community build for `xlarge-lims`, and with them the nine ISO 17025
    /// modules the boundary map (§1.4) gives the laboratory. No module of the
    /// build is one of them, no screen or article is theirs, and the build
    /// brings no kind of its own: a vertical's binary installs its kinds and
    /// modules itself.
    #[test]
    fn this_build_holds_no_laboratory_module_or_kind() {
        const LAB: [&str; 4] = ["lab_methods", "lab_samples", "lab_results", "lab_reports"];
        const ISO: [&str; 9] = [
            "accreditation",
            "coa",
            "eln",
            "qc",
            "readiness",
            "standards",
            "stability",
            "refstd",
            "impartiality",
        ];
        holds_none_of(&LAB, "a laboratory");
        holds_none_of(&ISO, "a laboratory");
        // Spec 162: a community build defines no readiness table. The catalog
        // may name the app; this binary does not ship it.
        assert!(
            crate::modules::schema_texts()
                .iter()
                .all(|text| !text.contains("readiness")),
            "a community build defines a readiness table"
        );
        let app = xlarge_catalog::apps::catalog()
            .apps
            .iter()
            .find(|app| app.key == "readiness")
            .expect("the catalog names the readiness app");
        assert_eq!(app.edition, "enterprise");
        assert_eq!(app.modules, vec!["readiness".to_string()]);
        assert!(
            crate::kinds::all().is_empty(),
            "the community build brings a kind of its own"
        );
        assert!(
            crate::workspace::kinds()
                .expect("the kinds")
                .iter()
                .all(|kind| kind.key != "laboratory"),
            "the community build offers the laboratory kind"
        );
    }
}
