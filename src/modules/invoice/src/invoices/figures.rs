use super::*;

/// What each line of an invoice being issued came to, as the writes below
/// read it: `$figures`, one `{ id, net, vat, withheld }` per line.
pub(crate) fn figures_of(lines: &[Line]) -> Vec<serde_json::Value> {
    lines
        .iter()
        .map(|line| {
            serde_json::json!({
                "id": line.row.id,
                "net": line.net.to_string(),
                "vat": line.vat.to_string(),
                "withheld": line.withheld.to_string(),
            })
        })
        .collect()
}

/// Keeps on each line of `$id` what it came to, from `$figures`. The issue
/// writes it in the same transaction that moves the invoice out of draft;
/// once kept, the database refuses to change it
/// (`invoice_line_only_on_a_draft`).
pub(crate) const KEEP_FIGURES: &str = "
    FOR $kept IN $figures {
        UPDATE type::record('invoice_line', $kept.id) SET
            issued_net = type::decimal($kept.net),
            issued_vat = type::decimal($kept.vat),
            issued_withheld = type::decimal($kept.withheld)
        WHERE invoice = type::record('invoice', $id);
    };";

/// Drafts an earlier version counts in thousandths take the two places the tax
/// authority's file prints ([`file_places_of`]). One with a discount or an
/// advance finer than that is left as it is, and its issue says so. Asked at
/// every boot; a draft that has moved is not found again. Issued invoices stay.
pub async fn drafts_at_the_file_s_places(handle: &Handle) -> Result<()> {
    handle
        .guarded(
            "FOR $draft IN (SELECT id, places FROM invoice
                 WHERE state = 'draft' AND base_currency = 'TRY' AND places > 2) {
                 LET $unit = IF $draft.places = 3 THEN 10 ELSE 100 END;
                 LET $finer = (SELECT VALUE id FROM invoice_line WHERE invoice = $draft.id
                     AND ((loyalty_discount ?? 0) % $unit != 0
                         OR (signed_gross ?? 0dec) * 100 != math::floor((signed_gross ?? 0dec) * 100)));
                 IF array::len($finer) = 0 {
                     UPDATE invoice_line SET loyalty_discount = loyalty_discount / $unit
                         WHERE invoice = $draft.id AND (loyalty_discount ?? 0) > 0;
                     UPDATE invoice SET places = 2, version = version + 1 WHERE id = $draft.id;
                 };
             };",
        )
        .run()
        .await
        .map(|_| ())
}

#[derive(Deserialize, SurrealValue)]
struct BackfillMark {
    done: bool,
}

/// Once per workspace: an invoice issued before its lines kept what they came
/// to takes, now, the amounts its screen showed — the same arithmetic, the
/// tax policy, the rate's formula and the loyalty discount — so the
/// database's `owed` and `total`, the book and a return read them too. An
/// invoice that cannot be read keeps reading as before. A workspace that
/// already ran this keeps the marker and skips. Returns how many invoices
/// kept their lines' figures.
pub async fn backfill_figures(handle: &Handle) -> Result<u32> {
    let mut response = handle
        .conn()
        .query("SELECT done FROM type::record('invoice_figures_backfill', 'once')")
        .await
        .map_err(AppError::from)?;
    let marked: Option<BackfillMark> = response.take(0).map_err(AppError::from)?;
    if marked.is_some_and(|row| row.done) {
        return Ok(0);
    }
    let mut response = handle
        .conn()
        .query(
            "RETURN array::distinct(SELECT VALUE record::id(invoice) FROM invoice_line
                 WHERE invoice.state != 'draft'
                   AND (issued_net = NONE OR issued_vat = NONE OR issued_withheld = NONE));",
        )
        .await
        .map_err(AppError::from)?;
    let waiting: Vec<String> = response.take(0).map_err(AppError::from)?;
    let mut filled = 0u32;
    for id in waiting {
        let Ok(invoice) = get(handle, &id).await else {
            continue;
        };
        handle
            .guarded(KEEP_FIGURES)
            .bind("id", invoice.row.id.clone())
            .bind("figures", figures_of(&invoice.lines))
            .run()
            .await?;
        filled += 1;
    }
    handle
        .guarded("UPSERT type::record('invoice_figures_backfill', 'once') SET done = true;")
        .run()
        .await?;
    Ok(filled)
}
