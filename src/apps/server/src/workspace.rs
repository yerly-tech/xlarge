//! The owner sets the workspace up (spec 081): which of the build's modules it
//! has, what kind of business it is made as, and the bundles its owner
//! switches on together.
//!
//! The server's rather than the door's: what a module depends on, the kinds
//! and the bundles are this build's, and switching a module on sows what the
//! module sows, which only the build can ask of it. Which modules a workspace
//! may use stays where it was, in the platform's database
//! (`xlarge_platform::entitlement`); the owner writes it from a screen now,
//! where only the operator's command line could, and the server keeps what a
//! module depends on, as the command line always did.
//!
//! On the hosted service the owner switches only the free ones (spec 084):
//! the server is started with a list of them, and every other module is paid,
//! shown with a button that asks the team for it, and given and taken by the
//! operator. A server started with no list is a server of one's own, where
//! every community module is free, as before.
//!
//! A workspace with a plan (spec 145) is not switched module by module. The
//! plan names the apps, and the operator sets it from the company door. A
//! server with no plan row is unchanged.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle};
use xlarge_platform::entitlement;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::{self, Role};
use xlarge_platform::manifest::{Edition, ModuleManifest};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::seed;
use xlarge_platform::wire::read;
use xlarge_vertical_presets::Preset;

use crate::modules;

/// The owner and the managers read the screens: `workspace` is not one of the
/// words a permission treats as the workspace itself, so `admin` is exactly
/// those two, as the chain's `audit.admin` is.
const READ: &str = "workspace.admin";
/// Only the owner changes what the workspace has: a manager runs the business
/// and does not decide what it is.
const WRITE: &str = "tenant.admin";

/// What the chain notes a module switched by its owner as.
const NOTE: &str = "switched on by the owner";
/// And one a build brought to a workspace whose kind wanted it.
const ARRIVED: &str = "arrived with this build";

/// What a person's conversation asking the team for a paid module is about,
/// so asking twice adds nothing while the first waits for an answer.
fn asking_about(key: &str) -> String {
    format!("workspace.module:{key}")
}

/// Which modules this server gives a workspace for nothing (spec 084): those
/// on the list it was started with, or, with no list, every community module.
struct Free(Option<BTreeSet<String>>);

impl Free {
    async fn of(ctx: &Ctx) -> Result<Self> {
        Ok(Self(entitlement::free_in(&ctx.platform().await?).await?))
    }

    async fn on(db: &Db) -> Result<Self> {
        Ok(Self(entitlement::free(db).await?))
    }

    /// Whether the owner may switch this module on and off.
    fn gives(&self, manifest: &ModuleManifest) -> bool {
        manifest.edition == Edition::Community
            && self
                .0
                .as_ref()
                .is_none_or(|list| list.contains(&manifest.key))
    }

    /// Whether this module is the operator's to give on this server, and its
    /// owner's to ask for: off the list, where there is one.
    fn paid(&self, manifest: &ModuleManifest) -> bool {
        self.0.is_some() && !self.gives(manifest)
    }

    /// Of these, the ones this server gives for nothing.
    fn keep(&self, manifests: &[ModuleManifest], keys: Vec<String>) -> Vec<String> {
        keys.into_iter()
            .filter(|key| {
                manifests
                    .iter()
                    .find(|m| &m.key == key)
                    .is_some_and(|m| self.gives(m))
            })
            .collect()
    }
}

/// Read the free list a hosted server is started with (spec 084): module keys
/// apart by commas, empty or unset being none. Each must be a community module
/// of this build and everything it depends on must be on the list too, or a
/// free module could not be switched on without a paid one: said at the
/// terminal, before anything is served.
pub fn free_list(manifests: &[ModuleManifest], given: Option<&str>) -> Result<Option<Vec<String>>> {
    let Some(text) = given.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    let mut list: Vec<String> = Vec::new();
    for key in text.split(',').map(str::trim).filter(|key| !key.is_empty()) {
        if !list.iter().any(|known| known == key) {
            list.push(key.to_string());
        }
    }
    if list.is_empty() {
        return Ok(None);
    }
    for key in &list {
        let manifest = manifests
            .iter()
            .find(|m| &m.key == key && !entitlement::is_platform(&m.key))
            .ok_or_else(|| AppError::new("server.free_unknown").with("module", key))?;
        if manifest.edition != Edition::Community {
            return Err(AppError::new("server.free_not_community").with("module", key));
        }
        if let Some(missing) = manifest
            .depends_on
            .iter()
            .find(|needed| !list.contains(needed))
        {
            return Err(AppError::new("server.free_needs")
                .with("module", key)
                .with("needs", missing));
        }
    }
    Ok(Some(list))
}

/// Whether this server gives each workspace a plan (spec 145).
///
/// `on` does, and then `XLARGE_FREE_MODULES` is not set: the plan replaces
/// that list. Unset, empty or `off` is a server of one's own, and the free
/// list is what it was. Anything else is said at the terminal.
pub fn plans_or_free(plans: Option<&str>, free: Option<&str>) -> Result<bool> {
    let plans = plans.map(str::trim).filter(|text| !text.is_empty());
    let free_set = free.map(str::trim).is_some_and(|text| !text.is_empty());
    match plans {
        None | Some("off") => Ok(false),
        Some("on") if free_set => Err(AppError::new("server.plans_replace_the_free_list")),
        Some("on") => Ok(true),
        Some(other) => Err(AppError::new("server.bad_plans").with("given", other)),
    }
}

pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "workspace.order_menu",
        kind: "workspace_menu",
        id: "id",
    },
    SubjectDef {
        action: "workspace.reset_menu",
        kind: "workspace_menu",
        id: "id",
    },
    SubjectDef {
        action: "workspace.switch_on",
        kind: "workspace_module",
        id: "id",
    },
    SubjectDef {
        action: "workspace.switch_off",
        kind: "workspace_module",
        id: "id",
    },
    SubjectDef {
        action: "workspace.everything_on",
        kind: "workspace_module",
        id: "id",
    },
    SubjectDef {
        action: "workspace.apply",
        kind: "workspace_preset",
        id: "id",
    },
    SubjectDef {
        action: "workspace.ask_for",
        kind: "workspace_module",
        id: "id",
    },
    SubjectDef {
        action: "workspace.ask_quarter",
        kind: "workspace_billing",
        id: "id",
    },
    SubjectDef {
        action: "workspace.ask_to_buy",
        kind: "workspace_billing",
        id: "id",
    },
    SubjectDef {
        action: "workspace.ask_year",
        kind: "workspace_billing",
        id: "id",
    },
    SubjectDef {
        action: "workspace.buy",
        kind: "workspace_billing",
        id: "id",
    },
    SubjectDef {
        action: "workspace.receive_transfer",
        kind: "workspace_billing",
        id: "id",
    },
    SubjectDef {
        action: "workspace.give",
        kind: "workspace_module",
        id: "id",
    },
    SubjectDef {
        action: "workspace.take_back",
        kind: "workspace_module",
        id: "id",
    },
    SubjectDef {
        action: "workspace.set_plan",
        kind: "workspace_plan",
        id: "plan",
    },
    SubjectDef {
        action: "workspace.set_menu_mode",
        kind: "workspace_menu",
        id: "id",
    },
    SubjectDef {
        action: "workspace.set_billing",
        kind: "workspace_billing",
        id: "id",
    },
    SubjectDef {
        action: "workspace.switch_app",
        kind: "workspace_plan",
        id: "id",
    },
    SubjectDef {
        action: "workspace.keep_app",
        kind: "workspace_plan",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "workspace.modules",
            permission: READ,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Every module of this build, on, off or paid here, with what each needs; the kinds of business and the bundles",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { listed(&ctx).await }),
        },
        ActionDef {
            name: "workspace.subscription",
            permission: READ,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "What this workspace pays: its apps, the free one, the month and the cap",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { subscription(&ctx).await }),
        },
        ActionDef {
            name: "workspace.module",
            permission: READ,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One module: on or off here, what it needs, what needs it and what switching it on brings",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    one(&ctx, &asked.id).await
                })
            },
        },
        ActionDef {
            name: "workspace.switch_on",
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Switch a module on here, with everything it needs",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    switch_on(&ctx, &asked.id).await
                })
            },
        },
        ActionDef {
            name: "workspace.switch_off",
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Switch a module off here; its records stay, and come back with it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    switch_off(&ctx, &asked.id).await
                })
            },
        },
        ActionDef {
            name: "workspace.ask_for",
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Ask the team for a paid module here, in a conversation the team answers",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    ask_for(&ctx, &asked.id).await
                })
            },
        },
        ActionDef {
            name: "workspace.ask_to_buy",
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Ask the team to buy, in a conversation the team answers",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { ask_to_buy(&ctx).await }),
        },
        ActionDef {
            name: "workspace.give",
            // The console's, through the company door (spec 085): the machine
            // acting for one of its accounts. The owner holds the permission
            // too and is refused by `give`, which asks who is giving.
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The team gives a module the owner may not switch here (the company console only)",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Giving = read(input)?;
                    give(&ctx, asked).await
                })
            },
        },
        ActionDef {
            name: "workspace.take_back",
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The team takes back a module it gave here; its records stay (the company console only)",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    take_back(&ctx, &asked.id).await
                })
            },
        },
        ActionDef {
            name: "workspace.set_plan",
            // The console's, through the company door (spec 145). The owner
            // holds the permission too and is refused by `set_plan`.
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The team sets this workspace's plan and the one app the free plan keeps (the company console only)",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Setting = read(input)?;
                    set_plan(&ctx, asked).await
                })
            },
        },
        ActionDef {
            name: "workspace.set_billing",
            // The console's, through the company door (spec 146). The owner
            // holds the permission too and is refused by `set_billing`.
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The team sets what this workspace pays for (the company console only)",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: BillingAsked = read(input)?;
                    set_billing(&ctx, asked).await
                })
            },
        },
        ActionDef {
            name: "workspace.switch_app",
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Switch an app on during the trial, within the plan",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    switch_app(&ctx, &asked.id).await
                })
            },
        },
        ActionDef {
            name: "workspace.keep_app",
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Choose the one app the free plan keeps after the trial",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    keep_app(&ctx, &asked.id).await
                })
            },
        },
        ActionDef {
            name: "workspace.ask_quarter",
            permission: WRITE,
            kind: ActionKind::Write,
            // The three boxes and the button are the confirmation. A second
            // dialog would ask again after the owner had already agreed.
            confirm: false,
            script_safe: false,
            summary: "Ask for three months by bank transfer",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { ask_transfer(&ctx, "quarter", consents_from(input)?).await })
            },
        },
        ActionDef {
            name: "workspace.ask_year",
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Ask for a year by bank transfer",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { ask_transfer(&ctx, "year", consents_from(input)?).await })
            },
        },
        ActionDef {
            name: "workspace.buy",
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Pay a month by card through iyzico's form",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { pay_month(&ctx, consents_from(input)?).await })
            },
        },
        ActionDef {
            name: "workspace.receive_transfer",
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Mark a bank transfer received (the company console only)",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    receive_transfer(&ctx, &asked.id).await
                })
            },
        },
        ActionDef {
            name: "workspace.everything_on",
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Switch every free module of this build on here",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { everything_on(&ctx).await }),
        },
        ActionDef {
            name: "workspace.preset",
            permission: READ,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "A kind of business or a bundle: the modules it would add here, and those still to come",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    preset(&ctx, &asked.id).await
                })
            },
        },
        ActionDef {
            name: "workspace.menu",
            // The owner's alone, like the order it reads: a manager is shown
            // the menu itself, in the order the owner chose.
            permission: WRITE,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The menu's groups and the screens in them, in the order everybody here sees them",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { menu(&ctx).await }),
        },
        ActionDef {
            name: "workspace.order_menu",
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Keep the menu's order for everybody here, at the version read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Ordering = read(input)?;
                    order_menu(&ctx, asked).await
                })
            },
        },
        ActionDef {
            name: "workspace.reset_menu",
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put the menu back in the product's own order, at the version read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: At = read(input)?;
                    let kept =
                        xlarge_platform::menu::keep(ctx.handle(), &[], &[], asked.version).await?;
                    Ok(serde_json::json!({ "id": "menu", "version": kept.version }))
                })
            },
        },
        ActionDef {
            name: "workspace.apply",
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Add a kind of business's or a bundle's modules here; nothing is switched off",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    apply(&ctx, &asked.id).await
                })
            },
        },
        ActionDef {
            name: "workspace.set_menu_mode",
            // The owner's alone, on the Modules screen (spec 153). A manager
            // reads the screen and is drawn no line.
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set the menu anyone who has not chosen sees first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: MenuModeAsked = read(input)?;
                    set_menu_mode(&ctx, asked.mode).await
                })
            },
        },
    ]
}

/// The menu the owner sets for anyone who has not chosen (spec 153).
#[derive(Deserialize)]
struct MenuModeAsked {
    mode: xlarge_platform::simple::Mode,
}

/// Keep the workspace's default. The same word again changes nothing, so the
/// chain does not fill with it. A different word is the workspace's history,
/// the way a module switch is. A person's own tap is not this action.
async fn set_menu_mode(
    ctx: &Ctx,
    mode: xlarge_platform::simple::Mode,
) -> Result<serde_json::Value> {
    let current = xlarge_platform::simple::default_of(ctx.handle()).await?;
    let answer = serde_json::json!({ "id": "menu", "mode": mode.as_str() });
    if current == mode {
        return Ok(xlarge_platform::registry::unchanged(answer));
    }
    ctx.remember(&serde_json::json!({ "id": "menu", "mode": current.as_str() }));
    xlarge_platform::simple::set_default(ctx.handle(), mode).await?;
    Ok(answer)
}

#[derive(Deserialize)]
struct ById {
    id: String,
}

/// What the console sends to give a module (spec 085).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Giving {
    /// The module asked for.
    id: String,
    /// The last day it is on, in the workspace's timezone; none for good.
    #[serde(default)]
    until: Option<String>,
    /// The paid modules it needs, named, so they are given with it.
    #[serde(default)]
    also: Vec<String>,
    /// The conversation the owner asked in, to be answered.
    #[serde(default)]
    thread: Option<String>,
    /// What the console notes beside the grant.
    #[serde(default)]
    note: Option<String>,
}

/// The menu as the owner arranged it: the groups in order, each with its
/// screens in order (the `Arrange` component's items and their fields).
#[derive(Deserialize)]
struct Ordering {
    menu: Vec<Group>,
    version: i64,
}

#[derive(Deserialize)]
struct Group {
    kind: String,
    #[serde(default)]
    fields: Vec<Screen>,
}

#[derive(Deserialize)]
struct Screen {
    key: String,
}

#[derive(Deserialize)]
struct At {
    version: i64,
}

mod console;
mod kinds;
mod listing;
mod menu;
mod plans;
mod subscription;
mod switching;

use console::*;
pub(crate) use kinds::grant_modules;
use kinds::*;
use listing::*;
use plans::*;
use switching::*;

pub use console::kind_of;
pub use kinds::{FrontOffer, arrivals, bundles, front_offers, given, grant_kinds, kinds};
pub use listing::has_enterprise;
use menu::*;
pub use plans::{
    begin_on_free, begin_on_trial, has_a_plan, migrate_billing, plant_walk_billing, seed_prices,
};
pub(crate) use plans::{facts, trial_selection};
use subscription::*;
pub use switching::turn_on_asked;
pub(crate) use switching::{add_to_demo, owner_modules};

/// Whose managers a gated write asks (`registry::WriteCompanies`):
/// the workspace is every company's, its takeout and its group included.
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[],
        current: &[
            "workspace.ask_quarter",
            "workspace.ask_to_buy",
            "workspace.ask_year",
            "workspace.buy",
            "workspace.everything_on",
            "workspace.give",
            "workspace.group_agree",
            "workspace.group_ask",
            "workspace.group_end",
            "workspace.group_form",
            "workspace.group_leave",
            "workspace.group_withdraw",
            "workspace.order_menu",
            "workspace.reset_menu",
            "workspace.set_billing",
            "workspace.set_menu_mode",
            "workspace.set_plan",
            "workspace.takeout_ask",
        ],
    };

#[cfg(test)]
mod tests;
