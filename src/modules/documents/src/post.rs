//! Post and print through ports this module owns (spec 192, group E).
//!
//! One port posts a letter — a PDF, an address and a service level — and keeps
//! the provider's reference and its state. Another forwards a confirmed sales
//! order to a print-on-demand service. Both are reached over the server's own
//! egress and proved against a fake in the tests; a missing key makes no call
//! and the screen says so.
//!
//! The first adapters are a postal provider and Gelato, the shapes this round
//! can prove. The owner names the postal provider when one is picked.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use base64::Engine;
use rust_decimal::prelude::ToPrimitive;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::egress::{self, Egress};
use xlarge_platform::error::{AppError, Result};

/// A postal address, in the parts a provider asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Address {
    pub name: String,
    pub line1: String,
    #[serde(default)]
    pub line2: Option<String>,
    pub city: String,
    #[serde(default)]
    pub postcode: Option<String>,
    /// ISO 3166-1 alpha-2, capitals.
    pub country: String,
    #[serde(default)]
    pub phone: Option<String>,
}

/// One letter to post: its PDF's file name and bytes, where it goes, and the
/// service level the person chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Letter {
    pub reference: String,
    pub service: String,
    pub file_name: String,
    pub pdf: Vec<u8>,
    pub address: Address,
}

/// What a provider answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sent {
    pub reference: String,
    pub state: String,
}

/// Post one letter. Boxed so a host or a test holds one implementation.
pub trait Post: Send + Sync {
    fn send<'a>(
        &'a self,
        letter: &'a Letter,
    ) -> Pin<Box<dyn Future<Output = Result<Sent>> + Send + 'a>>;
}

/// One line sent to the printer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub sku: String,
    pub title: String,
    pub quantity: i64,
}

/// A confirmed sales order on its way to the printer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    pub reference: String,
    pub recipient: Address,
    pub items: Vec<Item>,
}

/// Forward one order to a print-on-demand service.
pub trait Print: Send + Sync {
    fn print<'a>(
        &'a self,
        order: &'a Order,
    ) -> Pin<Box<dyn Future<Output = Result<Sent>> + Send + 'a>>;
}

static POST: OnceLock<&'static dyn Post> = OnceLock::new();
static PRINT: OnceLock<&'static dyn Print> = OnceLock::new();

/// The host or a test wires one answer. A second call is ignored.
pub fn wire_post(port: &'static dyn Post) {
    let _ = POST.set(port);
}

pub fn wire_print(port: &'static dyn Print) {
    let _ = PRINT.set(port);
}

/// The wired postal port, or the adapter this build carries.
pub fn postal() -> Box<dyn Post> {
    match POST.get().copied() {
        Some(port) => Box::new(PostRef(port)),
        None => Box::new(Postal::new()),
    }
}

/// The wired print port, or the Gelato adapter this build carries.
pub fn printer() -> Box<dyn Print> {
    match PRINT.get().copied() {
        Some(port) => Box::new(PrintRef(port)),
        None => Box::new(Gelato::new()),
    }
}

struct PostRef(&'static dyn Post);
struct PrintRef(&'static dyn Print);

impl Post for PostRef {
    fn send<'a>(
        &'a self,
        letter: &'a Letter,
    ) -> Pin<Box<dyn Future<Output = Result<Sent>> + Send + 'a>> {
        self.0.send(letter)
    }
}

impl Print for PrintRef {
    fn print<'a>(
        &'a self,
        order: &'a Order,
    ) -> Pin<Box<dyn Future<Output = Result<Sent>> + Send + 'a>> {
        self.0.print(order)
    }
}

pub const POST_BASE: &str = "XLARGE_POST";
pub const POST_KEY: &str = "XLARGE_POST_KEY";
pub const GELATO_BASE: &str = "XLARGE_GELATO";
pub const GELATO_KEY: &str = "XLARGE_GELATO_KEY";
pub const DEFAULT_POST: &str = "https://post.example";
pub const DEFAULT_GELATO: &str = "https://order.gelatoapis.com";

/// A postal provider reached over the product's own egress.
pub struct Postal {
    base: String,
    key: Option<String>,
    egress: Egress,
}

impl Postal {
    pub fn new() -> Self {
        Self::at(
            egress::current(),
            variable(POST_BASE, DEFAULT_POST),
            token(POST_KEY),
        )
    }

    pub fn at(egress: Egress, base: impl Into<String>, key: Option<String>) -> Self {
        Self {
            base: base.into().trim_end_matches('/').to_string(),
            key: key
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
            egress,
        }
    }
}

impl Default for Postal {
    fn default() -> Self {
        Self::new()
    }
}

impl Post for Postal {
    fn send<'a>(
        &'a self,
        letter: &'a Letter,
    ) -> Pin<Box<dyn Future<Output = Result<Sent>> + Send + 'a>> {
        Box::pin(async move {
            let Some(key) = &self.key else {
                return Err(AppError::new("documents.post_no_key"));
            };
            let body = serde_json::json!({
                "reference": letter.reference,
                "service": letter.service,
                "recipient": letter.address,
                "document": {
                    "name": letter.file_name,
                    "contentType": "application/pdf",
                    "base64": base64::engine::general_purpose::STANDARD.encode(&letter.pdf),
                },
            })
            .to_string();
            let answer = self
                .egress
                .call(
                    "POST",
                    &format!("{}/letters", self.base),
                    vec![
                        ("accept".into(), "application/json".into()),
                        ("content-type".into(), "application/json".into()),
                        ("authorization".into(), format!("Bearer {key}")),
                        ("user-agent".into(), "xlarge-erp".into()),
                    ],
                    body.into_bytes(),
                )
                .await?;
            if !(200..300).contains(&answer.status) {
                // A refusal is an answer: this product does not retry it.
                return Err(AppError::new("documents.post_refused")
                    .with("status", answer.status.to_string()));
            }
            let sent: Answer = serde_json::from_slice(&answer.body)
                .map_err(|_| AppError::new("documents.post_bad_answer"))?;
            if sent.id.trim().is_empty() {
                return Err(AppError::new("documents.post_bad_answer"));
            }
            Ok(Sent {
                reference: sent.id,
                state: sent
                    .state
                    .map(|state| state.trim().to_string())
                    .filter(|state| !state.is_empty())
                    .unwrap_or_else(|| "accepted".into()),
            })
        })
    }
}

/// Gelato's order API, reached over the product's own egress.
pub struct Gelato {
    base: String,
    key: Option<String>,
    egress: Egress,
}

impl Gelato {
    pub fn new() -> Self {
        Self::at(
            egress::current(),
            variable(GELATO_BASE, DEFAULT_GELATO),
            token(GELATO_KEY),
        )
    }

    pub fn at(egress: Egress, base: impl Into<String>, key: Option<String>) -> Self {
        Self {
            base: base.into().trim_end_matches('/').to_string(),
            key: key
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
            egress,
        }
    }
}

impl Default for Gelato {
    fn default() -> Self {
        Self::new()
    }
}

impl Print for Gelato {
    fn print<'a>(
        &'a self,
        order: &'a Order,
    ) -> Pin<Box<dyn Future<Output = Result<Sent>> + Send + 'a>> {
        Box::pin(async move {
            let Some(key) = &self.key else {
                return Err(AppError::new("documents.print_no_key"));
            };
            let items: Vec<serde_json::Value> = order
                .items
                .iter()
                .map(|item| {
                    serde_json::json!({
                        "itemReferenceId": item.sku,
                        "productUid": item.sku,
                        "description": item.title,
                        "quantity": item.quantity,
                    })
                })
                .collect();
            let body = serde_json::json!({
                "orderReferenceId": order.reference,
                "customerReferenceId": order.reference,
                "shippingAddress": {
                    "firstName": order.recipient.name,
                    "addressLine1": order.recipient.line1,
                    "addressLine2": order.recipient.line2,
                    "city": order.recipient.city,
                    "postCode": order.recipient.postcode,
                    "country": order.recipient.country,
                    "phone": order.recipient.phone,
                },
                "items": items,
            })
            .to_string();
            let answer = self
                .egress
                .call(
                    "POST",
                    &format!("{}/v4/orders", self.base),
                    vec![
                        ("accept".into(), "application/json".into()),
                        ("content-type".into(), "application/json".into()),
                        ("x-api-key".into(), key.clone()),
                        ("user-agent".into(), "xlarge-erp".into()),
                    ],
                    body.into_bytes(),
                )
                .await?;
            if !(200..300).contains(&answer.status) {
                return Err(AppError::new("documents.print_refused")
                    .with("status", answer.status.to_string()));
            }
            let sent: Answer = serde_json::from_slice(&answer.body)
                .map_err(|_| AppError::new("documents.print_bad_answer"))?;
            if sent.id.trim().is_empty() {
                return Err(AppError::new("documents.print_bad_answer"));
            }
            Ok(Sent {
                reference: sent.id,
                state: sent
                    .state
                    .map(|state| state.trim().to_string())
                    .filter(|state| !state.is_empty())
                    .unwrap_or_else(|| "created".into()),
            })
        })
    }
}

#[derive(Deserialize)]
struct Answer {
    id: String,
    #[serde(default)]
    state: Option<String>,
}

fn variable(name: &str, otherwise: &str) -> String {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| otherwise.to_string())
}

fn token(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Whether each port has a key, as the screen reads it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Screen {
    pub post_key_set: bool,
    pub print_key_set: bool,
    pub missing_key: bool,
    pub dispatches: Vec<Dispatch>,
}

/// What was posted or printed: the provider's reference, its state, and the
/// file or order it was about.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Dispatch {
    pub id: String,
    /// `letter` or `print`.
    pub kind: String,
    pub subject: Option<String>,
    pub reference: String,
    pub state: String,
    pub service: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub created_by: String,
    pub version: i64,
}

const FIELDS: &str = "record::id(id) AS id, kind, subject, reference, state, service, \
                      created_at, created_by.email AS created_by, version";

async fn record(
    ctx: &xlarge_platform::context::Ctx,
    kind: &str,
    subject: Option<&str>,
    sent: &Sent,
    service: Option<&str>,
    company: &str,
) -> Result<Dispatch> {
    let company = company::write_company(ctx.handle(), Some(company))?;
    let id = xlarge_platform::ids::new_id();
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "CREATE type::record('dispatch', $id) SET
                 company = type::record('company', $company), kind = $kind, subject = $subject, reference = $reference,
                 state = $state, service = $service, created_by = type::record('app_user', $by)
             RETURN {FIELDS}"
        ))
        .bind(("id", id))
        .bind(("company", company))
        .bind(("kind", kind.to_string()))
        .bind(("subject", subject.map(str::to_string)))
        .bind(("reference", sent.reference.clone()))
        .bind(("state", sent.state.clone()))
        .bind(("service", service.map(str::to_string)))
        .bind(("by", ctx.principal().user.clone()))
        .await
        .map_err(AppError::from)?;
    found
        .take::<Option<Dispatch>>(0)
        .map_err(AppError::from)?
        .ok_or_else(|| AppError::internal("documents.dispatch_not_written"))
}

/// What a person posts: an attachment's id and where it goes.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Posting {
    /// The PDF's attachment id, uploaded first.
    pub file: String,
    /// The invoice this letter is of, when the screen sends one. It becomes the
    /// dispatch's subject, so the invoice's own screen reads it back.
    #[serde(default)]
    pub invoice: Option<String>,
    pub name: String,
    pub line1: String,
    #[serde(default)]
    pub line2: Option<String>,
    pub city: String,
    #[serde(default)]
    pub postcode: Option<String>,
    pub country: String,
    #[serde(default)]
    pub phone: Option<String>,
    /// The service level: `standard`, `registered` or `express`.
    pub service: String,
    /// What it is about, as this product names a record (`invoice:<id>`).
    #[serde(default)]
    pub subject: Option<String>,
}

/// A whole number of copies. A fraction, or a number that does not fit, is a
/// field error: the printer must not be asked for one instead.
fn copies(qty: &rust_decimal::Decimal) -> Result<i64> {
    if qty.fract().is_zero()
        && let Some(whole) = qty.to_i64()
    {
        return Ok(whole);
    }
    Err(AppError::new("documents.print_quantity_whole").on_field("qty"))
}

/// The dispatch this company already stored for this subject and kind, newest
/// first. A second click returns it and does not call the provider again.
async fn stored(
    ctx: &xlarge_platform::context::Ctx,
    kind: &str,
    subject: &str,
    company: &str,
) -> Result<Option<Dispatch>> {
    // On the editor connection: a company session hides who sent it.
    let (open, companies) = company::bound(ctx.handle());
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM dispatch WHERE kind = $kind AND subject = $subject
               AND (company ?? type::record('company', 'the'))
                   = type::record('company', $company){READ_AND}
             ORDER BY created_at DESC LIMIT 1"
        ))
        .bind(("kind", kind.to_string()))
        .bind(("subject", subject.to_string()))
        .bind(("company", company.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// The company of what a letter is about: the record its subject names, else
/// the invoice, else the file it posts. The subject and the invoice's number are
/// a person's own words too, so one that no record goes by says nothing here.
pub async fn letter_company(
    handle: &xlarge_platform::db::Handle,
    input: serde_json::Value,
) -> Result<Option<String>> {
    use xlarge_platform::registry::record_company;
    let text = |field: &str| input[field].as_str().filter(|said| !said.trim().is_empty());
    let subject = text("subject").and_then(|about| about.split_once(':'));
    let named = [
        subject.map(|(kind, id)| (kind.trim(), id, "subject")),
        text("invoice").map(|id| ("invoice", id, "invoice")),
    ];
    for (kind, id, field) in named.into_iter().flatten() {
        match record_company(handle, kind, id, field).await {
            Ok(None) => {}
            Err(err) if err.code == "approvals.no_such_record" => {}
            found => return found,
        }
    }
    match text("file") {
        Some(file) => record_company(handle, "attachment", file, "file").await,
        None => Ok(None),
    }
}

/// Whose a letter is: the company of what it is about, where its sender reads
/// that, and otherwise the one they work in.
async fn kept_for(ctx: &xlarge_platform::context::Ctx, input: &Posting) -> Result<String> {
    let about = serde_json::json!({
        "subject": input.subject, "invoice": input.invoice, "file": input.file,
    });
    let named = match letter_company(ctx.handle(), about).await {
        // The file is asked for where it is read, and refused there.
        Err(err) if err.code == "approvals.no_such_record" => None,
        found => found?,
    };
    company::kept_in(ctx.handle(), named)
}

/// Post one letter: read the PDF this workspace already keeps, send it once,
/// and keep the provider's reference and its state.
pub async fn post_letter(ctx: &xlarge_platform::context::Ctx, input: Posting) -> Result<Dispatch> {
    if !["standard", "registered", "express"].contains(&input.service.as_str()) {
        return Err(AppError::new("documents.post_unknown_service").on_field("service"));
    }
    let subject = input
        .subject
        .clone()
        .or_else(|| input.invoice.as_ref().map(|id| format!("invoice:{id}")));
    let about = subject.clone().unwrap_or_else(|| input.file.clone());
    let company = kept_for(ctx, &input).await?;
    if let Some(kept) = stored(ctx, "letter", &about, &company).await? {
        return Ok(kept);
    }
    let (attachment, pdf) =
        xlarge_platform::files::read(ctx.handle(), ctx.files(), &input.file).await?;
    let letter = Letter {
        reference: subject.clone().unwrap_or_else(|| attachment.name.clone()),
        service: input.service.clone(),
        file_name: attachment.name,
        pdf,
        address: Address {
            name: input.name,
            line1: input.line1,
            line2: input.line2,
            city: input.city,
            postcode: input.postcode,
            country: input.country.trim().to_ascii_uppercase(),
            phone: input.phone,
        },
    };
    let sent = postal().send(&letter).await?;
    record(
        ctx,
        "letter",
        subject.as_deref().or(Some(&input.file)),
        &sent,
        Some(&input.service),
        &company,
    )
    .await
}

/// What a person prints: a confirmed sales order's id.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Printing {
    pub order: String,
}

/// Forward one confirmed sales order to the printer.
pub async fn print_order(ctx: &xlarge_platform::context::Ctx, input: Printing) -> Result<Dispatch> {
    if !ctx.workspace_has("sales") {
        return Err(AppError::new("documents.print_order_missing").on_field("order"));
    }
    let order = xlarge_module_sales::published::order_to_deliver(ctx.handle(), &input.order)
        .await?
        .ok_or_else(|| AppError::new("documents.print_order_missing").on_field("order"))?;
    if order.state != "confirmed" {
        return Err(AppError::new("documents.print_order_not_confirmed").on_field("order"));
    }
    let partner = xlarge_module_partners::published::shipping_of(ctx.handle(), &order.partner)
        .await?
        .ok_or_else(|| AppError::new("documents.print_order_missing").on_field("order"))?;
    let address = Address {
        name: partner.name,
        line1: partner
            .street
            .clone()
            .unwrap_or_else(|| partner.address.clone().unwrap_or_default()),
        line2: partner.unit,
        city: partner.city.unwrap_or_default(),
        postcode: partner.zip,
        country: partner
            .country
            .unwrap_or_else(|| "TR".into())
            .to_ascii_uppercase(),
        phone: partner.phone,
    };
    let mut items = Vec::new();
    for line in order.lines.iter().filter(|line| line.product.is_some()) {
        items.push(Item {
            sku: line.sku.clone().unwrap_or_else(|| line.id.clone()),
            title: line.description.clone(),
            quantity: copies(&line.qty)?,
        });
    }
    if items.is_empty() {
        return Err(AppError::new("documents.print_order_has_nothing").on_field("order"));
    }
    let company = company::reads_record(ctx.handle(), "sales_order", &order.id)
        .await?
        .flatten();
    let company = company::kept_in(ctx.handle(), company)?;
    if let Some(kept) = stored(ctx, "print", &order.id, &company).await? {
        return Ok(kept);
    }
    let sent = printer()
        .print(&Order {
            reference: order.code.clone(),
            recipient: address,
            items,
        })
        .await?;
    record(ctx, "print", Some(&order.id), &sent, None, &company).await
}

/// The company of what was sent before it kept one, given once: that of the
/// record it is about, else its sender's only company, else the first.
pub(crate) async fn give_old_dispatches_a_company(
    handle: &xlarge_platform::db::Handle,
) -> Result<()> {
    #[derive(Deserialize, SurrealValue)]
    struct Old {
        id: String,
        kind: String,
        subject: Option<String>,
        by: String,
    }
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, kind, subject, record::id(created_by) AS by
                 FROM dispatch WHERE company = NONE",
        )
        .await
        .map_err(AppError::from)?;
    let old: Vec<Old> = found.take(0).map_err(AppError::from)?;
    if old.is_empty() {
        return Ok(());
    }
    let mut given = std::collections::BTreeMap::new();
    if xlarge_platform::registry::tells_companies_apart(handle).await? {
        for row in old {
            let about = row.subject.as_deref().unwrap_or_default();
            // A print keeps its order's id, a letter `invoice:<id>` or its file's.
            let (kind, id) = match about.split_once(':') {
                _ if row.kind == "print" => ("sales_order", about),
                Some((kind, id)) => (kind.trim(), id.trim()),
                None => ("attachment", about),
            };
            let company = match company::reads_record(handle, kind, id).await?.flatten() {
                Some(company) => Some(company),
                None => match xlarge_platform::identity::companies_of(handle, &row.by)
                    .await?
                    .as_slice()
                {
                    [only] => Some(only.clone()),
                    _ => None,
                },
            };
            if let Some(company) = company {
                given.insert(row.id, company);
            }
        }
    }
    handle
        .guarded(
            "UPDATE dispatch SET
                 company = type::record('company', $given[record::id(id)] ?? 'the'),
                 version = version + 1
                 WHERE company = NONE;",
        )
        .bind("given", given)
        .run()
        .await?;
    Ok(())
}

/// The screen: each port's key state, and what the reader's companies posted or
/// printed already.
/// With a subject, only that record's dispatches: the invoice's own screen asks
/// for `invoice:<id>`.
pub async fn screen(handle: &xlarge_platform::db::Handle) -> Result<Screen> {
    screen_for(handle, None).await
}

/// The same screen, narrowed to one subject when the caller names one.
pub async fn screen_for(
    handle: &xlarge_platform::db::Handle,
    subject: Option<&str>,
) -> Result<Screen> {
    let post_key_set = POST.get().is_some() || token(POST_KEY).is_some();
    let print_key_set = PRINT.get().is_some() || token(GELATO_KEY).is_some();
    // On the editor connection: a company session hides who sent it.
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM dispatch WHERE (subject = $subject OR $subject = NONE) \
             AND {READ_IN} ORDER BY created_at DESC LIMIT 50"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("subject", subject.map(str::to_string)))
        .await
        .map_err(AppError::from)?;
    let dispatches: Vec<Dispatch> = found.take(0).map_err(AppError::from)?;
    Ok(Screen {
        post_key_set,
        print_key_set,
        missing_key: !post_key_set && !print_key_set,
        dispatches,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::sync::{Arc, Mutex};
    use xlarge_platform::egress::{Answer as Wire, Deliver, Outgoing, Resolve};

    fn wire(
        status: u16,
        body: &str,
        seen: Arc<Mutex<Vec<Outgoing>>>,
    ) -> (Egress, Arc<Mutex<Vec<Outgoing>>>) {
        let resolve: Resolve =
            Arc::new(|_| Box::pin(async { Ok(vec![Ipv4Addr::new(93, 184, 216, 34).into()]) }));
        let captured = seen.clone();
        let body = body.as_bytes().to_vec();
        let send: Deliver = Arc::new(move |outgoing| {
            captured.lock().expect("seen").push(outgoing);
            let body = body.clone();
            Box::pin(async move { Ok(Wire { status, body }) })
        });
        (Egress::stand_in(resolve, send), seen)
    }

    fn letter() -> Letter {
        Letter {
            reference: "INV-1".into(),
            service: "registered".into(),
            file_name: "INV-1.pdf".into(),
            pdf: b"%PDF-1.7 invoice".to_vec(),
            address: Address {
                name: "Acme".into(),
                line1: "Atatürk Bulvarı 1".into(),
                line2: None,
                city: "Ankara".into(),
                postcode: Some("06000".into()),
                country: "TR".into(),
                phone: None,
            },
        }
    }

    #[tokio::test]
    async fn the_file_and_the_address_are_sent_once() -> Result<()> {
        let (egress, seen) = wire(
            200,
            r#"{"id":"P-1","state":"accepted"}"#,
            Arc::new(Mutex::new(Vec::new())),
        );
        let port = Postal::at(egress, DEFAULT_POST, Some("p-1".into()));
        let sent = port.send(&letter()).await?;
        assert_eq!(sent.reference, "P-1");
        assert_eq!(sent.state, "accepted");
        let calls = seen.lock().expect("seen");
        assert_eq!(calls.len(), 1, "sent once");
        let body: serde_json::Value = serde_json::from_slice(&calls[0].body).expect("json");
        assert_eq!(body["recipient"]["city"], "Ankara");
        assert_eq!(body["service"], "registered");
        let kept = base64::engine::general_purpose::STANDARD
            .decode(body["document"]["base64"].as_str().expect("base64"))
            .expect("bytes");
        assert_eq!(kept, b"%PDF-1.7 invoice");
        Ok(())
    }

    #[tokio::test]
    async fn a_refusal_is_not_retried() -> Result<()> {
        let (egress, seen) = wire(422, "{}", Arc::new(Mutex::new(Vec::new())));
        let port = Postal::at(egress, DEFAULT_POST, Some("p-1".into()));
        assert_eq!(
            port.send(&letter()).await.expect_err("refused").code,
            "documents.post_refused"
        );
        assert_eq!(seen.lock().expect("seen").len(), 1, "asked once only");
        Ok(())
    }

    #[tokio::test]
    async fn a_missing_key_makes_no_call() -> Result<()> {
        let (egress, seen) = wire(200, "{}", Arc::new(Mutex::new(Vec::new())));
        assert_eq!(
            Postal::at(egress, DEFAULT_POST, None)
                .send(&letter())
                .await
                .expect_err("no key")
                .code,
            "documents.post_no_key"
        );
        assert!(seen.lock().expect("seen").is_empty());
        Ok(())
    }

    fn order() -> Order {
        Order {
            reference: "SO-1".into(),
            recipient: letter().address,
            items: vec![Item {
                sku: "SKU-1".into(),
                title: "A chair".into(),
                quantity: 2,
            }],
        }
    }

    #[tokio::test]
    async fn gelato_reads_an_order_id_and_a_state() -> Result<()> {
        let (egress, seen) = wire(
            200,
            r#"{"id":"G-9","status":"created"}"#,
            Arc::new(Mutex::new(Vec::new())),
        );
        let port = Gelato::at(egress, DEFAULT_GELATO, Some("g-1".into()));
        let sent = port.print(&order()).await?;
        assert_eq!(sent.reference, "G-9");
        let calls = seen.lock().expect("seen");
        let body: serde_json::Value = serde_json::from_slice(&calls[0].body).expect("json");
        assert_eq!(body["orderReferenceId"], "SO-1");
        assert_eq!(body["items"][0]["quantity"], 2);
        assert!(
            calls[0]
                .headers
                .iter()
                .any(|(name, value)| name == "x-api-key" && value == "g-1")
        );
        Ok(())
    }

    #[tokio::test]
    async fn gelato_without_a_key_makes_no_call() -> Result<()> {
        let (egress, seen) = wire(200, "{}", Arc::new(Mutex::new(Vec::new())));
        assert_eq!(
            Gelato::at(egress, DEFAULT_GELATO, None)
                .print(&order())
                .await
                .expect_err("no key")
                .code,
            "documents.print_no_key"
        );
        assert!(seen.lock().expect("seen").is_empty());
        Ok(())
    }
}
