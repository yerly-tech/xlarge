use rust_decimal::Decimal;
use xlarge_platform::approval::{self, Asking};
use xlarge_platform::company;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

use crate::model::Moving;

use super::issuing::{ISSUING, place_company, to_is_internal};
use super::lots::return_variant;
use super::moving::{Named, named};

// ───────────────────────────── adjusting ─────────────────────────────

/// The company whose shelf a difference changes: the place it arrives in when
/// that is a shelf, and otherwise the one it leaves.
pub(super) async fn shelf_company(handle: &Handle, from: &str, to: &str) -> Result<String> {
    let shelf = if to_is_internal(handle, to).await? {
        to
    } else {
        from
    };
    place_company(handle, shelf).await
}

/// Put every stock request still waiting in the company of its shelf. One
/// asked before requests had a company is about a product, which is every
/// company's, so the platform's upgrade cannot tell whose shelf it changes.
pub async fn place_waiting_requests(handle: &Handle) -> Result<()> {
    for subject in ["stock.adjustment", ISSUING] {
        for (request, input) in approval::waiting_under(handle, subject).await? {
            let (Some(from), Some(to)) = (input["from"].as_str(), input["to"].as_str()) else {
                continue;
            };
            let company = if subject == ISSUING {
                place_company(handle, from).await?
            } else {
                shelf_company(handle, from, to).await?
            };
            approval::belongs_to(handle, &request, &company).await?;
        }
    }
    Ok(())
}

/// Ask for a stocktake difference to be posted.
///
/// **Nothing is written here.** An adjustment is the one move a person can make
/// that has no counterpart in the world — no delivery note, no work order, no
/// customer — so it is the one a second person has to see. This raises the
/// request; the ledger lines are written by the effect in `approvals.rs`, in
/// the transaction that approves it.
///
/// What is resolved now is what a person has to read to decide: the SKU, the
/// two places and the lot become ids, so the request says which product rather
/// than which spelling. If the product is gone by the time somebody approves,
/// the ledger's own `record::exists` refuses the write and the decision fails
/// with it.
///
/// The counting place is the other side, and it is why `inventory` is a kind: a
/// stocktake that finds two drums more is a move out of `COUNT` and into the
/// warehouse, and one that finds two fewer is the reverse.
pub async fn ask_to_adjust(ctx: &Ctx, input: Moving) -> Result<String> {
    ask_to_adjust_variant(ctx, input, None).await
}

/// The same, for one variant of the product: a stocktake counts each variant
/// on its own line, and its difference belongs to that variant's shelf.
/// None, or the product's own default, is the default's shelf.
/// The variant travels in the request and the effect writes it on both lines;
/// a request asked before it did has none, which is the default.
pub async fn ask_to_adjust_variant(
    ctx: &Ctx,
    input: Moving,
    variant: Option<String>,
) -> Result<String> {
    let difference = difference(ctx, input, variant).await?;
    approval::ask_in(ctx, difference.asking(), Some(&difference.company)).await
}

/// A stocktake difference, resolved and not asked for yet.
pub(crate) struct Difference {
    product: String,
    direction: &'static str,
    qty: Decimal,
    input: serde_json::Value,
    /// The company whose shelf it changes.
    pub(crate) company: String,
}

impl Difference {
    /// What the approval is asked: one subject, judged on its direction and on
    /// what reaches the ledger.
    pub(crate) fn asking(&self) -> Asking<'_> {
        Asking {
            subject: "stock.adjustment",
            transition: Some(self.direction),
            about: Some(&self.product),
            // Judged on what reaches the ledger: two tonnes typed as `2` is
            // 2000 kilograms to a policy with a threshold of 100.
            amount: Some(self.qty),
            action: "stock.adjust",
            input: self.input.clone(),
        }
    }
}

/// Resolve one difference: its product, places, batch and variant, and the
/// company of its shelf, which the person must be in.
pub(crate) async fn difference(
    ctx: &Ctx,
    input: Moving,
    variant: Option<String>,
) -> Result<Difference> {
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("stock.quantity_must_be_positive").on_field("qty"));
    }
    let handle = ctx.handle();
    let Named {
        product,
        from,
        to,
        lot,
        qty,
        unit,
    } = named(handle, &input).await?;
    let variant = return_variant(handle, &product, variant.as_deref()).await?;
    // The lines land in the shelf's company when somebody approves. A person
    // who is not in that company does not get to ask (spec 189).
    let shelf_company = shelf_company(handle, &from, &to).await?;
    let company = company::write_company(handle, Some(&shelf_company))?;
    // Which way the stock is going, as the policy sees it: finding more than
    // the books say and finding less are different sizes of problem, and a
    // workspace may want a different person for each.
    let direction = if to_is_internal(handle, &to).await? {
        "increase"
    } else {
        "decrease"
    };

    let asked = serde_json::json!({
        "product": product,
        "variant": variant,
        "lot": lot,
        "from": from,
        "to": to,
        "qty": qty.to_string(),
        // The unit that number is in, by id: checked again when the
        // request is approved, which can be days later.
        "unit": unit,
        "sku": input.sku.trim(),
        // The stocktake that found it, when one did (spec 017).
        "reference": tidy(input.reference.clone()),
    });
    Ok(Difference {
        product,
        direction,
        qty,
        input: asked,
        company,
    })
}
