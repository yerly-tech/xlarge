//! The owner's switch.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};

use super::{address_of, server};

/// The owner's switch, as their screen shows it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Setting {
    pub open: bool,
    pub level: String,
    pub by: Option<String>,
    pub at: Option<DateTime<Utc>>,
    pub version: i64,
}

impl Setting {
    fn closed() -> Self {
        Self {
            open: false,
            level: "masked".into(),
            by: None,
            at: None,
            version: 0,
        }
    }

    /// The level answers reach the agent at.
    pub fn level(&self) -> crate::agents::Level {
        if self.level == "full" {
            crate::agents::Level::Full
        } else {
            crate::agents::Level::Masked
        }
    }
}

/// The workspace's switch: closed and masked until its owner says otherwise.
pub async fn setting(handle: &Handle) -> Result<Setting> {
    let mut found = handle
        .conn()
        .query(
            "SELECT open, level, by, at, version
             FROM ONLY type::record('connector_setting', 'the')",
        )
        .await
        .map_err(AppError::from)?;
    let row: Option<Setting> = found.take(0).map_err(AppError::from)?;
    Ok(row.unwrap_or_else(Setting::closed))
}

/// Whether an agent may reach this workspace from outside now: the server
/// offers it and the owner opened it.
pub async fn is_open(handle: &Handle) -> Result<bool> {
    Ok(server().open && setting(handle).await?.open)
}

/// Open a workspace to connectors as the machine, for a laboratory the demo
/// makes (spec 036): the visitor did not open it, and the chain does not say
/// they did. Masked, as every workspace starts.
pub async fn open_for_the_demo(handle: &Handle) -> Result<()> {
    handle
        .guarded(
            "UPSERT type::record('connector_setting', 'the') SET
                 open = true, level = 'masked', by = 'system', at = time::now(),
                 version = (version ?? 0) + 1;",
        )
        .run()
        .await?;
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Switching {
    open: Option<bool>,
    level: Option<String>,
    version: i64,
}

/// The owner opens or closes the workspace to connectors, or says how much
/// they are shown. Closing it ends no connector: each is refused at its next
/// call while it is closed, and works again when it is opened.
pub(super) async fn switch(ctx: &Ctx, asked: Switching) -> Result<Setting> {
    let before = setting(ctx.handle()).await?;
    ctx.remember(&before);
    let open = asked.open.unwrap_or(before.open);
    let level = asked.level.unwrap_or_else(|| before.level.clone());
    if level != "masked" && level != "full" {
        return Err(AppError::new("agents.unknown_level")
            .with("level", level)
            .on_field("level"));
    }
    ctx.handle()
        .guarded(
            "LET $was = (SELECT VALUE version FROM ONLY type::record('connector_setting', 'the')) ?? 0;
             IF $version != $was {
                 THROW '{\"code\":\"agents.stale\",\"field\":\"version\"}'
             };
             UPSERT type::record('connector_setting', 'the') SET
                 open = $open, level = $level, by = $by, at = <datetime> $now,
                 version = $was + 1;",
        )
        .bind("version", asked.version)
        .bind("open", open)
        .bind("level", &level)
        .bind("by", ctx.actor())
        .bind("now", ctx.now())
        .run()
        .await?;
    setting(ctx.handle()).await
}

/// What the owner's screen shows: the switch, and the address to give an
/// agent when this server can say it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    pub setting: Setting,
    /// Whether this server offers connectors at all.
    pub offered: bool,
    pub address: Option<String>,
}

pub(super) async fn shown(ctx: &Ctx) -> Result<Shown> {
    Ok(Shown {
        setting: setting(ctx.handle()).await?,
        offered: server().open,
        address: address_of(ctx.tenant().as_str()),
    })
}
