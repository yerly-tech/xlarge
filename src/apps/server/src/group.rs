//! A group of workspaces on one server (spec 083): the owner's screens to
//! form one, ask a workspace in, agree, leave and end it, and the group's
//! figures for a period.
//!
//! The rows are the platform's (`xlarge_platform::group`). Every step is the
//! owner's of the workspace taking it, and is in that workspace's chain: the
//! head's owner asks, the member's owner agrees from inside it. The figures
//! are read from each member through `Ctx::in_a_member`, which opens another
//! workspace only for a member of one group whose owner, by the same address,
//! is the person asking; one member that is not theirs refuses the screen
//! whole. Nothing between members is eliminated yet, and the screen says so.

use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::{Value, json};
use xlarge_platform::clock::Period;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::group::{self, Group};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::read;

/// The owner of the workspace taking the step, as every switch of what the
/// workspace is (spec 081).
const OWNER: &str = "tenant.admin";

#[derive(Deserialize)]
struct Naming {
    name: String,
}

#[derive(Deserialize)]
struct Asking {
    workspace: String,
}

#[derive(Deserialize)]
struct ById {
    id: String,
}

fn write(
    name: &'static str,
    summary: &'static str,
    handler: xlarge_platform::registry::ActionHandler,
) -> ActionDef {
    ActionDef {
        name,
        permission: OWNER,
        kind: ActionKind::Write,
        confirm: true,
        script_safe: false,
        summary,
        personal: &[],
        handler,
    }
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "workspace.group",
            permission: OWNER,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The group this workspace is in, heads or was asked to join, and what its owner may do",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { screen(&ctx).await }),
        },
        ActionDef {
            name: "workspace.group_figures",
            permission: OWNER,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The group's revenue, gross margin, what customers owe and what stock is worth for a period, member by member and together, in the head's currency",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { figures(&ctx, &input).await }),
        },
        write(
            "workspace.group_form",
            "Make a group with this workspace at its head",
            |ctx, input| {
                Box::pin(async move {
                    let named: Naming = read(input)?;
                    let name = named.name.trim();
                    if name.is_empty() || name.chars().count() > 120 {
                        return Err(AppError::new("group.bad_name").on_field("name"));
                    }
                    let platform = ctx.platform().await?;
                    group::form(&platform, ctx.tenant().as_str(), name, ctx.now()).await?;
                    screen(&ctx).await
                })
            },
        ),
        write(
            "workspace.group_ask",
            "Ask another workspace on this server to join this workspace's group; its own owner agrees from inside it",
            |ctx, input| {
                Box::pin(async move {
                    let asked: Asking = read(input)?;
                    let key = asked.workspace.trim().to_lowercase().replace('-', "_");
                    let platform = ctx.platform().await?;
                    group::ask(&platform, ctx.tenant().as_str(), &key, ctx.now()).await?;
                    screen(&ctx).await
                })
            },
        ),
        write(
            "workspace.group_withdraw",
            "Take back an ask this workspace's group has not been answered",
            |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    let platform = ctx.platform().await?;
                    group::withdraw(&platform, ctx.tenant().as_str(), &asked.id).await?;
                    screen(&ctx).await
                })
            },
        ),
        write(
            "workspace.group_agree",
            "Agree to join the group that asked this workspace",
            |ctx, _input| {
                Box::pin(async move {
                    let platform = ctx.platform().await?;
                    group::agree(&platform, ctx.tenant().as_str(), ctx.now()).await?;
                    screen(&ctx).await
                })
            },
        ),
        write(
            "workspace.group_leave",
            "Leave this workspace's group, or turn its ask down",
            |ctx, _input| {
                Box::pin(async move {
                    let platform = ctx.platform().await?;
                    group::leave(&platform, ctx.tenant().as_str()).await?;
                    screen(&ctx).await
                })
            },
        ),
        write(
            "workspace.group_end",
            "End the group this workspace heads: every member and every ask with it",
            |ctx, _input| {
                Box::pin(async move {
                    let platform = ctx.platform().await?;
                    group::end(&platform, ctx.tenant().as_str()).await?;
                    screen(&ctx).await
                })
            },
        ),
    ]
}

/// What the group screen shows this workspace's owner, and what they may do.
async fn screen(ctx: &Ctx) -> Result<Value> {
    let platform = ctx.platform().await?;
    let here = ctx.tenant().as_str();
    let Some(found) = group::of(&platform, here).await? else {
        return Ok(json!({ "state": "none", "mayForm": true, "members": [] }));
    };
    let names = names(&platform, &found).await?;
    let named = |key: &str| names.get(key).cloned().unwrap_or_else(|| key.to_string());
    let head = found.head == here;
    let mine = found
        .members
        .iter()
        .find(|member| member.tenant == here)
        .map(|member| member.state.clone())
        .unwrap_or_default();
    let state = if head {
        "head"
    } else if mine == "asked" {
        "asked"
    } else {
        "member"
    };
    let members: Vec<Value> = found
        .members
        .iter()
        .map(|member| {
            json!({
                "id": member.tenant,
                "name": named(&member.tenant),
                "address": member.tenant.replace('_', "-"),
                "state": if member.tenant == found.head { "head" } else { member.state.as_str() },
                "askedAt": member.asked_at,
                "joinedAt": member.joined_at,
                "mayWithdraw": head && member.state == "asked",
            })
        })
        .collect();
    Ok(json!({
        "state": state,
        "name": found.name,
        "headName": named(&found.head),
        "members": if state == "asked" { Vec::new() } else { members },
        "isHead": head,
        "isAsked": state == "asked",
        "isMember": state == "member",
        "mayAsk": head,
    }))
}

/// The workspaces' own names, by key.
async fn names(
    platform: &xlarge_platform::db::Handle,
    found: &Group,
) -> Result<std::collections::HashMap<String, String>> {
    let keys: Vec<String> = found.members.iter().map(|m| m.tenant.clone()).collect();
    let mut response = platform
        .conn()
        .query("SELECT key, name FROM tenant WHERE key IN $keys")
        .bind(("keys", keys))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let rows: Vec<Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            Some((
                row.get("key")?.as_str()?.to_string(),
                row.get("name")?.as_str()?.to_string(),
            ))
        })
        .collect())
}

/// The group's figures for a period, read by the head's owner from every
/// member they own: revenue, gross margin and what customers owe at its end
/// from each member's books (spec 027), what its stock was worth at its end
/// (spec 079), each turned into the head's currency at the rate the head
/// holds for the period's last day, and the total of those that have one.
async fn figures(ctx: &Ctx, input: &Value) -> Result<Value> {
    let platform = ctx.platform().await?;
    let here = ctx.tenant().as_str();
    let found = group::of(&platform, here)
        .await?
        .filter(|found| found.head == here)
        .ok_or_else(|| AppError::forbidden("group.not_yours"))?;
    let period = Period::handed(input, "this_month", ctx.today().date)?;
    let currency = xlarge_module_currency::actions::base_of(ctx).await?;
    // Every figure below is in the head's currency, whatever the member's is.
    let places =
        xlarge_platform::money::base_places(ctx, xlarge_module_currency::published::places_of)
            .await?;
    let day = period.to.format("%Y-%m-%d").to_string();
    let names = names(&platform, &found).await?;
    let mut rows = Vec::new();
    let mut total = Sums::default();
    let mut unrated = 0;
    for member in found
        .members
        .iter()
        .filter(|member| member.state == "member")
    {
        let other;
        let read = if member.tenant == here {
            ctx
        } else {
            other = ctx.in_a_member(&member.tenant).await?;
            &other
        };
        let own = xlarge_module_currency::actions::base_of(read).await?;
        let sums = member_sums(read, &period).await?;
        let rate = if own == currency {
            Some(Decimal::ONE)
        } else {
            xlarge_module_currency::published::rate_on(ctx.handle(), &own, &day)
                .await?
                .map(|found| found.rate)
        };
        // Rounded once, here: the total is the sum of the figures shown.
        let converted = rate.map(|rate| sums.times(rate).at(places));
        match &converted {
            Some(converted) => total.add(converted),
            None => unrated += 1,
        }
        let shown = converted.unwrap_or_default();
        rows.push(json!({
            "id": member.tenant,
            "name": names.get(&member.tenant).cloned().unwrap_or_else(|| member.tenant.clone()),
            "currency": own,
            "rate": rate.map(|rate| rate.normalize().to_string()),
            "rated": rate.is_some(),
            "revenue": rate.map(|_| money(shown.revenue, places)),
            "margin": rate.map(|_| money(shown.margin, places)),
            "owed": rate.map(|_| money(shown.owed, places)),
            "stock": rate.map(|_| money(shown.stock, places)),
        }));
    }
    Ok(json!({
        "name": found.name,
        "currency": currency,
        "day": day,
        "members": rows,
        "total": {
            "currency": currency,
            "revenue": money(total.revenue, places),
            "margin": money(total.margin, places),
            "owed": money(total.owed, places),
            "stock": money(total.stock, places),
        },
        "unrated": unrated,
        "hasUnrated": unrated > 0,
    }))
}

/// One member's four figures, in its own currency. A member without the
/// books or without stock has nought for what it does not keep.
#[derive(Default, Clone, Copy)]
struct Sums {
    revenue: Decimal,
    margin: Decimal,
    owed: Decimal,
    stock: Decimal,
}

impl Sums {
    fn times(self, rate: Decimal) -> Self {
        Self {
            revenue: self.revenue * rate,
            margin: self.margin * rate,
            owed: self.owed * rate,
            stock: self.stock * rate,
        }
    }

    /// Each figure at `places`, half up.
    fn at(self, places: u32) -> Self {
        let round = |amount| xlarge_platform::money::Rounding::HalfUp.apply(amount, places);
        Self {
            revenue: round(self.revenue),
            margin: round(self.margin),
            owed: round(self.owed),
            stock: round(self.stock),
        }
    }

    fn add(&mut self, other: &Self) {
        self.revenue += other.revenue;
        self.margin += other.margin;
        self.owed += other.owed;
        self.stock += other.stock;
    }
}

async fn member_sums(ctx: &Ctx, period: &Period) -> Result<Sums> {
    let mut sums = Sums::default();
    if ctx.workspace_has("accounting") {
        let books = xlarge_module_accounting::profit::overview(ctx, period).await?;
        sums.revenue = decimal(&books["revenue"])?;
        sums.margin = decimal(&books["margin"])?;
        sums.owed = decimal(&books["owed"])?;
    }
    if ctx.workspace_has("stock") {
        let stock = xlarge_module_stock::worth::overview(
            ctx.handle(),
            period,
            ctx.today().date,
            ctx.timezone(),
        )
        .await?;
        sums.stock = decimal(&stock["value"])?;
    }
    Ok(sums)
}

/// An amount as a figure's JSON carries it: text, or a number. Anything else
/// is refused: a total that counted it as zero would look complete.
fn decimal(value: &Value) -> Result<Decimal> {
    match value {
        Value::String(text) => text
            .parse()
            .map_err(|_| AppError::new("group.unreadable_figure")),
        Value::Number(number) => number
            .to_string()
            .parse()
            .map_err(|_| AppError::new("group.unreadable_figure")),
        _ => Err(AppError::new("group.unreadable_figure")),
    }
}

/// An amount in the group's currency, at the places that currency has.
fn money(amount: Decimal, places: u32) -> String {
    xlarge_platform::money::Rounding::HalfUp
        .apply(amount, places)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two members at half a yen are shown as 1 and 1, and the total is 2.
    #[test]
    fn the_total_is_the_sum_of_the_figures_shown() {
        let half = Sums {
            stock: "0.5".parse().unwrap(),
            ..Sums::default()
        };
        let mut total = Sums::default();
        for _ in 0..2 {
            let shown = half.times(Decimal::ONE).at(0);
            assert_eq!(money(shown.stock, 0), "1");
            total.add(&shown);
        }
        assert_eq!(money(total.stock, 0), "2");
    }

    #[test]
    fn an_amount_is_read_as_text_or_as_a_number_and_rounded_at_its_places() {
        assert_eq!(
            decimal(&json!("12.345")).expect("text"),
            "12.345".parse::<Decimal>().unwrap()
        );
        assert_eq!(decimal(&json!(7)).expect("a number"), Decimal::from(7));
        for (places, shown) in [(0, "2"), (2, "2.01"), (3, "2.005")] {
            assert_eq!(money("2.005".parse().unwrap(), places), shown);
        }
    }

    #[test]
    fn an_unreadable_figure_is_refused_rather_than_counted_as_zero() {
        for value in [json!("not-a-sum"), json!(true), Value::Null] {
            let err = decimal(&value).expect_err("unreadable");
            assert_eq!(err.code, "group.unreadable_figure");
        }
    }
}
