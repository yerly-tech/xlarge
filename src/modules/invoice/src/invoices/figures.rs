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
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "FOR $draft IN (SELECT id, places FROM invoice
                 WHERE state = 'draft' AND base_currency = 'TRY' AND places > 2 {READ_AND}) {{
                 LET $unit = IF $draft.places = 3 THEN 10 ELSE 100 END;
                 LET $finer = (SELECT VALUE id FROM invoice_line WHERE invoice = $draft.id
                     AND ((loyalty_discount ?? 0) % $unit != 0
                         OR (signed_gross ?? 0dec) * 100 != math::floor((signed_gross ?? 0dec) * 100)));
                 IF array::len($finer) = 0 {{
                     UPDATE invoice_line SET loyalty_discount = loyalty_discount / $unit
                         WHERE invoice = $draft.id AND (loyalty_discount ?? 0) > 0;
                     UPDATE invoice SET places = 2, version = version + 1 WHERE id = $draft.id;
                 }};
             }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .run()
        .await
        .map(|_| ())
}

/// What an issued invoice stored of itself in the workspace's currency: what
/// its books took. One an earlier version issued may have none.
#[derive(Debug, Clone, Copy, Deserialize, SurrealValue)]
pub(crate) struct Base {
    base_net: Option<i64>,
    base_vat: Option<i64>,
    base_owed: Option<i64>,
}

impl Base {
    /// What this invoice stored at issue, or nothing when it is out of reach.
    async fn of(handle: &Handle, id: &str) -> Result<Option<Self>> {
        let (open, companies) = company::bound(handle);
        let mut response = handle
            .company_read()
            .conn()
            .query(format!(
                "SELECT base_net, base_vat, base_owed FROM type::record('invoice', $id)
                 WHERE {READ_IN}"
            ))
            .bind(("id", id.to_string()))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies))
            .await
            .map_err(AppError::from)?;
        response.take(0).map_err(AppError::from)
    }

    /// Whether these figures are proven to be the issued ones: all three
    /// amounts were stored at issue, and these come to all three as the issue
    /// works them out, the cash rounding apart. Nothing stored proves nothing.
    pub(crate) fn proves(
        self,
        net: Decimal,
        vat: Decimal,
        withheld: Decimal,
        rate: Option<Decimal>,
        places: u32,
    ) -> Result<bool> {
        let all = self.base_net.is_some() && self.base_vat.is_some() && self.base_owed.is_some();
        Ok(all && self.agrees(net, vat, withheld, rate, places)?)
    }

    /// Whether no amount stored at issue contradicts these figures. One that
    /// was not stored says nothing against them.
    fn agrees(
        self,
        net: Decimal,
        vat: Decimal,
        withheld: Decimal,
        rate: Option<Decimal>,
        places: u32,
    ) -> Result<bool> {
        if self.base_net.is_none() && self.base_vat.is_none() && self.base_owed.is_none() {
            return Ok(true);
        }
        let (net, vat, owed) = based(net, vat, withheld, rate, places)?;
        Ok(self.base_net.is_none_or(|stored| stored == net)
            && self.base_vat.is_none_or(|stored| stored == vat)
            && self.base_owed.is_none_or(|stored| stored == owed))
    }
}

/// A sale in the workspace's currency, in its whole minor units: the net, the
/// VAT and what is owed. The gross at the rate, the VAT converted on its own,
/// the net the rest, and what is owed the gross less the withheld VAT (the
/// receivables spec, section 2). The issue stores it and a proof asks it again.
pub(super) fn based(
    net: Decimal,
    vat: Decimal,
    withheld: Decimal,
    rate: Option<Decimal>,
    places: u32,
) -> Result<(i64, i64, i64)> {
    let gross = crate::allocation::converted(net + vat, rate, places)?;
    let vat = crate::allocation::converted(vat, rate, places)?;
    let withheld = crate::allocation::converted(withheld, rate, places)?;
    Ok((
        crate::allocation::minus(gross, vat)?,
        vat,
        crate::allocation::minus(gross, withheld)?,
    ))
}

/// A cash step can make the gross exactly equal to the withholding.
/// Keep the tax and rounding conversions. Revenue takes the last cent.
pub(crate) fn at_issue(
    net: Decimal,
    vat: Decimal,
    withheld: Decimal,
    plug: Decimal,
    rate: Option<Decimal>,
    places: u32,
) -> Result<(i64, i64, i64)> {
    if !plug.is_zero() && net + vat + plug == withheld {
        let owed = crate::allocation::converted(-plug, rate, places)?;
        let gross =
            crate::allocation::plus(owed, crate::allocation::converted(withheld, rate, places)?)?;
        let vat = crate::allocation::converted(vat, rate, places)?;
        return Ok((crate::allocation::minus(gross, vat)?, vat, owed));
    }
    based(net, vat, withheld, rate, places)
}

/// Keeps on the lines of an issued invoice that has none the figures its screen
/// shows, when what it stored at issue proves them ([`Base::proves`]): the
/// screen follows today's tax policy, which may have changed since. Answers
/// whether it did. An invoice that cannot be read proves nothing.
pub async fn keep_figures(handle: &Handle, id: &str) -> Result<bool> {
    let Ok(invoice) = get(handle, id).await else {
        return Ok(false);
    };
    let Some(base) = Base::of(handle, &invoice.row.id).await? else {
        return Ok(false);
    };
    let at = places_of(handle, &invoice.row.base_currency).await?;
    if !base.proves(
        invoice.net,
        invoice.vat,
        invoice.withheld,
        invoice.row.rate,
        at,
    )? {
        return Ok(false);
    }
    handle
        .guarded(KEEP_FIGURES)
        .bind("id", invoice.row.id.clone())
        .bind("figures", figures_of(&invoice.lines))
        .run()
        .await?;
    Ok(true)
}

#[derive(Deserialize, SurrealValue)]
struct BackfillMark {
    done: bool,
}

/// Once per workspace: an invoice issued before its lines kept what they came
/// to takes, now, the amounts its screen showed — the same arithmetic, the
/// tax policy, the rate's formula and the loyalty discount — so the
/// database's `owed` and `total`, the book and a return read them too. An
/// invoice that cannot be read keeps reading as before, and so does one that
/// stored at issue an amount these contradict: the tax policy has changed since,
/// and today's figures are not what it was issued with. One that stored none has
/// nothing to compare with and is written. What another company's bill takes is
/// asked for a proof of its own ([`Base::proves`]). A workspace that already ran
/// this keeps the marker and skips. Returns how many invoices kept their lines'
/// figures.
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
        let Some(base) = Base::of(handle, &id).await? else {
            continue;
        };
        let row = &invoice.row;
        let at = places_of(handle, &row.base_currency).await?;
        // Figures that cannot be converted are not shown to agree.
        if !base
            .agrees(invoice.net, invoice.vat, invoice.withheld, row.rate, at)
            .unwrap_or(false)
        {
            continue;
        }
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
