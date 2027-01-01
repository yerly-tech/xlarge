use rust_decimal::{Decimal, RoundingStrategy};
use serde_json::json;
use xlarge_platform::approval::{self, Asking};
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use super::{at_places, currency, open_session_of, quick_keys, row, stale, till, till_company};
use crate::model::{
    Discounting, Invoiced, Line, LineGone, LineView, NewLine, NewSale, QuickKeyFilter, Sale,
    VariantOffer, VariantOption,
};

// ─────────────────────────────── sales ───────────────────────────────

/// What a sale's lines come to: each line's net at the currency's places,
/// its VAT on that net at the same places, and their sums (rule 1048). A
/// line's discount and the receipt's are taken off the net before VAT (spec
/// 178, A47).
pub fn totals_of(
    lines: &[Line],
    receipt_discount: Decimal,
    places: u32,
) -> (Vec<LineView>, Decimal, Decimal) {
    totals_with(lines, receipt_discount, 0, places)
}

/// The same, and what a loyalty code took off in whole minor units. The
/// discount is spread over the lines in proportion to what each comes to, so
/// the VAT breakdown still adds up (spec 178, A54; spec 200).
pub fn totals_with(
    lines: &[Line],
    receipt_discount: Decimal,
    loyalty_discount: i64,
    places: u32,
) -> (Vec<LineView>, Decimal, Decimal) {
    let mut views = Vec::new();
    let (mut net, mut vat) = (Decimal::ZERO, Decimal::ZERO);
    for (at, line) in lines.iter().enumerate() {
        let line_discount = line.discount.unwrap_or(Decimal::ZERO);
        let full = at_places(line.qty * line.price, places);
        let after_line = at_places(
            full * (Decimal::ONE_HUNDRED - line_discount) / Decimal::ONE_HUNDRED,
            places,
        );
        let line_net = at_places(
            after_line * (Decimal::ONE_HUNDRED - receipt_discount) / Decimal::ONE_HUNDRED,
            places,
        );
        let line_vat = at_places(line_net * line.rate / Decimal::ONE_HUNDRED, places);
        // What the invoice stores as the line discount: the line and the receipt
        // discounts taken together, before a loyalty share. Working it out from
        // the rounded net makes the invoice arithmetic the sale arithmetic
        // (spec 088, spec 200).
        let discount_before_loyalty = if full.is_zero() {
            Decimal::ZERO
        } else {
            Decimal::ONE_HUNDRED - line_net * Decimal::ONE_HUNDRED / full
        };
        net += line_net;
        vat += line_vat;
        views.push(LineView {
            position: at + 1,
            line: line.clone(),
            net: line_net,
            tax: line_vat,
            gross: line_net + line_vat,
            discount_before_loyalty,
            loyalty_discount: 0,
        });
    }
    let taken =
        xlarge_module_sales::published::money_of(loyalty_discount.max(0), places).min(net + vat);
    if taken > Decimal::ZERO && net + vat > Decimal::ZERO {
        let gross = net + vat;
        let mut allocated = Decimal::ZERO;
        let last = views.len().saturating_sub(1);
        for (at, view) in views.iter_mut().enumerate() {
            let share = if at == last {
                taken - allocated
            } else {
                (taken * view.gross / gross)
                    .round_dp_with_strategy(places, RoundingStrategy::ToZero)
                    .min(taken - allocated)
            };
            allocated += share;
            if view.gross.is_zero() || share.is_zero() {
                continue;
            }
            let share = share.min(view.gross);
            view.loyalty_discount =
                xlarge_module_sales::published::minor_of(share, places).unwrap_or_default();
            let net_share = at_places(share * view.net / view.gross, places).min(view.net);
            let vat_share = (share - net_share).min(view.tax);
            view.net -= net_share;
            view.tax -= vat_share;
            view.gross = view.net + view.tax;
            net -= net_share;
            vat -= vat_share;
        }
    }
    (views, net, vat)
}

/// What a sale's lines come to with no receipt discount.
pub fn totals(lines: &[Line], places: u32) -> (Vec<LineView>, Decimal, Decimal) {
    totals_of(lines, Decimal::ZERO, places)
}

/// A sale, its lines and its totals.
pub async fn sale(ctx: &Ctx, id: &str) -> Result<Sale> {
    let row = row(ctx.handle(), id).await?;
    let (currency, places) = currency(ctx).await?;
    let (views, net, vat) = totals_with(
        &row.lines,
        row.discount.unwrap_or(Decimal::ZERO),
        row.loyalty_discount,
        places,
    );
    let gross = net + vat;
    let tip = at_places(row.tip, places);
    let mut sale = Sale {
        date_note: row.date_reason.as_deref().map(|reason| {
            let stamp = row
                .till_at
                .map(|at| xlarge_platform::clock::stamp(at, ctx.timezone()))
                .unwrap_or_else(|| "—".into());
            xlarge_platform::i18n::say_from(
                crate::dictionary,
                ctx.language(),
                &format!("pos.date.{reason}"),
                &[
                    ("time", &stamp),
                    (
                        "day",
                        row.completed_on
                            .as_deref()
                            .or(row.booked_on.as_deref())
                            .unwrap_or_default(),
                    ),
                ],
            )
        }),
        draft: row.state == "draft",
        resumable: false,
        reversible: row.state == "completed",
        invoiceable: row.state == "completed"
            && row
                .partner
                .as_ref()
                .is_some_and(|partner| !partner.is_empty())
            && ctx.workspace_has("invoice"),
        quick: quick_keys(
            ctx.handle(),
            QuickKeyFilter {
                till: row.till.clone(),
            },
        )
        .await?,
        views,
        net,
        vat,
        gross,
        tip,
        due: gross + tip,
        currency,
        pay_link: String::new(),
        pay_qr: String::new(),
        pay_open: false,
        editable: false,
        can_settle: false,
        paid_by: None,
        row,
    };
    crate::pay::show(ctx, &mut sale).await?;
    sale.resumable = sale.row.state == "completing"
        && sale.row.atomic_handover == Some(true)
        && sale.row.code.is_some()
        && sale.row.local_code.is_none()
        && sale.paid_by.is_none()
        && !crate::offline::owns(ctx, &sale.row.id).await?;
    Ok(sale)
}

/// An e-Archive draft for a completed sale's customer, with the sale's lines,
/// recorded paid by the sale (spec 088). One invoice per sale.
pub async fn invoice(ctx: &Ctx, id: &str) -> Result<Invoiced> {
    if !ctx.workspace_has("invoice") {
        return Err(AppError::new("pos.no_invoice"));
    }
    let sale = sale(ctx, id).await?;
    if sale.row.state != "completed" {
        return Err(AppError::new("pos.not_a_completed_sale").on_field("state"));
    }
    let Some(partner) = sale
        .row
        .partner
        .clone()
        .filter(|partner| !partner.is_empty())
    else {
        return Err(AppError::new("pos.no_customer").on_field("partner"));
    };
    let lines = sale
        .views
        .iter()
        .map(|view| xlarge_module_invoice::published::DraftLine {
            product: Some(view.line.sku.clone()),
            description: view.line.name.clone(),
            qty: view.line.qty,
            unit_price: view.line.price,
            discount: Some(view.discount_before_loyalty),
            loyalty_discount: view.loyalty_discount,
            vat_code: view.line.vat.clone(),
        })
        .collect();
    let drafted =
        xlarge_module_invoice::published::counter_draft(ctx, &partner, lines, &sale.row.company)
            .await?;
    let linked = ctx
        .handle()
        .guarded("UPDATE type::record('invoice', $id) SET pos_sale = $sale, version = version + 1")
        .bind("id", drafted.clone())
        .bind("sale", sale.row.id.clone())
        .run()
        .await;
    if let Err(err) = linked {
        if let Err(dropped) = xlarge_module_invoice::published::drop_draft(ctx, &drafted).await {
            tracing::warn!(kind = %dropped.code, "an invoice draft for a counter sale was left");
        }
        if err.code == "db.duplicate" {
            return Err(AppError::new("pos.sale_has_an_invoice"));
        }
        return Err(err);
    }
    Ok(Invoiced {
        invoice: drafted,
        sale: sale.row.id,
        state: "draft".into(),
        profile: "earsiv".into(),
        paid: true,
    })
}

/// Open a draft at an active till.
pub async fn open(ctx: &Ctx, input: NewSale) -> Result<Sale> {
    opened(ctx, input, &ids::new_id(), None).await
}

/// What a draft is opened for, when the till queued the sale while it was
/// offline (spec 178).
pub(crate) struct Queued<'a> {
    pub(crate) booking: crate::offline::Booking,
    /// The till's own key for the sale.
    pub(crate) key: &'a str,
    /// The number the till printed.
    pub(crate) local: &'a str,
    /// The sale the key names now, left by a try that did not end.
    pub(crate) left: Option<&'a str>,
}

/// A draft for a queued sale, under `id`. The key and the draft come to name
/// each other in the transaction that makes the draft, and the draft an earlier
/// try left goes in the same one. So the key names at most one sale that can
/// still be completed, whatever stops and whoever else sends the same sale.
/// `pos.offline_in_flight` when somebody else moved the key meanwhile.
pub(crate) async fn open_queued(
    ctx: &Ctx,
    input: NewSale,
    id: &str,
    queued: Queued<'_>,
) -> Result<Sale> {
    opened(ctx, input, id, Some(queued)).await
}

/// Before the draft: the key still names what the caller saw, and that is not
/// completed, nor being completed. A sale nobody queued has no key, and both
/// halves say nothing of it.
const THE_KEY_IS_FREE: &str = "
     LET $kept = (SELECT id, sale FROM pos_offline_key WHERE key = $queue_key)[0];
     LET $left = type::record('pos_sale', $queue_left ?? 'none');
     LET $has_left = ($queue_left ?? NONE) != NONE;
     IF $kept != NONE AND $kept.sale != (IF $has_left { $left } ELSE { NONE }) {
         THROW '{\"code\":\"pos.offline_in_flight\",\"field\":\"key\"}'
     };
     IF $has_left {
         IF ((SELECT VALUE state FROM $left)[0] ?? 'draft') NOT IN ['draft', 'failed'] {
             THROW '{\"code\":\"pos.offline_in_flight\",\"field\":\"key\"}'
         };
         DELETE $left WHERE state = 'draft';
     };";

/// After it: the key names the draft.
const THE_KEY_NAMES_IT: &str = "
     IF ($queue_key ?? NONE) = NONE {
     } ELSE IF $kept = NONE {
         CREATE pos_offline_key SET key = $queue_key, till = type::record('pos_till', $till),
             local_code = $local, sale = type::record('pos_sale', $id);
     } ELSE {
         UPDATE pos_offline_key SET sale = type::record('pos_sale', $id) WHERE key = $queue_key;
     };";

async fn opened(ctx: &Ctx, input: NewSale, id: &str, queued: Option<Queued<'_>>) -> Result<Sale> {
    let handle = ctx.handle();
    let till = till(handle, &input.till).await?;
    if !till.active {
        return Err(AppError::new("pos.till_closed").on_field("till"));
    }
    let booking = queued.as_ref().map(|q| &q.booking);
    let session = if let Some(booking) = booking {
        booking.session.clone()
    } else {
        let session = open_session_of(handle, &till.id).await?;
        super::Purpose::Sale.check_session(session.is_some())?;
        super::completion::resume_at(ctx, &till.id).await?;
        session.expect("a sale requires a session").id
    };
    let partner = match input
        .partner
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        Some(partner) => {
            xlarge_module_partners::published::kind_of(handle, partner)
                .await?
                .ok_or_else(|| AppError::not_found("pos.no_such_partner").on_field("partner"))?;
            Some(partner.to_string())
        }
        None => None,
    };
    let company = company::write_company(handle, Some(&till_company(handle, &till.id).await?))?;
    handle
        .guarded(format!(
            "{THE_KEY_IS_FREE}
             CREATE type::record('pos_sale', $id) SET till = type::record('pos_till', $till),
                 company = type::record('company', $company),
                 till_session = type::record('pos_session', $session_id),
                 cashier = (SELECT VALUE cashier
                     FROM type::record('pos_session', $session_id))[0],
                 partner = IF $partner THEN type::record('partner', $partner) ELSE NONE END,
                 local_code = $local ?? NONE,
                 created_at = IF $booked THEN type::datetime($arrived) ELSE time::now() END,
                 booked_at = IF $booked THEN type::datetime($booked) ELSE NONE END,
                 booked_on = $day ?? NONE,
                 till_at = IF $sold THEN type::datetime($sold) ELSE NONE END,
                 date_reason = $date_reason ?? NONE,
                 by = type::record('app_user', $by);
             {THE_KEY_NAMES_IT}",
        ))
        .bind("id", id)
        .bind("local", queued.as_ref().map(|queued| queued.local))
        .bind("queue_key", queued.as_ref().map(|queued| queued.key))
        .bind("queue_left", queued.as_ref().and_then(|queued| queued.left))
        .bind("till", &till.id)
        .bind("company", &company)
        .bind("session_id", &session)
        .bind("arrived", ctx.now())
        .bind("booked", booking.map(|b| b.at))
        .bind("day", booking.map(|b| &b.day))
        .bind("sold", booking.and_then(|b| b.till_at))
        .bind("date_reason", booking.and_then(|b| b.reason))
        .bind("partner", partner)
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    crate::display::show(handle, &till.id, Some(id)).await?;
    sale(ctx, id).await
}

/// Take back a draft nobody wrote a line on: the one cleanup a refused link
/// to a table needs. A sale that left its draft is never deleted.
pub async fn remove_sale(ctx: &Ctx, id: &str) -> Result<()> {
    let (open, companies) = company::bound(ctx.handle());
    ctx.handle()
        .guarded(format!(
            "DELETE type::record('pos_sale', $id)
             WHERE state = 'draft' AND array::len(sold) = 0{READ_AND};",
        ))
        .bind("id", id.to_string())
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .run()
        .await?;
    Ok(())
}

/// The product and variant a scanned code sells (spec 187).
struct Picked {
    product: xlarge_module_products::published::ProductRef,
    variant: String,
    name: String,
    /// Added to the list price, in hundredths. Nought is the product's own price.
    extra: i64,
}

fn labelled(product: &str, label: &str) -> String {
    if label.is_empty() {
        product.to_string()
    } else {
        format!("{product} ({label})")
    }
}

/// A code is one variant when it is that variant's own code or barcode and
/// the variant is not the product itself. The product's SKU is the default
/// variant's code, so scanning the product opens the picker when it varies.
async fn picked(handle: &Handle, code: &str) -> Result<Picked> {
    let scanned = xlarge_module_products::published::variant_by_scan(handle, code).await?;
    let mut specific: Vec<_> = scanned.into_iter().filter(|row| !row.is_default).collect();
    if specific.len() > 1 {
        return Err(AppError::new("pos.which_product").on_field("product"));
    }
    if let Some(variant) = specific.pop() {
        let product = xlarge_module_products::published::by_id(handle, &variant.product)
            .await?
            .ok_or_else(|| AppError::not_found("pos.no_such_product").on_field("product"))?;
        let name = labelled(&product.name, &variant.label);
        return Ok(Picked {
            variant: variant.id,
            extra: variant.price_extra,
            product,
            name,
        });
    }
    let found = xlarge_module_products::published::by_sku_or_barcode(handle, code).await?;
    let product = match found.as_slice() {
        [one] => one.clone(),
        [] => return Err(AppError::not_found("pos.no_such_product").on_field("product")),
        _ => return Err(AppError::new("pos.which_product").on_field("product")),
    };
    let choices = xlarge_module_products::published::variants_of(handle, &product.id).await?;
    if choices.iter().any(|row| !row.is_default) {
        let offered: Vec<_> = choices
            .iter()
            .map(|row| {
                json!({
                    "code": row.code,
                    "label": labelled(&product.name, &row.label),
                })
            })
            .collect();
        let choices = serde_json::to_string(&offered).unwrap_or_else(|_| "[]".into());
        return Err(AppError::new("pos.pick_variant")
            .on_field("product")
            .with("choices", choices));
    }
    let (variant, extra) = match choices.into_iter().find(|row| row.is_default) {
        Some(row) => (row.id, row.price_extra),
        None => {
            let made = xlarge_module_products::published::default_variant(handle, &product.id)
                .await?
                .ok_or_else(|| AppError::not_found("pos.no_such_product").on_field("product"))?;
            (made.id, made.price_extra)
        }
    };
    let name = product.name.clone();
    Ok(Picked {
        product,
        variant,
        name,
        extra,
    })
}

/// What the till's picker shows for a code. A variant's own code answers
/// `direct` and an empty list, so the picker stays shut. A product that
/// varies answers its variants. An unknown code answers nothing: adding the
/// line is what refuses it.
pub async fn variant_choices(handle: &Handle, code: &str) -> Result<VariantOffer> {
    let code = code.trim();
    if code.is_empty() {
        return Ok(VariantOffer {
            direct: true,
            variants: Vec::new(),
        });
    }
    let scanned = xlarge_module_products::published::variant_by_scan(handle, code).await?;
    if scanned.iter().filter(|row| !row.is_default).count() == 1 {
        return Ok(VariantOffer {
            direct: true,
            variants: Vec::new(),
        });
    }
    let found = xlarge_module_products::published::by_sku_or_barcode(handle, code).await?;
    let Some(product) = found.first().filter(|_| found.len() == 1) else {
        return Ok(VariantOffer {
            direct: true,
            variants: Vec::new(),
        });
    };
    let choices = xlarge_module_products::published::variants_of(handle, &product.id).await?;
    if !choices.iter().any(|row| !row.is_default) {
        return Ok(VariantOffer {
            direct: true,
            variants: Vec::new(),
        });
    }
    let variants = choices
        .iter()
        .map(|row| VariantOption {
            code: row.code.clone(),
            label: labelled(&product.name, &row.label),
        })
        .collect();
    Ok(VariantOffer {
        direct: false,
        variants,
    })
}

/// A line added to a draft: the product a code names, at its list price and
/// VAT rate, or at a price a manager or the owner sets. A product that varies
/// is refused until the code is one variant's; a variant's barcode is that
/// variant (spec 187).
pub async fn add_line(ctx: &Ctx, input: NewLine) -> Result<Sale> {
    let handle = ctx.handle();
    let now = row(handle, &input.id).await?;
    if now.state != "draft" {
        return Err(AppError::new("pos.not_a_draft"));
    }
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("pos.bad_quantity").on_field("qty"));
    }
    let picked = picked(handle, &input.product).await?;
    let product = &picked.product;
    let (listed, vat) = xlarge_module_sales::published::list_price(handle, &product.id).await?;
    let vat = vat.ok_or_else(|| AppError::new("pos.no_vat").with("sku", product.sku.clone()))?;
    // A rule, or the catalog when none matches. A typed price other than that
    // standard is still a manager's. The line keeps the catalog price beside it.
    // The variant's extra, in hundredths, is part of the standard.
    let ruled = xlarge_module_sales::published::ruled_price(
        ctx,
        &product.id,
        now.partner.as_deref(),
        input.qty,
        listed,
    )
    .await?;
    let base = ruled.or(listed).ok_or_else(|| {
        AppError::new("pos.no_price")
            .with("sku", product.sku.clone())
            .on_field("product")
    })?;
    let extra = if picked.extra == 0 {
        Decimal::ZERO
    } else {
        at_places(Decimal::new(picked.extra, 2), currency(ctx).await?.1)
    };
    let standard = base + extra;
    let price = match input.price {
        Some(price) if price != standard => {
            if !xlarge_platform::permission::allows_for(ctx.principal(), "pos.admin") {
                return Err(AppError::forbidden("pos.price_is_the_list_s").on_field("price"));
            }
            if price < Decimal::ZERO {
                return Err(AppError::new("pos.bad_price").on_field("price"));
            }
            price
        }
        _ => standard,
    };
    let list_price = listed.unwrap_or(base) + extra;
    let rate = xlarge_module_tax::published::by_code(handle, &vat)
        .await?
        .ok_or_else(|| AppError::new("pos.no_vat").with("sku", product.sku.clone()))?;
    let line = serde_json::json!({
        "product": product.id, "sku": product.sku, "name": picked.name,
        "qty": input.qty.to_string(), "list_price": list_price.to_string(),
        "price": price.to_string(), "vat": rate.code, "rate": rate.rate.to_string(),
        "variant": picked.variant,
        "guest": false, "confirmed": true,
    });
    let (open, companies) = company::bound(handle);
    let reading = handle.company_read();
    let mut response = reading
        .conn()
        .query(format!(
            "UPDATE type::record('pos_sale', $id) SET
                 sold += {{
                     product: $line.product, sku: $line.sku, name: $line.name,
                     qty: <decimal>$line.qty, list_price: <decimal>$line.list_price,
                     price: <decimal>$line.price, vat: $line.vat, rate: <decimal>$line.rate,
                     variant: $line.variant, guest: $line.guest, confirmed: $line.confirmed
                 }},
                 version = version + 1
             WHERE version = $version AND state = 'draft'{READ_AND} RETURN VALUE record::id(id)",
        ))
        .bind(("id", input.id.clone()))
        .bind(("version", input.version))
        .bind(("line", line))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let done: Vec<String> = response.take(0).map_err(AppError::from)?;
    if done.is_empty() {
        return Err(stale(&input.id));
    }
    crate::display::show(handle, &now.till, Some(&input.id)).await?;
    sale(ctx, &input.id).await
}

/// A line taken off a draft, by its position.
pub async fn remove_line(ctx: &Ctx, input: LineGone) -> Result<Sale> {
    let handle = ctx.handle();
    let now = row(handle, &input.id).await?;
    if now.state != "draft" {
        return Err(AppError::new("pos.not_a_draft"));
    }
    let at = usize::try_from(input.position).unwrap_or(0);
    if at == 0 || at > now.lines.len() {
        return Err(AppError::not_found("pos.no_such_line").on_field("position"));
    }
    let (open, companies) = company::bound(handle);
    let reading = handle.company_read();
    let mut response = reading
        .conn()
        .query(format!(
            "UPDATE type::record('pos_sale', $id) SET
                 sold = array::remove(sold, $at), version = version + 1
             WHERE version = $version AND state = 'draft'{READ_AND} RETURN VALUE record::id(id)",
        ))
        .bind(("id", input.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("version", input.version))
        .bind(("at", at - 1))
        .await
        .map_err(AppError::from)?;
    let done: Vec<String> = response.take(0).map_err(AppError::from)?;
    if done.is_empty() {
        return Err(stale(&input.id));
    }
    crate::display::show(handle, &now.till, Some(&input.id)).await?;
    sale(ctx, &input.id).await
}

/// A line's or the receipt's discount in per cent: given at once within the
/// till's cashier limit, or asked of a manager above it (spec 178, A47).
pub async fn discount(ctx: &Ctx, change: Discounting) -> Result<serde_json::Value> {
    if change.scope != "line" && change.scope != "receipt" {
        return Err(AppError::new("pos.bad_discount_scope").on_field("scope"));
    }
    let now = sale(ctx, &change.id).await?;
    if now.row.state != "draft" {
        return Err(AppError::new("pos.not_a_draft"));
    }
    if change.scope == "line" {
        let at = usize::try_from(change.position.unwrap_or(0)).unwrap_or(0);
        if at == 0 || at > now.row.lines.len() {
            return Err(AppError::not_found("pos.no_such_line").on_field("position"));
        }
    }
    let till = till(ctx.handle(), &now.row.till).await?;
    // The button sends no percent: it uses the till's default (spec 196).
    let percent = match change.percent {
        Some(percent) => percent,
        None if till.discount_percent > Decimal::ZERO => till.discount_percent,
        None => {
            return Err(AppError::new("pos.no_default_discount").on_field("percent"));
        }
    };
    if !(Decimal::ZERO..=Decimal::ONE_HUNDRED).contains(&percent) {
        return Err(AppError::new("pos.bad_discount").on_field("percent"));
    }
    let booked = if change.scope == "receipt" {
        match till.discount_product.as_deref() {
            Some(id) => {
                let product = xlarge_module_products::published::by_id(ctx.handle(), id)
                    .await?
                    .ok_or_else(|| {
                        AppError::not_found("pos.no_discount_product").on_field("discount_product")
                    })?;
                Some((product.id, product.name))
            }
            None => None,
        }
    } else {
        None
    };
    if percent > till.discount_limit {
        let request = approval::ask(
            ctx,
            Asking {
                subject: "pos.discount",
                transition: Some(&change.scope),
                about: Some(&change.id),
                amount: Some(percent),
                action: "pos.discount_approved",
                input: serde_json::json!({
                    "sale": change.id,
                    "version": change.version,
                    "scope": change.scope,
                    "position": change.position,
                    "percent": percent.to_string(),
                    "product": booked.as_ref().map(|(id, _)| id.clone()),
                    "product_name": booked.as_ref().map(|(_, name)| name.clone()),
                }),
            },
        )
        .await?;
        return Ok(approval::waiting_answer(
            ctx,
            &request,
            serde_json::json!({ "said": { "code": "pos.discount_waiting" } }),
        ));
    }
    apply_discount(
        ctx.handle(),
        &change.id,
        change.version,
        &change.scope,
        change.position,
        percent,
        booked
            .as_ref()
            .map(|(id, name)| (id.as_str(), name.as_str())),
    )
    .await?;
    serde_json::to_value(sale(ctx, &change.id).await?)
        .map_err(|_| AppError::internal("action.bad_output"))
}

/// Write a discount the till's cashier limit allows.
async fn apply_discount(
    handle: &Handle,
    id: &str,
    version: i64,
    scope: &str,
    position: Option<i64>,
    percent: Decimal,
    product: Option<(&str, &str)>,
) -> Result<()> {
    let at = usize::try_from(position.unwrap_or(0)).unwrap_or(0);
    let (open, companies) = company::bound(handle);
    let (product_id, product_name) = product.unwrap_or(("", ""));
    let mut rows = if scope == "receipt" {
        handle
            .guarded(format!(
                "LET $changed = (UPDATE type::record('pos_sale', $id) SET
                     discount = <decimal>$percent,
                     discount_product = IF $set_product THEN $product ELSE NONE END,
                     discount_product_name = IF $set_product THEN $product_name ELSE NONE END,
                     version = version + 1
                 WHERE version = $version AND state = 'draft'{READ_AND} RETURN VALUE record::id(id));
                 IF array::len($changed) = 0 {{
                     THROW '{{\"code\":\"pos.stale\",\"field\":\"version\"}}'
                 }};
                 RETURN array::len($changed);",
            ))
            .bind("id", id.to_string())
            .bind("version", version)
            .bind("at", at.saturating_sub(1))
            .bind("percent", percent.to_string())
            .bind("set_product", product.is_some())
            .bind("product", product_id.to_string())
            .bind("product_name", product_name.to_string())
            .bind("xl_open", open)
            .bind("xl_companies", companies)
            .run()
            .await?
    } else {
        if at == 0 {
            return Err(AppError::not_found("pos.no_such_line").on_field("position"));
        }
        handle
            .guarded(format!(
                "LET $changed = (UPDATE type::record('pos_sale', $id) SET
                     sold[$at].discount = <decimal>$percent, version = version + 1
                 WHERE version = $version AND state = 'draft'{READ_AND} RETURN VALUE record::id(id));
                 IF array::len($changed) = 0 {{
                     THROW '{{\"code\":\"pos.stale\",\"field\":\"version\"}}'
                 }};
                 RETURN array::len($changed);",
            ))
            .bind("id", id.to_string())
            .bind("version", version)
            .bind("at", at.saturating_sub(1))
            .bind("percent", percent.to_string())
            .bind("xl_open", open)
            .bind("xl_companies", companies)
            .run()
            .await?
    };
    let moved: Option<i64> = rows.answer()?;
    if moved.unwrap_or(0) == 0 {
        return Err(stale(id));
    }
    Ok(())
}
