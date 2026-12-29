//! What a caller may do with an e-document draft (spec 184).

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef, WriteCompany};

use crate::company::{READ_IN, THROUGH_DRAFT, bound, write_company};
use crate::model::{At, ById, ConfirmIn, Draft, DraftLine, FileIn, Filter};
use crate::provider::{self, Document, Kind};

const FIELDS: &str = "record::id(id) AS id, supplier_name, supplier_tax, number, day, \
     currency, places ?? 2 AS places, net_kurus, vat_kurus, uuid, order_id, confirmed, purchase_invoice, \
     archived, version";

const LINE_FIELDS: &str = "record::id(id) AS id, position, name, qty, net_kurus, vat_kurus";

/// Read an incoming file into a draft. The same UUID twice in one company is
/// the same draft; another company's draft of it is not looked at. Nothing is written into `purchase_invoice`. The draft is the company's the
/// file is addressed to, or else the one this request works in.
pub async fn receive(handle: &Handle, file: &str, today: NaiveDate) -> Result<Draft> {
    let incoming = crate::check::read_incoming(file, today)?;
    let here = crate::company::reader_works_in(handle);
    let addressed = crate::company::addressed(handle, file, here.as_deref()).await?;
    let company = write_company(handle, addressed.as_deref())?;
    let id = ids::new_id();
    let lines: Vec<serde_json::Value> = incoming
        .lines
        .iter()
        .map(|line| {
            serde_json::json!({
                "position": line.position,
                "name": line.name,
                "qty": line.qty.to_string(),
                "net_kurus": line.net_kurus,
                "vat_kurus": line.vat_kurus,
            })
        })
        .collect();
    let written = handle
        .guarded(
            "CREATE type::record('edocument_draft', $id) SET
                 company = type::record('company', $company),
                 supplier_name = $supplier_name,
                 supplier_tax = IF $set_tax THEN $supplier_tax ELSE NONE END,
                 number = $number,
                 day = $day,
                 currency = $currency,
                 places = $places,
                 net_kurus = $net_kurus,
                 vat_kurus = $vat_kurus,
                 uuid = $uuid,
                 order_id = NONE,
                 confirmed = false;
             FOR $line IN $lines {
                 CREATE edocument_draft_line SET
                     draft = type::record('edocument_draft', $id),
                     position = $line.position,
                     name = $line.name,
                     qty = type::decimal($line.qty),
                     net_kurus = $line.net_kurus,
                     vat_kurus = $line.vat_kurus;
             };",
        )
        .bind("id", id.clone())
        .bind("company", company.clone())
        .bind("supplier_name", incoming.supplier_name.clone())
        .bind("set_tax", incoming.supplier_tax.is_some())
        .bind(
            "supplier_tax",
            incoming.supplier_tax.clone().unwrap_or_default(),
        )
        .bind("number", incoming.header.number.clone())
        .bind("day", incoming.header.day.clone())
        .bind("currency", incoming.currency.clone())
        .bind("places", i64::from(incoming.places))
        .bind("net_kurus", incoming.net_kurus)
        .bind("vat_kurus", incoming.vat_kurus)
        .bind("uuid", incoming.header.uuid.clone())
        .bind("lines", lines)
        .run()
        .await;
    match written {
        Ok(_) => get(handle, &id).await,
        Err(err) if err.code == "db.duplicate" => {
            match by_uuid(handle, &company, &incoming.header.uuid).await? {
                Some(id) => get(handle, &id).await,
                None => Err(err),
            }
        }
        Err(err) => Err(err),
    }
}

/// One draft by id, or `edocument.not_found`, which is also what another
/// company's draft is.
pub async fn get(handle: &Handle, id: &str) -> Result<Draft> {
    let (open, companies) = bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('edocument_draft', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Draft> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("edocument.not_found"))
}

/// The lines of one draft, in position order.
pub async fn lines(handle: &Handle, id: &str) -> Result<Vec<DraftLine>> {
    let (open, companies) = bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {LINE_FIELDS} FROM edocument_draft_line
             WHERE draft = type::record('edocument_draft', $id) AND {THROUGH_DRAFT}
             ORDER BY position"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The draft this company has of the file with this UUID, by id. The caller
/// has read or written in the company.
pub(crate) async fn by_uuid(handle: &Handle, company: &str, uuid: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM edocument_draft
             WHERE company = type::record('company', $company) AND uuid = $uuid LIMIT 1",
        )
        .bind(("company", company.to_string()))
        .bind(("uuid", uuid.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Whether a supplier invoice was already entered from a copy of this file, in
/// any company. The answer names none.
async fn entered_from(handle: &Handle, uuid: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query(
            "RETURN array::len((SELECT VALUE id FROM edocument_draft
                 WHERE uuid = $uuid AND confirmed = true LIMIT 1)) > 0",
        )
        .bind(("uuid", uuid.to_string()))
        .await
        .map_err(AppError::from)?;
    let entered: Option<bool> = response.take(0).map_err(AppError::from)?;
    Ok(entered == Some(true))
}

/// Confirm a draft through purchase, and only when an order is named.
/// With no order the draft stays, and no supplier invoice is inserted.
pub async fn confirm(ctx: &Ctx, id: &str, version: i64, order_id: Option<&str>) -> Result<Draft> {
    let draft = get(ctx.handle(), id).await?;
    if draft.version != version {
        return Err(stale(id));
    }
    if draft.confirmed {
        return Err(AppError::new("edocument.already_confirmed"));
    }
    let named = order_id
        .map(str::trim)
        .filter(|order| !order.is_empty())
        .map(str::to_string)
        .or_else(|| {
            draft
                .order_id
                .as_deref()
                .map(str::trim)
                .filter(|order| !order.is_empty())
                .map(str::to_string)
        });
    let Some(order) = named else {
        return Err(AppError::new("edocument.name_the_order").on_field("orderId"));
    };
    // One file is one supplier invoice in the whole workspace.
    if entered_from(ctx.handle(), &draft.uuid).await? {
        return Err(AppError::conflict("edocument.entered_once"));
    }
    // The draft goes to the order's company, which may have read the same file
    // already. Asked before the supplier invoice is entered.
    let goes_to = xlarge_module_purchase::published::order_company(ctx.handle(), &order).await?;
    if by_uuid(ctx.handle(), &goes_to, &draft.uuid)
        .await?
        .is_some_and(|there| there != draft.id)
    {
        return Err(AppError::conflict("edocument.already_there").on_field("orderId"));
    }
    let entered = xlarge_module_purchase::published::enter_supplier_invoice(
        ctx,
        &order,
        &draft.number,
        &draft.day,
        Decimal::new(draft.net_kurus, draft.places),
        Decimal::new(draft.vat_kurus, draft.places),
    )
    .await;
    let invoice = match entered {
        Ok(id) => id,
        // The enter committed on an earlier try and the draft did not record
        // it. The receipts are already billed, so a second enter is
        // `nothing_to_bill` or `invoice_already_entered`, and neither carries
        // the id. The invoice already on this order is that id.
        Err(err)
            if err.code == "purchase.invoice_already_entered"
                || err.code == "purchase.nothing_to_bill" =>
        {
            match xlarge_module_purchase::published::entered_supplier_invoice(
                ctx,
                &order,
                &draft.number,
            )
            .await?
            {
                Some(id) => id,
                None => return Err(err),
            }
        }
        Err(err) => return Err(err),
    };
    // The invoice may be on another company's order than the one the file was
    // read in. The draft goes where its invoice is.
    let company =
        xlarge_module_purchase::published::invoice_company(ctx.handle(), &invoice).await?;
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "UPDATE type::record('edocument_draft', $id)
             SET confirmed = true,
                 company = type::record('company', $company),
                 purchase_invoice = $purchase_invoice,
                 order_id = $order_id,
                 version = version + 1
             WHERE version = $version AND confirmed = false
             RETURN {FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("version", version))
        .bind(("company", company.clone()))
        .bind(("purchase_invoice", invoice.clone()))
        .bind(("order_id", order.clone()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Draft> = response.take(0).map_err(AppError::from)?;
    if let Some(draft) = rows.into_iter().next() {
        crate::network::follow_draft(ctx.handle(), id, &company).await?;
        return Ok(draft);
    }
    // The version moved after the invoice existed (an archive, a second
    // confirm). The draft still has to name that invoice.
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "UPDATE type::record('edocument_draft', $id)
             SET confirmed = true,
                 company = type::record('company', $company),
                 purchase_invoice = $purchase_invoice,
                 order_id = $order_id,
                 version = version + 1
             WHERE confirmed = false AND purchase_invoice = NONE
             RETURN {FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("company", company.clone()))
        .bind(("purchase_invoice", invoice))
        .bind(("order_id", order))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Draft> = response.take(0).map_err(AppError::from)?;
    if let Some(draft) = rows.into_iter().next() {
        crate::network::follow_draft(ctx.handle(), id, &company).await?;
        return Ok(draft);
    }
    let current = get(ctx.handle(), id).await?;
    if current.confirmed {
        return Ok(current);
    }
    Err(stale(id))
}

/// Put one away. There is no delete.
pub async fn archive(handle: &Handle, id: &str, version: i64) -> Result<Draft> {
    set_archived(handle, id, version, true).await
}

/// The way back.
pub async fn restore(handle: &Handle, id: &str, version: i64) -> Result<Draft> {
    set_archived(handle, id, version, false).await
}

async fn set_archived(handle: &Handle, id: &str, version: i64, archived: bool) -> Result<Draft> {
    let mut response = handle
        .conn()
        .query(format!(
            "UPDATE type::record('edocument_draft', $id)
             SET archived = $archived, version = version + 1
             WHERE version = $version
             RETURN {FIELDS}"
        ))
        .bind(("id", id.to_string()))
        .bind(("version", version))
        .bind(("archived", archived))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Draft> = response.take(0).map_err(AppError::from)?;
    rows.into_iter().next().ok_or_else(|| stale(id))
}

fn stale(id: &str) -> AppError {
    AppError::new("edocument.stale")
        .with("id", id)
        .on_field("version")
}

/// Every list pages, sorted by the document number.
pub async fn list(handle: &Handle, page: Page, include_archived: bool) -> Result<Listing<Draft>> {
    let mut filter: Vec<&'static str> = vec![READ_IN];
    let mut binds = page.query_binds();
    xlarge_platform::company::extend_binds(handle, &mut binds);
    if !include_archived {
        filter.push("archived = false");
    }
    if page.searched().is_some() {
        filter.push(
            "(fn::fold_key(number) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(supplier_name) CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "edocument_draft",
            fields: FIELDS,
            order_by: "number",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        &page,
        binds,
        |row: &Draft| Cursor::at(row.number.clone(), row.id.clone()),
    )
    .await
}

/// A draft and its lines, for the one-row read.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DraftOut {
    #[serde(flatten)]
    draft: Draft,
    lines: Vec<DraftLine>,
}

/// What this module publishes.
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "edocument.receive",
        kind: "edocument_draft",
        id: "id",
    },
    SubjectDef {
        action: "edocument.confirm",
        kind: "edocument_draft",
        id: "id",
    },
    SubjectDef {
        action: "edocument.archive",
        kind: "edocument_draft",
        id: "id",
    },
    SubjectDef {
        action: "edocument.restore",
        kind: "edocument_draft",
        id: "id",
    },
    SubjectDef {
        action: "edocument.send",
        kind: "edocument_draft",
        id: "id",
    },
    SubjectDef {
        action: "edocument.download_despatch",
        kind: "edocument_despatch",
        id: "id",
    },
    SubjectDef {
        action: "edocument.peppol_send",
        kind: "account_peppol",
        id: "id",
    },
    SubjectDef {
        action: "edocument.peppol_respond",
        kind: "account_peppol_response",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "edocument.receive",
            permission: "edocument.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Read an incoming e-document into a draft",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let file: FileIn = xlarge_platform::wire::read(input)?;
                    let draft = receive(ctx.handle(), &file.file, ctx.today().date).await?;
                    serde_json::to_value(draft).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "edocument.list",
            permission: "edocument.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "A page of e-document drafts",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let filter: Filter = xlarge_platform::wire::read(input)?;
                    let listing = list(ctx.handle(), page, filter.include_archived).await?;
                    #[derive(Serialize)]
                    struct Listed {
                        #[serde(flatten)]
                        draft: Draft,
                        net: Decimal,
                    }
                    let rows = listing
                        .rows
                        .into_iter()
                        .map(|draft| Listed {
                            net: Decimal::new(draft.net_kurus, draft.places),
                            draft,
                        })
                        .collect();
                    xlarge_platform::page::answer(Listing {
                        rows,
                        next_cursor: listing.next_cursor,
                    })
                    .await
                })
            },
        },
        ActionDef {
            name: "edocument.get",
            permission: "edocument.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One e-document draft by id",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    let draft = get(ctx.handle(), &at.id).await?;
                    let lines = lines(ctx.handle(), &at.id).await?;
                    serde_json::to_value(DraftOut { draft, lines })
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "edocument.confirm",
            permission: "edocument.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Confirm a draft onto a named purchase order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let confirming: ConfirmIn = xlarge_platform::wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &confirming.id).await?);
                    let draft = confirm(
                        &ctx,
                        &confirming.id,
                        confirming.version,
                        confirming.order_id.as_deref(),
                    )
                    .await?;
                    serde_json::to_value(draft).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "edocument.check",
            permission: "edocument.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Check an e-invoice file",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let file: FileIn = xlarge_platform::wire::read(input)?;
                    let checked = crate::check::check(&file.file)?;
                    crate::rules::keeps_on(&file.file, ctx.today().date)?;
                    serde_json::to_value(checked)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "edocument.archive",
            permission: "edocument.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put an e-document draft away without deleting it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &at.id).await?);
                    let draft = archive(ctx.handle(), &at.id, at.version).await?;
                    serde_json::to_value(draft).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "edocument.restore",
            permission: "edocument.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Bring an e-document draft back from the archive",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &at.id).await?);
                    let draft = restore(ctx.handle(), &at.id, at.version).await?;
                    serde_json::to_value(draft).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "edocument.send",
            permission: "edocument.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Send an e-document through the wired provider",
            personal: &[],
            handler: |_ctx, input| {
                Box::pin(async move {
                    // This build wires no provider. Refuse before the file is
                    // read, so nothing here dials a host.
                    let Some(port) = provider::wired() else {
                        return Err(AppError::new("edocument.not_wired"));
                    };
                    let outgoing: Outgoing = xlarge_platform::wire::read(input)?;
                    let kind = match outgoing.kind.as_str() {
                        "efatura" => Kind::Efatura,
                        "earsiv" => Kind::Earsiv,
                        _ => return Err(AppError::new("edocument.bad_file").on_field("kind")),
                    };
                    let document = Document {
                        bytes: outgoing.file.into_bytes(),
                        uuid: outgoing.uuid,
                        number: outgoing.number,
                        tax_number: outgoing.tax_number,
                        kind,
                    };
                    let outcome = provider::dispatch_send(port, &document).await?;
                    serde_json::to_value(SendOut::from(outcome))
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        // Peppol (spec 192, group G): send an issued invoice, receive what is
        // addressed here, and carry the response messages. The fake access
        // point is what the tests hold; a real certificate only switches on.
        ActionDef {
            name: "edocument.peppol",
            permission: "edocument.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The Peppol documents and response messages this workspace sent or received",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let screen = crate::network::screen(ctx.handle()).await?;
                    serde_json::to_value(screen)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "edocument.peppol_send",
            permission: "edocument.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Send an issued invoice over Peppol as its BIS Billing 3.0 file",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let sending: crate::network::Sending = xlarge_platform::wire::read(input)?;
                    let row = crate::network::send_invoice(&ctx, &sending.invoice).await?;
                    serde_json::to_value(row).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "edocument.peppol_receive",
            permission: "edocument.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Receive the Peppol documents addressed here and draft the invoices",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let rows = crate::network::receive_invoices(&ctx).await?;
                    serde_json::to_value(rows).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "edocument.peppol_respond",
            permission: "edocument.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Answer a Peppol document: acknowledged, accepted, or rejected with a reason",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let answering: crate::network::Answering = xlarge_platform::wire::read(input)?;
                    let answer = crate::network::respond(&ctx, answering).await?;
                    serde_json::to_value(answer)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "edocument.peppol_responses",
            permission: "edocument.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Read the response messages the access point holds for a document",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let of: crate::network::OfDocument = xlarge_platform::wire::read(input)?;
                    let answers =
                        crate::network::receive_responses(ctx.handle(), &of.document).await?;
                    serde_json::to_value(answers)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "edocument.download_despatch",
            permission: "edocument.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write the UBL-TR 1.2 despatch advice for a delivery. Sending stays enterprise",
            personal: &[
                "driverFirstName",
                "driverFamilyName",
                "driverNumber",
                "carrierName",
                "carrierTaxNumber",
            ],
            handler: |ctx, input| {
                Box::pin(async move {
                    let ask: crate::despatch::Ask = xlarge_platform::wire::read(input)?;
                    let file = crate::despatch::file(&ctx, ask).await?;
                    // The file itself names the driver and the carrier, so the
                    // chain says which file it was and not what is in it.
                    ctx.remember(&serde_json::json!({
                        "id": file.id, "number": file.number, "filename": file.filename,
                    }));
                    let mut answer = serde_json::to_value(&file)
                        .map_err(|_| AppError::internal("action.bad_output"))?;
                    answer["printed"] = serde_json::json!({
                        "xml": file.xml,
                        "filename": file.filename,
                    });
                    answer["next"] = serde_json::json!({
                        "screen": "screen:edocument.despatch_file",
                        "about": { "id": file.id },
                    });
                    Ok(answer)
                })
            },
        },
    ]
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Outgoing {
    file: String,
    uuid: String,
    number: String,
    tax_number: String,
    kind: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SendOut {
    outcome: String,
    uuid: Option<String>,
    code: Option<String>,
}

impl SendOut {
    fn from(outcome: provider::Outcome) -> Self {
        match outcome {
            provider::Outcome::Sent { uuid } => Self {
                outcome: "sent".into(),
                uuid: Some(uuid),
                code: None,
            },
            provider::Outcome::AlreadyThere { uuid } => Self {
                outcome: "already_there".into(),
                uuid: Some(uuid),
                code: None,
            },
            provider::Outcome::Refused { code } => Self {
                outcome: "refused".into(),
                uuid: None,
                code: Some(code),
            },
            provider::Outcome::GaveUp => Self {
                outcome: "gave_up".into(),
                uuid: None,
                code: None,
            },
            provider::Outcome::Status { state } => Self {
                outcome: state,
                uuid: None,
                code: None,
            },
            provider::Outcome::Fetched { files } => Self {
                outcome: files.len().to_string(),
                uuid: None,
                code: None,
            },
            provider::Outcome::Decided => Self {
                outcome: "decided".into(),
                uuid: None,
                code: None,
            },
        }
    }
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[
            // The file's own text says whom it is addressed to.
            WriteCompany {
                action: "edocument.receive",
                fields: &["file"],
                resolve: |ctx, input| {
                    Box::pin(async move {
                        let file: FileIn = xlarge_platform::wire::read(input)?;
                        {
                            let here = crate::company::reader_works_in(ctx.handle());
                            crate::company::addressed(ctx.handle(), &file.file, here.as_deref())
                                .await
                        }
                    })
                },
            },
            // The document is named by the network's id for it.
            WriteCompany {
                action: "edocument.peppol_respond",
                fields: &["document"],
                resolve: |ctx, input| {
                    Box::pin(async move {
                        let document = input["document"].as_str().unwrap_or_default();
                        crate::network::document_company(ctx.handle(), document)
                            .await
                            .map(Some)
                    })
                },
            },
        ],
        records: &[
            // The file's id is its delivery's, and there is no file before the
            // first download.
            ("edocument.download_despatch", "id", "stock_delivery"),
            ("edocument.peppol_send", "invoice", "invoice"),
            ("edocument.send", "file", "attachment"),
        ],
        current: &["edocument.peppol_receive"],
    };
