//! What the workspace pays, and how the owner pays it.

use super::*;

/// What this workspace pays (spec 146), or one sentence when it is not billed.
/// Amounts are minor units written as a decimal by whole and remainder, so
/// the screen never multiplies by a float.
pub(super) async fn subscription(ctx: &Ctx) -> Result<serde_json::Value> {
    let platform = ctx.platform().await?;
    let tenant = ctx.tenant().as_str();
    let Some(billing) = xlarge_platform::prices::billing_of(&platform, tenant).await? else {
        return Ok(serde_json::json!({ "billed": false, "mayAsk": false }));
    };
    let today = ctx.today().to_string();
    let lists = xlarge_platform::prices::load_all(&platform).await?;
    let turned = xlarge_platform::prices::turned_on(&platform, tenant).await?;
    let quoted = xlarge_platform::prices::quote(
        &lists,
        &billing,
        &turned,
        &today,
        i64::from(xlarge_platform::plan::trial_days()),
        &covered_apps(),
    )?;
    let currency = xlarge_platform::prices::Currency::from_code(&quoted.currency)
        .ok_or_else(|| AppError::internal("price.not_written"))?;
    let quarter_net = quoted.prepaid(xlarge_platform::prices::QUARTER_TENTHS);
    let year_net = quoted.prepaid(xlarge_platform::prices::YEAR_TENTHS);
    let money = |minor: i64| show_money(minor, &quoted.currency);
    let list = quoted
        .version
        .and_then(|version| lists.iter().find(|list| list.version == version));
    let trial_days = i64::from(xlarge_platform::plan::trial_days());
    let lines: Vec<serde_json::Value> = quoted
        .lines
        .iter()
        .map(|line| {
            let catalog = list_price(list, currency, line.app.as_deref(), line.bundle.as_deref());
            let shown = if line.kind == "trial" {
                catalog
            } else {
                line.amount
            };
            let days = if line.kind == "trial" {
                trial_days_left(line.app.as_deref(), &turned, &today, trial_days)
            } else {
                String::new()
            };
            serde_json::json!({
                "name": line_name(line.app.as_deref(), line.bundle.as_deref()),
                "kind": line.kind,
                "price": show_money(shown, &quoted.currency),
                "days": days,
            })
        })
        .collect();
    Ok(serde_json::json!({
        "billed": true,
        "mayAsk": team_here(),
        "mayPay": may_pay(ctx),
        // iyzico's form asks for lira. A month quoted in another currency is
        // paid by transfer, which the screen says above its forms.
        "mayPayCard": may_pay(ctx) && by_card(&quoted),
        "currency": quoted.currency,
        "period": format!("workspace.period.{}", billing.period),
        "paidUntil": billing.paid_until,
        "monthly": money(quoted.monthly),
        "quarter": money(quarter_net),
        "year": money(year_net),
        "cap": money(quoted.cap),
        "vatPercent": xlarge_platform::pay::VAT_PERCENT.to_string(),
        "monthVat": money(xlarge_platform::pay::vat_on(quoted.monthly)),
        "monthTotal": money(xlarge_platform::pay::total_with_vat(quoted.monthly)),
        "quarterVat": money(xlarge_platform::pay::vat_on(quarter_net)),
        "quarterTotal": money(xlarge_platform::pay::total_with_vat(quarter_net)),
        "yearVat": money(xlarge_platform::pay::vat_on(year_net)),
        "yearTotal": money(xlarge_platform::pay::total_with_vat(year_net)),
        "lines": lines,
        "transfer": match xlarge_platform::pay::open_transfer(&platform, tenant).await? {
            Some(open) => transfer_view(&open, &quoted.currency),
            None => serde_json::Value::Null,
        },
    }))
}

fn may_pay(ctx: &Ctx) -> bool {
    ctx.principal().kind == "person" && ctx.principal().role == Role::Owner
}

/// Whether the card takes what was quoted: iyzico is asked in one currency.
fn by_card(quoted: &xlarge_platform::prices::Quote) -> bool {
    quoted
        .currency
        .eq_ignore_ascii_case(xlarge_platform::iyzico::CURRENCY)
}

/// What the subscription screen shows while a transfer waits: the reference,
/// the IBAN, the name on the account, the net, and the total with KDV.
fn transfer_view(asked: &xlarge_platform::pay::TransferAsked, currency: &str) -> serde_json::Value {
    let currency = asked.currency.as_deref().unwrap_or(currency);
    let net = asked.amount_kurus;
    serde_json::json!({
        "reference": asked.reference.clone(),
        "iban": asked.iban.clone(),
        "holder": asked.holder.clone(),
        "amount": show_money(net, currency),
        "vat": "pay.vat_excluded",
        "kdv": show_money(xlarge_platform::pay::vat_on(net), currency),
        "total": show_money(xlarge_platform::pay::total_with_vat(net), currency),
        "period": format!("workspace.period.{}", asked.period),
    })
}

fn covered_apps() -> BTreeMap<String, BTreeSet<String>> {
    let mut covered = BTreeMap::new();
    for name in xlarge_catalog::apps::declared_bundles() {
        if let Some(apps) = xlarge_catalog::apps::bundle_apps(name) {
            covered.insert((*name).to_string(), apps);
        }
    }
    covered
}

fn line_name(app: Option<&str>, bundle: Option<&str>) -> String {
    match app {
        Some(app) => format!("app.{app}.name"),
        None => format!("workspace.bundle.{}", bundle.unwrap_or_default()),
    }
}

fn list_price(
    list: Option<&xlarge_platform::prices::PriceList>,
    currency: xlarge_platform::prices::Currency,
    app: Option<&str>,
    bundle: Option<&str>,
) -> i64 {
    let Some(list) = list else {
        return 0;
    };
    list.lines
        .iter()
        .find(|row| match (app, bundle) {
            (Some(app), _) => row.app.as_deref() == Some(app),
            (_, Some(bundle)) => row.bundle.as_deref() == Some(bundle),
            _ => false,
        })
        .map(|row| row.amount(currency))
        .unwrap_or(0)
}

fn trial_days_left(
    app: Option<&str>,
    turned: &[xlarge_platform::prices::TurnedOn],
    today: &str,
    trial_days: i64,
) -> String {
    let Some(app) = app else {
        return String::new();
    };
    let Some(since) = turned
        .iter()
        .find(|row| row.app == app)
        .map(|row| &row.since)
    else {
        return String::new();
    };
    let Some(end) = xlarge_platform::plan::add_days(since, trial_days) else {
        return String::new();
    };
    xlarge_platform::plan::days_between(today, &end)
        .unwrap_or(0)
        .to_string()
}

/// `minor` units as `whole.frac currency`. The division is integer.
fn show_money(minor: i64, currency: &str) -> String {
    let negative = minor < 0;
    let minor = minor.unsigned_abs();
    format!(
        "{}{}.{:02} {}",
        if negative { "-" } else { "" },
        minor / 100,
        minor % 100,
        currency
    )
}

/// The owner asks the team to buy (spec 145 D, spec 146): one conversation
/// for this workspace, in every language, and a second ask adds nothing
/// while the first waits.
pub(super) async fn ask_to_buy(ctx: &Ctx) -> Result<serde_json::Value> {
    if !team_here() {
        return Err(AppError::not_found("helper.no_team"));
    }
    let about = "workspace.subscription";
    if let Some(waiting) = xlarge_platform::support::mine(ctx.handle(), ctx.actor())
        .await?
        .into_iter()
        .find(|thread| thread.state == "open" && thread.screen.as_deref() == Some(about))
    {
        return Ok(serde_json::json!({ "id": ctx.tenant().as_str(), "thread": waiting.id }));
    }
    let mut said = Vec::new();
    for language in ["tr", "en", "de"] {
        let words = modules::dictionary(language)?;
        let template = words["workspace.ask_buy_text"]
            .as_str()
            .unwrap_or("workspace.ask_buy_text");
        said.push(template.replace("{workspace}", ctx.tenant().as_str()));
    }
    let thread =
        xlarge_platform::support::write(ctx, &said.join("\n\n"), Some(about), None).await?;
    Ok(serde_json::json!({ "id": ctx.tenant().as_str(), "thread": thread }))
}

/// The three boxes, read from the form. A missing box is false. The payment
/// functions refuse that before they store an order.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PayAsked {
    #[serde(default)]
    pre_information: bool,
    #[serde(default)]
    distance_contract: bool,
    #[serde(default)]
    no_withdrawal: bool,
}

pub(super) fn consents_from(input: serde_json::Value) -> Result<xlarge_platform::pay::Consents> {
    let asked: PayAsked = read(input)?;
    Ok(xlarge_platform::pay::Consents {
        pre_information: asked.pre_information,
        distance_contract: asked.distance_contract,
        no_withdrawal: asked.no_withdrawal,
    })
}

/// The owner pays a month by card (spec 171). The form is iyzico's page.
pub(super) async fn pay_month(
    ctx: &Ctx,
    consents: xlarge_platform::pay::Consents,
) -> Result<serde_json::Value> {
    if ctx.principal().kind != "person" || ctx.principal().role != Role::Owner {
        return Err(AppError::forbidden("pay.owner_only"));
    }
    let platform = ctx.platform().await?;
    let tenant = ctx.tenant().as_str();
    let Some(billing) = xlarge_platform::prices::billing_of(&platform, tenant).await? else {
        return Err(AppError::new("pay.not_billed"));
    };
    let today = ctx.today().to_string();
    let quoted = xlarge_platform::prices::quote(
        &xlarge_platform::prices::load_all(&platform).await?,
        &billing,
        &xlarge_platform::prices::turned_on(&platform, tenant).await?,
        &today,
        i64::from(xlarge_platform::plan::trial_days()),
        &covered_apps(),
    )?;
    // Before anything is opened: the same number of lira is another amount.
    if !by_card(&quoted) {
        let prepaid = |tenths| show_money(quoted.prepaid(tenths), &quoted.currency);
        return Err(AppError::new("workspace.text.prepaid")
            .with("quarter", prepaid(xlarge_platform::prices::QUARTER_TENTHS))
            .with("year", prepaid(xlarge_platform::prices::YEAR_TENTHS)));
    }
    let public = std::env::var("XLARGE_PUBLIC_URL").ok();
    let base = public
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .unwrap_or("https://xl.yerly.app")
        .trim_end_matches('/');
    let callback = format!("{base}{}", xlarge_platform::pay::CALLBACK_PATH);
    let person = identity::get_by_id(ctx.handle(), ctx.actor()).await?;
    let started = xlarge_platform::pay::start_month(
        &platform,
        tenant,
        quoted.monthly,
        &callback,
        xlarge_platform::pay::buyer_from(
            ctx.actor(),
            &person.email,
            &person.name,
            billing.country.as_deref().unwrap_or(""),
        ),
        consents,
    )
    .await?;
    Ok(serde_json::json!({
        "secretLink": started.payment_page_url,
        "away": true,
    }))
}

/// The owner asks for a quarter or a year by transfer (spec 171).
pub(super) async fn ask_transfer(
    ctx: &Ctx,
    period: &str,
    consents: xlarge_platform::pay::Consents,
) -> Result<serde_json::Value> {
    if ctx.principal().kind != "person" || ctx.principal().role != Role::Owner {
        return Err(AppError::forbidden("pay.owner_only"));
    }
    let platform = ctx.platform().await?;
    let tenant = ctx.tenant().as_str();
    let Some(billing) = xlarge_platform::prices::billing_of(&platform, tenant).await? else {
        return Err(AppError::new("pay.not_billed"));
    };
    let today = ctx.today().to_string();
    let quoted = xlarge_platform::prices::quote(
        &xlarge_platform::prices::load_all(&platform).await?,
        &billing,
        &xlarge_platform::prices::turned_on(&platform, tenant).await?,
        &today,
        i64::from(xlarge_platform::plan::trial_days()),
        &covered_apps(),
    )?;
    let amount = xlarge_platform::pay::transfer_amount(&quoted, period)?;
    let asked = xlarge_platform::pay::ask_transfer(
        &platform,
        tenant,
        period,
        amount,
        &quoted.currency,
        &today,
        consents,
    )
    .await?;
    let mut body = transfer_view(&asked, &quoted.currency);
    body["id"] = serde_json::Value::String(asked.reference);
    body["expiresOn"] = serde_json::Value::String(asked.expires_on);
    Ok(body)
}

/// The console marks a transfer received (spec 171).
pub(super) async fn receive_transfer(ctx: &Ctx, reference: &str) -> Result<serde_json::Value> {
    if ctx.principal().kind != "console" {
        return Err(AppError::forbidden("pay.console_only"));
    }
    let platform = ctx.platform().await?;
    let today = ctx.today().to_string();
    let applied = xlarge_platform::pay::receive_transfer(
        &platform,
        ctx.tenant().as_str(),
        reference,
        ctx.actor(),
        &today,
    )
    .await?;
    if !applied.already {
        crate::pay::tell_the_buyer(ctx.handle()).await;
    }
    Ok(serde_json::json!({
        "id": applied.conversation_id,
        "paidUntil": applied.paid_until,
        "already": applied.already,
    }))
}
