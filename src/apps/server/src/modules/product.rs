//! This build, as the door sees it (ADR 0031).

use xlarge_platform::error::Result;
use xlarge_platform::manifest::ModuleManifest;
use xlarge_platform::registry::Registry;

use super::{
    dictionary, dictionary_for, filled, help, manifests, migrate_all, module_schemas, personal,
    registry, schema_texts, screens_sharing, surface, surfaces,
};

/// Where a test build's workspaces are reached, `https://<key>.lab.example`:
/// the address a single sign-on provider sends the browser back to in the
/// tests, which set no public address (spec 074).
#[cfg(test)]
fn address_in_a_test(tenant: &xlarge_platform::db::TenantId) -> Option<String> {
    Some(format!(
        "https://{}.lab.example",
        tenant.as_str().replace('_', "-")
    ))
}

#[cfg(not(test))]
fn address_in_a_test(_tenant: &xlarge_platform::db::TenantId) -> Option<String> {
    None
}

/// This build, as the door sees it (ADR 0031): the module list the macro
/// above compiled in, the platform's own menu entries and groups, and the
/// sign-in actions `auth.rs` answers before there is a session.
pub struct XlargeProduct;

impl xlarge_door::Product for XlargeProduct {
    fn schema_texts(&self) -> Vec<&'static str> {
        schema_texts()
    }

    fn module_schemas(&self) -> Result<Vec<(String, u32, &'static str)>> {
        module_schemas()
    }

    fn bring_up<'a>(
        &'a self,
        handle: &'a xlarge_platform::db::Handle,
    ) -> xlarge_door::BoxFuture<'a, Result<usize>> {
        Box::pin(migrate_all(handle))
    }

    fn grant_restored<'a>(
        &'a self,
        db: &'a xlarge_platform::db::Db,
        handle: &'a xlarge_platform::db::Handle,
        tenant: &'a str,
        switched_on: Option<&'a [String]>,
        switched_off: &'a [String],
    ) -> xlarge_door::BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(crate::workspace::grant_modules(
            db,
            handle,
            tenant,
            None,
            switched_on,
            switched_off,
        ))
    }

    fn personal(&self) -> Result<&'static xlarge_platform::erasure::Catalog> {
        personal()
    }

    fn registry(&self) -> Result<Registry> {
        registry()
    }
    fn manifests(&self) -> Result<Vec<ModuleManifest>> {
        manifests()
    }
    fn surfaces(&self) -> Vec<(&'static str, &'static str)> {
        surfaces()
    }
    fn surface(&self, name: &str) -> Result<&'static str> {
        surface(name)
    }
    fn dictionary(&self, language: &str) -> Result<serde_json::Value> {
        dictionary(language)
    }
    fn dictionary_for(&self, language: &str, screen: Option<&str>) -> Result<serde_json::Value> {
        dictionary_for(language, screen)
    }
    fn screens_sharing(&self, screen: &str) -> Vec<&'static str> {
        screens_sharing(screen)
    }
    fn help(&self) -> Vec<&'static str> {
        help()
    }
    /// The server's sealing key, which keeps a model provider's key too: a
    /// person may turn the second step on for themselves, and an owner may
    /// require it, on a server that has one (spec 035).
    fn sealing_key(&self) -> Option<&xlarge_platform::second_step::Key> {
        xlarge_platform::agents::settings().sealing.as_deref()
    }
    fn report_marks<'a>(
        &'a self,
        ctx: &'a xlarge_platform::context::Ctx,
        sample: &'a str,
        language: &'a str,
    ) -> xlarge_door::BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(async move {
            let mut lines = match xlarge_platform::report_provider::provider() {
                Some(reports) => reports.marks(ctx.handle(), sample).await?,
                None => Vec::new(),
            };
            for extra in crate::extras::all() {
                lines.extend(extra.report_marks(ctx, sample, language).await?);
            }
            Ok(lines)
        })
    }
    fn filled(
        &self,
        def: xlarge_catalog::SurfaceDef,
        ctx: Option<&xlarge_platform::context::Ctx>,
    ) -> Result<xlarge_catalog::SurfaceDef> {
        let def = filled(def, ctx)?;
        Ok(if crate::uploads::open() {
            def
        } else {
            crate::uploads::without_uploads(def)
        })
    }
    fn platform_nav(&self) -> &'static [xlarge_door::NavItem] {
        // The connector's screens only where the server offers connectors
        // (spec 036), and the owner's takeout only where it offers that (spec
        // 082): said at boot, before anybody asks for a menu.
        static SHOWN: std::sync::OnceLock<Vec<xlarge_door::NavItem>> = std::sync::OnceLock::new();
        SHOWN.get_or_init(|| {
            let offered = xlarge_platform::connector::server().open;
            let takeouts = crate::takeout::offered();
            let scripts = xlarge_scripts::offered();
            crate::shell::PLATFORM_NAV
                .iter()
                .filter(|(surface, ..)| offered || !surface.starts_with("agents.connector"))
                .filter(|(surface, ..)| takeouts || *surface != "workspace.takeouts")
                .filter(|(surface, ..)| scripts || !surface.starts_with("scripts."))
                .copied()
                .collect()
        })
    }
    fn groups(&self) -> &'static [(&'static str, &'static str)] {
        &crate::shell::GROUPS
    }
    fn is_door_action(&self, name: &str) -> bool {
        crate::auth::is_public(name)
    }
    /// The workspace's own address, as a letter names it (spec 074).
    fn single_sign_on_returns_to(&self, tenant: &xlarge_platform::db::TenantId) -> Option<String> {
        xlarge_platform::mail::address_of(tenant).or_else(|| address_in_a_test(tenant))
    }
    /// The name on the workspace's single sign-on button, where a sign-in
    /// with it could finish (spec 074).
    fn at_the_door<'a>(
        &'a self,
        db: &'a xlarge_platform::db::Db,
        tenant: &'a xlarge_platform::db::TenantId,
    ) -> xlarge_door::BoxFuture<'a, Result<serde_json::Map<String, serde_json::Value>>> {
        Box::pin(async move {
            let handle = xlarge_platform::context::door(db, tenant.as_str()).await?;
            let mut given = serde_json::Map::new();
            if let Some(name) = xlarge_platform::sso::offered(&handle, tenant).await? {
                given.insert("singleSignOn".into(), serde_json::json!({ "name": name }));
            }
            Ok(given)
        })
    }
    /// A file is what its first bytes say, among the kinds a workspace keeps:
    /// PDF, Office, a picture or text — never a page or an SVG (spec 021).
    fn attach_rule<'a>(
        &'a self,
        ctx: &'a xlarge_platform::context::Ctx,
        arrived: xlarge_door::Arrived<'a>,
    ) -> xlarge_door::BoxFuture<'a, Result<xlarge_door::Recorded>> {
        let _ = ctx;
        Box::pin(async move {
            Ok(xlarge_door::Recorded {
                content_type: crate::uploads::rule(&arrived, crate::uploads::open())?,
                about: arrived.about.map(str::to_string),
            })
        })
    }
    fn largest_upload(&self) -> usize {
        crate::uploads::largest()
    }
    fn largest_media(&self) -> usize {
        crate::uploads::largest_media()
    }
    fn plays_in_place(&self, content_type: &str) -> bool {
        matches!(content_type, "application/pdf" | "video/mp4" | "video/webm")
    }
    fn is_media_upload(&self, content_type: &str) -> bool {
        matches!(content_type, "video/mp4" | "video/webm")
    }
    fn door_action<'a>(
        &'a self,
        db: &'a xlarge_platform::db::Db,
        tenant: &'a str,
        name: &'a str,
        input: serde_json::Value,
        token: Option<&'a str>,
        client: &'a str,
    ) -> xlarge_door::BoxFuture<'a, Result<serde_json::Value>> {
        Box::pin(crate::auth::call(db, tenant, name, input, token, client))
    }
}
