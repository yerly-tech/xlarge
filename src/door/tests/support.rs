//! A module and a product for the door's own tests (spec 166). The module
//! follows the contract in the smallest way: one read, one job, one
//! subscriber, no dependencies.

use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;
use xlarge_platform::manifest::ModuleManifest;

/// A product of the test's own: one mounted module, one gate of its own.
pub struct Books {
    pub mount: xlarge_door::mount::Mount,
}

impl xlarge_door::Product for Books {
    fn registry(&self) -> Result<xlarge_platform::registry::Registry> {
        let mut registry = xlarge_platform::registry::Registry::new();
        registry.add(xlarge_platform::actions::definitions())?;
        self.mount.add_to(&mut registry)?;
        Ok(registry)
    }
    fn manifests(&self) -> Result<Vec<ModuleManifest>> {
        self.mount.manifests()
    }
    fn mount(&self) -> Option<&xlarge_door::mount::Mount> {
        Some(&self.mount)
    }
    fn bring_up<'a>(&'a self, handle: &'a Handle) -> xlarge_door::BoxFuture<'a, Result<usize>> {
        Box::pin(self.mount.migrate_all(handle))
    }
    fn surfaces(&self) -> Vec<(&'static str, &'static str)> {
        self.mount.surfaces()
    }
    fn surface(&self, name: &str) -> Result<&'static str> {
        self.mount
            .surfaces()
            .into_iter()
            .find(|(surface, _)| *surface == name)
            .map(|(_, text)| text)
            .ok_or_else(|| xlarge_platform::error::AppError::not_found("surface.unknown"))
    }
    fn dictionary(&self, _language: &str) -> Result<serde_json::Value> {
        Ok(serde_json::json!({}))
    }
    fn platform_nav(&self) -> &'static [xlarge_door::NavItem] {
        &[]
    }
    fn groups(&self) -> &'static [(&'static str, &'static str)] {
        &[("Muhasebe", "blue")]
    }
    fn is_door_action(&self, _name: &str) -> bool {
        false
    }
    fn door_action<'a>(
        &'a self,
        _db: &xlarge_platform::db::Db,
        _tenant: &'a str,
        name: &'a str,
        _input: serde_json::Value,
        _token: Option<&'a str>,
        _client: &'a str,
    ) -> xlarge_door::BoxFuture<'a, Result<serde_json::Value>> {
        Box::pin(async move {
            Err(xlarge_platform::error::AppError::not_found("action.unknown").with("action", name))
        })
    }
}

pub mod fake {
    use super::*;

    pub fn manifest() -> Result<ModuleManifest> {
        ModuleManifest::parse(
            r#"
key = "fake"
name = "Fake"
group = "system"
edition = "community"
schema_version = 1
depends_on = []
"#,
        )
    }
    pub mod actions {
        use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
        pub static SUBJECTS: &[SubjectDef] = &[];
        pub fn definitions() -> Vec<ActionDef> {
            vec![
                ActionDef {
                    name: "fake.read",
                    permission: "fake.read",
                    kind: ActionKind::Read,
                    confirm: false,
                    script_safe: true,
                    summary: "Read the fake",
                    personal: &[],
                    handler: |_, _| Box::pin(async { Ok(serde_json::json!({ "ok": true })) }),
                },
                ActionDef {
                    name: "fake.tick",
                    permission: "fake.write",
                    kind: ActionKind::Write,
                    confirm: false,
                    script_safe: true,
                    summary: "Run the fake's due job",
                    personal: &[],
                    handler: |ctx, _| {
                        Box::pin(async move {
                            ctx.handle().guarded("CREATE fake_job").run().await?;
                            Ok(serde_json::json!({ "ran": true }))
                        })
                    },
                },
            ]
        }
    }
    pub mod hooks {
        use xlarge_platform::registry::HookDef;
        pub fn definitions() -> Vec<HookDef> {
            Vec::new()
        }
    }
    pub mod events {
        use xlarge_platform::event::SubscriberDef;
        pub fn definitions() -> Vec<SubscriberDef> {
            vec![SubscriberDef {
                name: "fake.listens",
                event: "fake.happened",
                summary: "Remember that the fake happened",
                handler: |ctx, _| {
                    Box::pin(async move {
                        ctx.handle().guarded("CREATE fake_seen").run().await?;
                        Ok(())
                    })
                },
            }]
        }
    }
    pub mod approvals {
        use xlarge_platform::approval::EffectDef;
        pub fn definitions() -> Vec<EffectDef> {
            Vec::new()
        }
    }
    pub const SCHEMA: &str = "";
    pub const EXTENDS: &str = "";
    pub static SURFACES: [(&str, &str); 0] = [];
    pub static HELP: [&str; 0] = [];
    pub fn dictionary(_: &str) -> &'static str {
        ""
    }
    pub async fn migrate(_: &Handle) -> Result<bool> {
        Ok(false)
    }
    pub async fn extend(_: &Handle) -> Result<bool> {
        Ok(false)
    }
    /// The module's work: a job due on the next pass.
    pub async fn seed(handle: &Handle) -> Result<Option<usize>> {
        xlarge_platform::jobs::ensure(
            handle,
            xlarge_platform::jobs::NewJob {
                key: "fake.tick".into(),
                action: "fake.tick".into(),
                input: None,
                schedule: xlarge_platform::jobs::Schedule::Every,
                every_seconds: Some(0),
                at_hour: None,
                at_minute: None,
            },
            "UTC",
        )
        .await?;
        Ok(None)
    }
}
