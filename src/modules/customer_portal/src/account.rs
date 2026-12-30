//! The customer's own account in the portal (spec 178, B14): their orders,
//! with whether the goods have left, and their addresses. Signing up on the
//! site is the same door. The form's box links to the workspace's privacy
//! page. The words on that page are not written here.

use serde::{Deserialize, Serialize};
use xlarge_module_partners::published::{NewPlace, Partner, PartnerEdit};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Listing;
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::tidy;

use crate::actions;
use crate::model::Issued;

/// One order as the portal lists it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PortalOrder {
    pub id: String,
    pub code: String,
    pub state: String,
    pub confirmed_on: Option<String>,
    /// `none`, `partial` or `shipped`.
    pub delivery_status: String,
    /// The carrier's tracking codes, joined. Empty when there are none.
    pub tracking: String,
}

/// One address under the customer.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PortalAddress {
    /// A choice carries the version that was on screen when it was picked.
    pub selection: String,
    pub id: String,
    pub name: String,
    /// `contact`, `invoice` or `delivery`.
    pub place: String,
    pub street: Option<String>,
    pub city: Option<String>,
    pub zip: Option<String>,
    pub country: Option<String>,
    pub preferred: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewAddress {
    pub place: String,
    pub name: String,
    #[serde(default)]
    pub street: Option<String>,
    #[serde(default)]
    pub city: Option<String>,
    #[serde(default)]
    pub zip: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddressChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub street: Option<String>,
    #[serde(default)]
    pub city: Option<String>,
    #[serde(default)]
    pub zip: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreferAddress {
    pub id: String,
}

fn customer(ctx: &Ctx) -> Result<String> {
    ctx.principal()
        .portal
        .clone()
        .ok_or_else(|| AppError::forbidden("portal.only_for_a_customer"))
}

fn shown(place: Partner) -> PortalAddress {
    PortalAddress {
        selection: format!("{}:{}", place.id, place.version),
        id: place.id,
        name: place.name,
        place: place.relation,
        street: place.street,
        city: place.city,
        zip: place.zip,
        country: place.country,
        preferred: place.preferred,
        version: place.version,
    }
}

async fn own_place(ctx: &Ctx, id: &str) -> Result<String> {
    let customer = customer(ctx)?;
    let parent = xlarge_module_partners::published::parent_of(ctx.handle(), id).await?;
    if parent.as_deref() != Some(customer.as_str()) {
        return Err(AppError::new("customer_portal.not_your_address").on_field("id"));
    }
    Ok(customer)
}

/// The customer's orders that have left draft, with whether the goods have
/// left. Another customer's orders are not in the list.
pub async fn orders(ctx: &Ctx) -> Result<Listing<PortalOrder>> {
    let partner = customer(ctx)?;
    let found = xlarge_module_sales::published::orders_for_customer(ctx.handle(), &partner).await?;
    let mut rows = Vec::with_capacity(found.len());
    for order in found {
        let shipment = xlarge_module_stock::published::shipment_of(ctx.handle(), &order.id).await?;
        rows.push(PortalOrder {
            id: order.id,
            code: order.code,
            state: order.state,
            confirmed_on: order.confirmed_on,
            delivery_status: shipment.status,
            tracking: shipment.tracking.join(", "),
        });
    }
    Ok(Listing {
        rows,
        next_cursor: None,
    })
}

/// The customer's addresses. A contact is listed with them: it is a row
/// under the same company.
pub async fn addresses(ctx: &Ctx) -> Result<Listing<PortalAddress>> {
    let partner = customer(ctx)?;
    let found = xlarge_module_partners::published::places_of(ctx.handle(), &partner).await?;
    Ok(Listing {
        rows: found.into_iter().map(shown).collect(),
        next_cursor: None,
    })
}

pub async fn add_address(ctx: &Ctx, input: NewAddress) -> Result<PortalAddress> {
    let partner = customer(ctx)?;
    let made = xlarge_module_partners::published::add_place(
        ctx.handle(),
        &partner,
        NewPlace {
            parent: String::new(),
            place: input.place,
            name: input.name,
            street: input.street,
            city: input.city,
            zip: input.zip,
            country: input.country,
            ..NewPlace::default()
        },
    )
    .await?;
    Ok(shown(made))
}

fn address_change(mut input: serde_json::Value) -> Result<AddressChange> {
    // Direct callers already send both fields. Never reread a newer version
    // in place of the one the customer selected.
    if input.get("id").is_none()
        && input.get("version").is_none()
        && let Some(choice) = input.get("address").and_then(|v| v.as_str())
        && let Some((id, version)) = choice.rsplit_once(':')
        && let Ok(version) = version.parse::<i64>()
    {
        input["id"] = id.to_owned().into();
        input["version"] = version.into();
    }
    xlarge_platform::wire::read(input)
}

pub async fn edit_address(ctx: &Ctx, input: AddressChange) -> Result<PortalAddress> {
    let partner = own_place(ctx, &input.id).await?;
    let saved = xlarge_module_partners::published::edit_place(
        ctx.handle(),
        &partner,
        &input.id,
        PartnerEdit {
            version: input.version,
            name: input.name,
            street: input.street.map(Some),
            city: input.city.map(Some),
            zip: input.zip.map(Some),
            country: input.country.map(Some),
            ..PartnerEdit::default()
        },
    )
    .await?;
    Ok(shown(saved))
}

pub async fn prefer_address(ctx: &Ctx, input: PreferAddress) -> Result<PortalAddress> {
    let partner = own_place(ctx, &input.id).await?;
    let saved =
        xlarge_module_partners::published::prefer_place(ctx.handle(), &partner, &input.id).await?;
    Ok(shown(saved))
}

fn word(language: &str, code: &str) -> String {
    let said = xlarge_platform::i18n::say_from(crate::dictionary, language, code, &[]);
    if said == code {
        xlarge_platform::i18n::say(language, code, &[])
    } else {
        said
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The sign-up page. The box is required, and its link is the workspace's
/// privacy page. No statute is written on the page.
pub fn sign_up_page(language: &str, error: Option<&str>) -> String {
    let title = escape(&word(language, "customer_portal.sign_up.title"));
    let name = escape(&word(language, "customer_portal.sign_up.name"));
    let email = escape(&word(language, "customer_portal.sign_up.email"));
    let consent = escape(&word(language, "customer_portal.sign_up.consent"));
    let submit = escape(&word(language, "customer_portal.sign_up.submit"));
    let error = error
        .map(|code| format!("<p>{}</p>", escape(&word(language, code))))
        .unwrap_or_default();
    format!(
        "<!DOCTYPE html><html lang=\"{language}\"><head><meta charset=\"utf-8\"><title>{title}</title></head><body><h1>{title}</h1>{error}<form method=\"post\" action=\"/account/sign-up\"><label>{name}<input name=\"name\" required></label><label>{email}<input name=\"email\" type=\"email\" required></label><label><input name=\"accepted\" type=\"checkbox\" value=\"yes\" required> <a href=\"/privacy\">{consent}</a></label><button type=\"submit\">{submit}</button></form></body></html>"
    )
}

/// The link, shown once. This product keeps only its digest.
pub fn sign_up_done(language: &str, link: &str) -> String {
    let title = escape(&word(language, "customer_portal.sign_up.done"));
    let link = escape(link);
    format!(
        "<!DOCTYPE html><html lang=\"{language}\"><head><meta charset=\"utf-8\"><title>{title}</title></head><body><h1>{title}</h1><p>{link}</p></body></html>"
    )
}

/// What every sign-up is answered with, whoever the address belongs to.
pub fn sign_up_sent(language: &str) -> String {
    let title = escape(&word(language, "customer_portal.sign_up.title"));
    let sent = escape(&word(language, "customer_portal.sign_up.sent"));
    format!(
        "<!DOCTYPE html><html lang=\"{language}\"><head><meta charset=\"utf-8\"><title>{title}</title></head><body><h1>{title}</h1><p>{sent}</p></body></html>"
    )
}

/// What a sign-up is answered with while the portal or partners is read-only,
/// from the form and from the mailed link alike. It holds no form: there is
/// nothing to send yet.
pub fn sign_up_not_now(language: &str) -> String {
    let title = escape(&word(language, "customer_portal.sign_up.title"));
    let closed = escape(&word(language, "customer_portal.sign_up.not_now"));
    format!(
        "<!DOCTYPE html><html lang=\"{language}\"><head><meta charset=\"utf-8\"><title>{title}</title></head><body><h1>{title}</h1><p>{closed}</p></body></html>"
    )
}

/// The page the mailed link opens. It spends nothing: a mail scanner opens
/// links, and only the button's post finishes the sign-up.
pub fn sign_up_gate(language: &str, token: &str) -> String {
    let title = escape(&word(language, "customer_portal.sign_up.confirm_title"));
    let button = escape(&word(language, "customer_portal.sign_up.confirm_button"));
    let token = escape(token);
    format!(
        "<!DOCTYPE html><html lang=\"{language}\"><head><meta charset=\"utf-8\"><title>{title}</title></head><body><h1>{title}</h1><form method=\"post\" action=\"/account/sign-up/confirm\"><input type=\"hidden\" name=\"t\" value=\"{token}\"><button type=\"submit\">{button}</button></form></body></html>"
    )
}

fn email_of(raw: &str) -> Result<String> {
    let email = raw.trim();
    let Some((local, domain)) = email.split_once('@') else {
        return Err(AppError::new("field.not_an_email").on_field("email"));
    };
    let refused = local.is_empty()
        || domain.is_empty()
        || !domain.contains('.')
        || email.chars().count() > 200
        || email.chars().any(char::is_whitespace)
        || email.contains('<')
        || email.contains('>');
    if refused {
        return Err(AppError::new("field.not_an_email").on_field("email"));
    }
    Ok(email.to_string())
}

fn ticked(value: &str) -> bool {
    matches!(value.trim(), "yes" | "on" | "true" | "1")
}

/// How long an address waits between two sign-up mails, as SurrealDB writes
/// a duration: a stranger may type any address, and must not be able to
/// mail it again and again.
pub const ASK_AGAIN: &str = "1d";

/// How long a mailed sign-up link waits to be answered.
pub const SIGN_UP_HOURS: i64 = 24;

/// A sign-up writes in two modules, a partner and a portal link, and its door
/// goes around the registry, so both are asked here before anything is kept,
/// mailed or spent.
fn refuse_while_read_only(ctx: &Ctx) -> Result<()> {
    ctx.refuse_read_only("customer_portal", "customer_portal.sign_up")?;
    ctx.refuse_read_only("partners", "partners.create")
}

/// Sign up, the first half. While the portal or partners is read-only it is
/// refused, whoever the address belongs to. The box must be ticked. Nothing
/// is made yet: a link to finish is mailed to the address, and only answering
/// it makes the partner and the portal link. An address already on file is
/// answered the same way, and nothing is mailed or kept for it, so the form
/// tells a stranger nothing about who is a customer.
pub async fn ask_sign_up(
    ctx: &Ctx,
    name: &str,
    email: &str,
    accepted: &str,
    base: &str,
    language: &str,
) -> Result<()> {
    refuse_while_read_only(ctx)?;
    if !ticked(accepted) {
        return Err(AppError::new("customer_portal.consent").on_field("accepted"));
    }
    let name = tidy(Some(name.to_string())).unwrap_or_default();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(AppError::new("customer_portal.bad_name").on_field("name"));
    }
    let email = email_of(email)?;
    let handle = ctx.handle();
    // A stranger's name and address are kept only while their link can be
    // answered.
    handle
        .conn()
        .query("DELETE portal_sign_up WHERE expires_at < time::now()")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    if xlarge_module_partners::published::id_for_email(handle, &email)
        .await?
        .is_some()
    {
        return Ok(());
    }
    let id = xlarge_platform::ids::new_id();
    let (secret, kept) = xlarge_platform::identity::new_link_secret();
    let expires_at = chrono::Utc::now() + chrono::Duration::hours(SIGN_UP_HOURS);
    let mailed_to = xlarge_platform::identity::digest_of(&email.to_lowercase());
    let company = xlarge_platform::company::write_company(
        handle,
        Some(xlarge_platform::identity::DEFAULT_COMPANY),
    )?;
    // The check and the record are in the same transaction that keeps the
    // sign-up, so many callers asking at once cannot mail one address many
    // times. The row keeps only the digest, and a day-old one is
    // swept by the next ask.
    let mut mailed = handle
        .guarded(format!(
            "DELETE portal_sign_up_mailed WHERE at <= time::now() - {ASK_AGAIN};
             LET $mailed = (SELECT VALUE at FROM type::record('portal_sign_up_mailed', [$company, $mailed_to]))[0];
             LET $allowed = $mailed = NONE;
             IF $allowed {{
                 UPSERT type::record('portal_sign_up_mailed', [$company, $mailed_to]) SET
                     company = type::record('company', $company), at = time::now();
                 CREATE type::record('portal_sign_up', $id) SET
                     name = $name, email = $email, confirm_kept = $kept, expires_at = <datetime> $expires;
             }};
             RETURN $allowed;"
        ))
        .bind("company", company)
        .bind("mailed_to", mailed_to)
        .bind("id", id.clone())
        .bind("name", name)
        .bind("email", email.clone())
        .bind("kept", kept)
        .bind("expires", expires_at)
        .run()
        .await?;
    let created: Option<bool> = mailed.answer()?;
    if !created.unwrap_or(false) {
        return Ok(());
    }
    let url = format!(
        "{}/account/sign-up/confirm?t={secret}",
        base.trim().trim_end_matches('/')
    );
    let hours = SIGN_UP_HOURS.to_string();
    let body = xlarge_platform::i18n::say_from(
        crate::dictionary,
        language,
        "customer_portal.mail.sign_up.body",
        &[("link", url.as_str()), ("hours", hours.as_str())],
    );
    xlarge_platform::outgoing::queue(
        ctx,
        xlarge_platform::outgoing::Outgoing {
            kind: "customer_portal.sign_up".into(),
            about: format!("portal_sign_up:{id}"),
            address: email,
            subject: word(language, "customer_portal.mail.sign_up.subject"),
            body,
            files: Vec::new(),
            draft: false,
            for_whom: None,
        },
    )
    .await?;
    Ok(())
}

/// Sign up, the second half: the mailed link, answered. The link is spent
/// once, lives [`SIGN_UP_HOURS`], and makes nothing for an address that
/// joined the file meanwhile. While the portal or partners is read-only it is
/// refused before the link is spent, so the same link still finishes the
/// sign-up once both are open again. What is kept is the partner, the path
/// `/privacy`, and a portal link shown once.
pub async fn confirm_sign_up(ctx: &Ctx, token: &str) -> Result<Issued> {
    refuse_while_read_only(ctx)?;
    let handle = ctx.handle();
    let expired = || AppError::new("customer_portal.sign_up.expired");
    let token = token.trim();
    if token.is_empty() {
        return Err(expired());
    }
    let kept = xlarge_platform::identity::digest_of(token);
    // The use row's unique index admits one answer of a link, as a quote's
    // code is spent once (invariant 859); the other is the database's
    // `db.duplicate`, answered as a spent link. The row with the stranger's
    // name and address goes in the same breath.
    let mut taken = handle
        .guarded(
            "LET $asked = (SELECT record::id(id) AS id, name, email FROM portal_sign_up
                 WHERE confirm_kept = $kept AND expires_at > time::now() LIMIT 1)[0];
             IF $asked = NONE {
                 THROW '{\"code\":\"customer_portal.sign_up.expired\"}'
             };
             CREATE portal_sign_up_use SET sign_up = $asked.id;
             DELETE type::record('portal_sign_up', $asked.id);
             RETURN { name: $asked.name, email: $asked.email }",
        )
        .bind("kept", &kept)
        .run()
        .await
        .map_err(|err| {
            if err.code == "db.duplicate" {
                expired()
            } else {
                err
            }
        })?;
    let asked: Option<serde_json::Value> = taken.answer()?;
    let asked = asked.ok_or_else(expired)?;
    let name = asked["name"].as_str().unwrap_or_default().to_string();
    let email = asked["email"].as_str().unwrap_or_default().to_string();
    if name.is_empty() || email.is_empty() {
        return Err(expired());
    }
    if xlarge_module_partners::published::id_for_email(handle, &email)
        .await?
        .is_some()
    {
        return Err(expired());
    }
    let partner =
        xlarge_module_partners::published::new_customer(handle, &name, Some(email), None).await?;
    handle
        .conn()
        .query(
            "CREATE portal_consent SET
                 partner = type::record('partner', $partner),
                 privacy_path = '/privacy'",
        )
        .bind(("partner", partner.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    actions::issue_self(handle, &partner).await
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "customer_portal.orders",
            permission: "customer_portal.portal",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A customer's own orders, with whether the goods have left",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&orders(&ctx).await?) }),
        },
        ActionDef {
            name: "customer_portal.addresses",
            permission: "customer_portal.portal",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A customer's own addresses",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&addresses(&ctx).await?) }),
        },
        ActionDef {
            name: "customer_portal.add_address",
            permission: "customer_portal.portal",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add an address under the customer",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewAddress = xlarge_platform::wire::read(input)?;
                    out(&add_address(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "customer_portal.edit_address",
            permission: "customer_portal.portal",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Change one of the customer's addresses",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input = address_change(input)?;
                    out(&edit_address(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "customer_portal.prefer_address",
            permission: "customer_portal.portal",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Make one address the customer's default",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: PreferAddress = xlarge_platform::wire::read(input)?;
                    out(&prefer_address(&ctx, input).await?)
                })
            },
        },
    ]
}
