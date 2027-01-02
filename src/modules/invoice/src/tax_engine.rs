//! A general tax engine (spec 178, A2).
//!
//! A line's price is excluded or included. A charge is a percent, a fixed
//! amount per unit, or both, and it may be computed on earlier taxes. The
//! workspace rounds each line, or rounds the document once and leaves the
//! drift on the last line. Money is whole minor units (kuruş when the
//! currency has two places). A charge in the `withholding` group is not part
//! of the gross: the customer does not pay it.
//!
//! Today's KDV and withholding are this engine with the price excluded and
//! rounding per line, which is what an empty policy means.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::money::Rounding;
use xlarge_platform::{formula, ids};

/// Whether the unit price already contains the percent taxes that are not
/// computed on other taxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Price {
    Excluded,
    Included,
}

/// Where a document rounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoundAt {
    /// Each line, then the document is the sum. Today's invoices.
    Line,
    /// The unrounded lines are summed, rounded once, and the last line takes
    /// what is left so the lines still add up to that total.
    Total,
}

/// The workspace's choice. Empty means [`Policy::today`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub price: Price,
    pub round_at: RoundAt,
}

impl Policy {
    /// Price excluded, rounded per line: the arithmetic invoices already used.
    pub fn today() -> Self {
        Self {
            price: Price::Excluded,
            round_at: RoundAt::Line,
        }
    }

    pub fn is_today(self) -> bool {
        self == Self::today()
    }
}

/// One share of a charge: a ledger account code, a declaration tag, and a
/// percent of the charge. The shares of one charge add to 100. Posting still
/// uses the posting profile's accounts. These parts say how the charge would
/// split; they do not replace that profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slice {
    pub account: String,
    pub tag: String,
    pub percent: Decimal,
}

/// One share after rounding, in the currency's places. The last share takes
/// the remainder, so the parts add up to the charge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub account: String,
    pub tag: String,
    pub amount: Decimal,
}

/// One tax on a line. `percent` is the rate (20 for 20%). `per_unit` is a
/// fixed amount in the currency, multiplied by the quantity and added on top
/// even when the price is included. `on_taxes` takes its base from charges
/// with a lower sequence, not from the net. `slices` is empty unless the
/// charge names account and tag shares.
#[derive(Debug, Clone)]
pub struct Charge {
    pub code: String,
    pub group: String,
    pub percent: Decimal,
    pub per_unit: Decimal,
    pub sequence: i32,
    pub on_taxes: bool,
    pub slices: Vec<Slice>,
    /// When set, this text is the tax amount. The per cent and the amount per
    /// unit are not added on top. `rate` in the formula is `percent`.
    pub formula: Option<String>,
}

/// What a line asks the engine to work out.
#[derive(Debug, Clone)]
pub struct TaxLine {
    pub qty: Decimal,
    pub unit_price: Decimal,
    pub discount: Decimal,
    /// The product's weight, volume and category code. Zero when the line
    /// names no product (spec 196).
    pub weight: Decimal,
    pub volume: Decimal,
    pub category: Decimal,
    pub charges: Vec<Charge>,
}

/// The product facts a formula may read. Zero is a line with no product.
#[derive(Debug, Clone, Copy)]
pub struct LineFacts {
    pub weight: Decimal,
    pub volume: Decimal,
    pub category: Decimal,
}

impl LineFacts {
    pub fn zero() -> Self {
        Self {
            weight: Decimal::ZERO,
            volume: Decimal::ZERO,
            category: Decimal::ZERO,
        }
    }
}

/// One charge's amount, already rounded to the currency's places.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkedTax {
    pub code: String,
    pub group: String,
    pub amount: Decimal,
    pub parts: Vec<Part>,
}

/// A line after the engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkedLine {
    pub net: Decimal,
    pub taxes: Vec<WorkedTax>,
    pub gross: Decimal,
}

impl WorkedLine {
    /// The taxes of one group, summed.
    pub fn of_group(&self, group: &str) -> Decimal {
        self.taxes
            .iter()
            .filter(|tax| tax.group == group)
            .map(|tax| tax.amount)
            .sum()
    }
}

const WITHHOLDING: &str = "withholding";

fn hundred() -> Decimal {
    Decimal::ONE_HUNDRED
}

fn round_to(amount: Decimal, places: u32) -> Decimal {
    let mut rounded = Rounding::HalfUp.apply(amount, places);
    rounded.rescale(places);
    rounded
}

fn zero(places: u32) -> Decimal {
    let mut amount = Decimal::ZERO;
    amount.rescale(places);
    amount
}

fn kept(discount: Decimal) -> Result<Decimal> {
    formula::divide(formula::subtract(hundred(), discount)?, hundred())
}

fn price_of(line: &TaxLine) -> Result<Decimal> {
    formula::multiply(
        formula::multiply(line.qty, line.unit_price)?,
        kept(line.discount)?,
    )
}

fn percent_of(base: Decimal, percent: Decimal) -> Result<Decimal> {
    if percent.is_zero() {
        return Ok(Decimal::ZERO);
    }
    formula::divide(formula::multiply(base, percent)?, hundred())
}

fn has_formula(charge: &Charge) -> bool {
    charge
        .formula
        .as_deref()
        .is_some_and(|text| !text.trim().is_empty())
}

/// A percent that comes out of an included price. A formula is the amount on
/// the net; it is not folded back out of the price.
fn percent_on_net(charge: &Charge) -> bool {
    !has_formula(charge) && !charge.on_taxes && !charge.percent.is_zero()
}

/// The unrounded amount of one charge. A formula replaces the per cent and
/// the amount per unit. `base` is the net, or the earlier taxes.
fn raw_charge(charge: &Charge, base: Decimal, line: &TaxLine) -> Result<Decimal> {
    if has_formula(charge) {
        return xlarge_module_tax::published::formula_amount_of(
            charge.formula.as_deref().unwrap_or(""),
            base,
            line.qty,
            line.unit_price,
            charge.percent,
            xlarge_module_tax::published::ProductFacts {
                weight: line.weight,
                volume: line.volume,
                category: line.category,
            },
        );
    }
    let mut raw = percent_of(base, charge.percent)?;
    if !charge.per_unit.is_zero() {
        raw = formula::add(raw, formula::multiply(line.qty, charge.per_unit)?)?;
    }
    Ok(raw)
}

fn order_of(charges: &[Charge]) -> Vec<usize> {
    let mut indexes: Vec<usize> = (0..charges.len()).collect();
    indexes.sort_by(|&left, &right| {
        charges[left]
            .sequence
            .cmp(&charges[right].sequence)
            .then(left.cmp(&right))
    });
    indexes
}

fn earlier(charges: &[Charge], amounts: &[Decimal], sequence: i32) -> Result<Decimal> {
    let mut sum = Decimal::ZERO;
    for (charge, amount) in charges.iter().zip(amounts) {
        if charge.sequence < sequence {
            sum = formula::add(sum, *amount)?;
        }
    }
    Ok(sum)
}

/// Unrounded net and one unrounded amount per charge, in the charge's own order.
fn raw_line(line: &TaxLine, price: Price) -> Result<(Decimal, Vec<Decimal>)> {
    let gross_raw = price_of(line)?;
    let order = order_of(&line.charges);
    let on_net: Vec<usize> = order
        .iter()
        .copied()
        .filter(|&at| percent_on_net(&line.charges[at]))
        .collect();
    let mut rate_sum = Decimal::ZERO;
    if price == Price::Included {
        for at in &on_net {
            rate_sum = formula::add(
                rate_sum,
                formula::divide(line.charges[*at].percent, hundred())?,
            )?;
        }
    }
    let net_raw = if price == Price::Included && !rate_sum.is_zero() {
        formula::divide(gross_raw, formula::add(Decimal::ONE, rate_sum)?)?
    } else {
        gross_raw
    };
    let mut taxes = vec![Decimal::ZERO; line.charges.len()];
    if price == Price::Included {
        let mut allocated = Decimal::ZERO;
        for (nth, at) in on_net.iter().enumerate() {
            taxes[*at] = if nth + 1 == on_net.len() {
                formula::subtract(formula::subtract(gross_raw, net_raw)?, allocated)?
            } else {
                let piece = percent_of(net_raw, line.charges[*at].percent)?;
                allocated = formula::add(allocated, piece)?;
                piece
            };
        }
    }
    for at in order {
        let charge = &line.charges[at];
        if has_formula(charge) {
            let base = if charge.on_taxes {
                earlier(&line.charges, &taxes, charge.sequence)?
            } else {
                net_raw
            };
            taxes[at] = raw_charge(charge, base, line)?;
            continue;
        }
        if price == Price::Excluded && !charge.on_taxes {
            taxes[at] = percent_of(net_raw, charge.percent)?;
        }
        if charge.on_taxes {
            taxes[at] = percent_of(
                earlier(&line.charges, &taxes, charge.sequence)?,
                charge.percent,
            )?;
        }
        if !charge.per_unit.is_zero() {
            taxes[at] = formula::add(taxes[at], formula::multiply(line.qty, charge.per_unit)?)?;
        }
    }
    Ok((net_raw, taxes))
}

fn gross_of(net: Decimal, taxes: &[WorkedTax], places: u32) -> Result<Decimal> {
    let mut gross = net;
    for tax in taxes {
        if tax.group != WITHHOLDING {
            gross = formula::add(gross, tax.amount)?;
        }
    }
    gross.rescale(places);
    Ok(gross)
}

fn worked(line: &TaxLine, net: Decimal, amounts: &[Decimal], places: u32) -> Result<WorkedLine> {
    let mut taxes = Vec::with_capacity(line.charges.len());
    for (charge, amount) in line.charges.iter().zip(amounts) {
        taxes.push(WorkedTax {
            code: charge.code.clone(),
            group: charge.group.clone(),
            amount: *amount,
            parts: parts_of(*amount, &charge.slices, places)?,
        });
    }
    let gross = gross_of(net, &taxes, places)?;
    Ok(WorkedLine { net, taxes, gross })
}

/// Split one charge across its slices. Empty slices add nothing. The last
/// slice takes what rounding left, so the parts add up to the charge.
fn parts_of(amount: Decimal, slices: &[Slice], places: u32) -> Result<Vec<Part>> {
    if slices.is_empty() {
        return Ok(Vec::new());
    }
    let mut sum = Decimal::ZERO;
    for slice in slices {
        if slice.percent <= Decimal::ZERO
            || slice.percent > Decimal::from(100)
            || slice.account.trim().is_empty()
            || slice.tag.trim().is_empty()
        {
            return Err(AppError::new("invoice.tax_slices").on_field("slices"));
        }
        sum += slice.percent;
    }
    if sum != Decimal::from(100) {
        return Err(AppError::new("invoice.tax_slices").on_field("slices"));
    }
    let mut used = zero(places);
    let mut out = Vec::with_capacity(slices.len());
    for (at, slice) in slices.iter().enumerate() {
        let piece = if at + 1 == slices.len() {
            let mut last = formula::subtract(amount, used)?;
            last.rescale(places);
            last
        } else {
            let raw = formula::divide(
                formula::multiply(amount, slice.percent)?,
                Decimal::from(100),
            )?;
            let piece = round_to(raw, places);
            used = formula::add(used, piece)?;
            piece
        };
        out.push(Part {
            account: slice.account.trim().to_string(),
            tag: slice.tag.trim().to_string(),
            amount: piece,
        });
    }
    Ok(out)
}

/// Round the sum once. Every line but the last is rounded on its own; the
/// last takes the remainder, so the lines add up to the rounded sum.
fn absorb(raws: &[Decimal], places: u32) -> Result<Vec<Decimal>> {
    if raws.is_empty() {
        return Ok(Vec::new());
    }
    let mut total = Decimal::ZERO;
    for raw in raws {
        total = formula::add(total, *raw)?;
    }
    let total = round_to(total, places);
    let mut out = Vec::with_capacity(raws.len());
    let mut used = zero(places);
    for (at, raw) in raws.iter().enumerate() {
        if at + 1 == raws.len() {
            let mut last = formula::subtract(total, used)?;
            last.rescale(places);
            out.push(last);
        } else {
            let piece = round_to(*raw, places);
            used = formula::add(used, piece)?;
            out.push(piece);
        }
    }
    Ok(out)
}

/// Price included, rounded on this line. Percent taxes fill the rounded
/// price; the last of them is what remains. A fixed amount per unit is added
/// after that, and a tax on taxes uses the amounts already rounded.
fn included_line(line: &TaxLine, places: u32) -> Result<WorkedLine> {
    let gross_pay = round_to(price_of(line)?, places);
    let on_net: Vec<usize> = order_of(&line.charges)
        .into_iter()
        .filter(|&at| percent_on_net(&line.charges[at]))
        .collect();
    let mut rate_sum = Decimal::ZERO;
    for at in &on_net {
        rate_sum = formula::add(
            rate_sum,
            formula::divide(line.charges[*at].percent, hundred())?,
        )?;
    }
    let net = if rate_sum.is_zero() {
        gross_pay
    } else {
        round_to(
            formula::divide(gross_pay, formula::add(Decimal::ONE, rate_sum)?)?,
            places,
        )
    };
    let mut amounts = vec![zero(places); line.charges.len()];
    let mut allocated = zero(places);
    for (nth, at) in on_net.iter().enumerate() {
        amounts[*at] = if nth + 1 == on_net.len() {
            let mut last = formula::subtract(formula::subtract(gross_pay, net)?, allocated)?;
            last.rescale(places);
            last
        } else {
            let piece = round_to(percent_of(net, line.charges[*at].percent)?, places);
            allocated = formula::add(allocated, piece)?;
            piece
        };
    }
    for at in order_of(&line.charges) {
        let charge = &line.charges[at];
        if has_formula(charge) {
            let base = if charge.on_taxes {
                earlier(&line.charges, &amounts, charge.sequence)?
            } else {
                net
            };
            amounts[at] = round_to(raw_charge(charge, base, line)?, places);
            continue;
        }
        if charge.on_taxes {
            amounts[at] = round_to(
                percent_of(
                    earlier(&line.charges, &amounts, charge.sequence)?,
                    charge.percent,
                )?,
                places,
            );
        }
        if !charge.per_unit.is_zero() {
            amounts[at] = formula::add(
                amounts[at],
                round_to(formula::multiply(line.qty, charge.per_unit)?, places),
            )?;
            amounts[at].rescale(places);
        }
    }
    worked(line, net, &amounts, places)
}

/// Every line, in the same order.
pub fn compute(lines: &[TaxLine], policy: &Policy, places: u32) -> Result<Vec<WorkedLine>> {
    let mut raws = Vec::with_capacity(lines.len());
    for line in lines {
        raws.push(raw_line(line, policy.price)?);
    }
    if policy.round_at == RoundAt::Line {
        let mut out = Vec::with_capacity(lines.len());
        for (line, (net_raw, _)) in lines.iter().zip(raws) {
            if policy.price == Price::Included {
                out.push(included_line(line, places)?);
                continue;
            }
            let net = round_to(net_raw, places);
            let mut amounts = vec![zero(places); line.charges.len()];
            for at in order_of(&line.charges) {
                let charge = &line.charges[at];
                let base = if charge.on_taxes {
                    earlier(&line.charges, &amounts, charge.sequence)?
                } else {
                    net
                };
                amounts[at] = round_to(raw_charge(charge, base, line)?, places);
            }
            out.push(worked(line, net, &amounts, places)?);
        }
        return Ok(out);
    }
    let nets = absorb(
        &raws.iter().map(|(net, _)| *net).collect::<Vec<_>>(),
        places,
    )?;
    let widest = lines
        .iter()
        .map(|line| line.charges.len())
        .max()
        .unwrap_or(0);
    let mut amounts: Vec<Vec<Decimal>> = lines
        .iter()
        .map(|line| vec![zero(places); line.charges.len()])
        .collect();
    // A charge is a bucket of the lines that carry it, by its place on the
    // line. A line without that charge is not in the bucket, so the drift
    // stays on the last line that has it.
    for index in 0..widest {
        let present: Vec<(usize, Decimal)> = raws
            .iter()
            .enumerate()
            .filter(|(at, (_, taxes))| index < taxes.len() && index < lines[*at].charges.len())
            .map(|(at, (_, taxes))| (at, taxes[index]))
            .collect();
        let rounded = absorb(
            &present.iter().map(|(_, raw)| *raw).collect::<Vec<_>>(),
            places,
        )?;
        for (nth, (at, _)) in present.iter().enumerate() {
            amounts[*at][index] = rounded[nth];
        }
    }
    let mut out = Vec::with_capacity(lines.len());
    for (at, line) in lines.iter().enumerate() {
        out.push(worked(line, nets[at], &amounts[at], places)?);
    }
    Ok(out)
}

/// Today's KDV line: price excluded, one percent charge, rounded per line.
/// The same pair `sales::line_amounts` returns, including the currency's places.
pub fn kdv_line(
    qty: Decimal,
    unit_price: Decimal,
    discount: Decimal,
    rate: Decimal,
    places: u32,
) -> Result<(Decimal, Decimal)> {
    let worked = compute(
        &[TaxLine {
            qty,
            unit_price,
            discount,
            weight: Decimal::ZERO,
            volume: Decimal::ZERO,
            category: Decimal::ZERO,
            charges: vec![Charge {
                code: "kdv".into(),
                group: "kdv".into(),
                percent: rate,
                per_unit: Decimal::ZERO,
                sequence: 10,
                on_taxes: false,
                slices: Vec::new(),
                formula: None,
            }],
        }],
        &Policy::today(),
        places,
    )?;
    let line = &worked[0];
    Ok((line.net, line.of_group("kdv")))
}

/// A line whose VAT is a formula, rounded per line to the currency's places.
/// The same net as [`kdv_line`]. The VAT is the formula, half up, not the per cent.
pub fn formula_line(
    qty: Decimal,
    unit_price: Decimal,
    discount: Decimal,
    rate: Decimal,
    formula: &str,
    places: u32,
) -> Result<(Decimal, Decimal)> {
    formula_line_of(
        qty,
        unit_price,
        discount,
        rate,
        formula,
        places,
        LineFacts::zero(),
    )
}

/// [`formula_line`] with the product's weight, volume and category code.
pub fn formula_line_of(
    qty: Decimal,
    unit_price: Decimal,
    discount: Decimal,
    rate: Decimal,
    formula: &str,
    places: u32,
    facts: LineFacts,
) -> Result<(Decimal, Decimal)> {
    let worked = compute(
        &[TaxLine {
            qty,
            unit_price,
            discount,
            weight: facts.weight,
            volume: facts.volume,
            category: facts.category,
            charges: vec![Charge {
                code: "kdv".into(),
                group: "kdv".into(),
                percent: rate,
                per_unit: Decimal::ZERO,
                sequence: 10,
                on_taxes: false,
                slices: Vec::new(),
                formula: Some(formula.to_string()),
            }],
        }],
        &Policy::today(),
        places,
    )?;
    let line = &worked[0];
    Ok((line.net, line.of_group("kdv")))
}

/// The unit price `policy` must read for a line to come to what it comes to at
/// `before_tax`, a price with no tax in it: the net is the quantity times that
/// price and the VAT is the rate on that net, each at the currency's places.
///
/// A purchase price never includes the tax, whatever the workspace chose for
/// its own sales, so a line written from one is turned here, once, and then
/// read by the one arithmetic every line has. Where prices do not include the
/// tax, and for a rate that takes nothing out of a price (nought, or a
/// formula), it is the price as given.
pub fn price_from_before_tax(
    qty: Decimal,
    before_tax: Decimal,
    rate: Decimal,
    formula: Option<&str>,
    policy: &Policy,
    places: u32,
) -> Result<Decimal> {
    let charge = Charge {
        code: "kdv".into(),
        group: "kdv".into(),
        percent: rate,
        per_unit: Decimal::ZERO,
        sequence: 10,
        on_taxes: false,
        slices: Vec::new(),
        formula: formula.map(str::to_string),
    };
    if policy.price == Price::Excluded || !percent_on_net(&charge) || qty.is_zero() {
        return Ok(before_tax);
    }
    let (net, vat) = kdv_line(qty, before_tax, Decimal::ZERO, rate, places)?;
    let price = formula::divide(formula::add(net, vat)?, qty)?;
    // The price with the fewest places that still comes to both amounts,
    // wherever the document rounds: 40, and not a third that never ends.
    for short in places..price.scale() {
        let price = Rounding::HalfUp.apply(price, short);
        let mut same = true;
        for round_at in [RoundAt::Line, RoundAt::Total] {
            let line = TaxLine {
                qty,
                unit_price: price,
                discount: Decimal::ZERO,
                weight: Decimal::ZERO,
                volume: Decimal::ZERO,
                category: Decimal::ZERO,
                charges: vec![charge.clone()],
            };
            let policy = Policy {
                price: Price::Included,
                round_at,
            };
            let worked = &compute(&[line], &policy, places)?[0];
            same &= worked.net == net && worked.of_group("kdv") == vat;
        }
        if same {
            return Ok(price.normalize());
        }
    }
    Ok(price.normalize())
}

/// Withholding as a tax on the VAT already rounded: a fixed charge of that
/// VAT, then a percent of it. The percent is the fraction times 100.
pub fn withheld(vat: Decimal, fraction: Decimal, places: u32) -> Result<Decimal> {
    let percent = formula::multiply(fraction, hundred())?;
    let worked = compute(
        &[TaxLine {
            qty: Decimal::ONE,
            unit_price: Decimal::ZERO,
            discount: Decimal::ZERO,
            weight: Decimal::ZERO,
            volume: Decimal::ZERO,
            category: Decimal::ZERO,
            charges: vec![
                Charge {
                    code: "vat".into(),
                    group: "kdv".into(),
                    percent: Decimal::ZERO,
                    per_unit: vat,
                    sequence: 10,
                    on_taxes: false,
                    slices: Vec::new(),
                    formula: None,
                },
                Charge {
                    code: "withholding".into(),
                    group: WITHHOLDING.into(),
                    percent,
                    per_unit: Decimal::ZERO,
                    sequence: 20,
                    on_taxes: true,
                    slices: Vec::new(),
                    formula: None,
                },
            ],
        }],
        &Policy::today(),
        places,
    )?;
    Ok(worked[0].of_group(WITHHOLDING))
}

// ─────────────────────────── the workspace's choice ───────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
struct PolicyRow {
    price_included: bool,
    rounding: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaxPolicy {
    pub price_included: bool,
    pub rounding: String,
}

impl From<Policy> for TaxPolicy {
    fn from(policy: Policy) -> Self {
        Self {
            price_included: policy.price == Price::Included,
            rounding: match policy.round_at {
                RoundAt::Line => "line".into(),
                RoundAt::Total => "total".into(),
            },
        }
    }
}

impl TaxPolicy {
    fn parse(&self) -> Result<Policy> {
        let round_at = match self.rounding.as_str() {
            "line" => RoundAt::Line,
            "total" => RoundAt::Total,
            _ => return Err(AppError::new("invoice.tax_rounding").on_field("rounding")),
        };
        Ok(Policy {
            price: if self.price_included {
                Price::Included
            } else {
                Price::Excluded
            },
            round_at,
        })
    }
}

/// The policy a document is worked out with. No row means today's.
pub async fn policy(handle: &Handle) -> Result<Policy> {
    let mut response = handle
        .conn()
        .query(
            "SELECT price_included, rounding FROM type::record('invoice_tax_policy', 'workspace')",
        )
        .await
        .map_err(AppError::from)?;
    let found: Option<PolicyRow> = response.take(0).map_err(AppError::from)?;
    match found {
        Some(row) => TaxPolicy {
            price_included: row.price_included,
            rounding: row.rounding,
        }
        .parse(),
        None => Ok(Policy::today()),
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyChange {
    pub price_included: bool,
    pub rounding: String,
}

pub async fn set_policy(ctx: &Ctx, change: PolicyChange) -> Result<TaxPolicy> {
    let shown = TaxPolicy {
        price_included: change.price_included,
        rounding: change.rounding.trim().to_string(),
    };
    shown.parse()?;
    ctx.handle()
        .guarded(
            "UPSERT type::record('invoice_tax_policy', 'workspace') SET
                 price_included = $included, rounding = $rounding;",
        )
        .bind("included", shown.price_included)
        .bind("rounding", shown.rounding.clone())
        .run()
        .await?;
    Ok(shown)
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct TaxGroup {
    pub id: String,
    pub code: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewTaxGroup {
    pub code: String,
    pub name: String,
}

fn group_code(text: &str) -> Result<String> {
    let code = text.trim().to_ascii_uppercase();
    let ok = !code.is_empty()
        && code.len() <= 32
        && code
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || "._-".contains(ch))
        && code
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric());
    if ok {
        Ok(code)
    } else {
        Err(AppError::new("invoice.tax_group_code").on_field("code"))
    }
}

pub async fn add_group(ctx: &Ctx, input: NewTaxGroup) -> Result<TaxGroup> {
    let code = group_code(&input.code)?;
    let name = input.trim_name()?;
    let handle = ctx.handle();
    let mut response = handle
        .conn()
        .query("SELECT code FROM invoice_tax_group WHERE code = $code LIMIT 1")
        .bind(("code", code.clone()))
        .await
        .map_err(AppError::from)?;
    let existing: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    if !existing.is_empty() {
        return Err(AppError::conflict("invoice.tax_group_taken")
            .with("code", &code)
            .on_field("code"));
    }
    let id = ids::new_id();
    handle
        .guarded("CREATE type::record('invoice_tax_group', $id) SET code = $code, name = $name;")
        .bind("id", id.clone())
        .bind("code", code.clone())
        .bind("name", name.clone())
        .run()
        .await?;
    Ok(TaxGroup { id, code, name })
}

trait Named {
    fn trim_name(&self) -> Result<String>;
}

impl Named for NewTaxGroup {
    fn trim_name(&self) -> Result<String> {
        let name = self.name.trim().to_string();
        if name.is_empty() {
            Err(AppError::new("field.required").on_field("name"))
        } else {
            Ok(name)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xlarge_module_sales::published::line_amounts;

    fn d(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("a number")
    }

    fn charge(group: &str, percent: &str, per_unit: &str, sequence: i32, on_taxes: bool) -> Charge {
        Charge {
            code: group.into(),
            group: group.into(),
            percent: d(percent),
            per_unit: d(per_unit),
            sequence,
            on_taxes,
            slices: Vec::new(),
            formula: None,
        }
    }

    #[test]
    fn a_formula_replaces_the_percent_and_rounds_to_kurus() {
        let (net, vat) =
            formula_line(d("2"), d("10"), d("0"), d("20"), "base * 5 / 100", 2).expect("formula");
        assert_eq!(net, d("20.00"));
        // Twenty per cent of 20 would be 4. The formula is five per cent.
        assert_eq!(vat, d("1.00"));
        let (_, odd) =
            formula_line(d("1"), d("10"), d("0"), d("0"), "quantity * 1.005", 2).expect("half up");
        assert_eq!(odd, d("1.01"));
        let broken = formula_line(d("0"), d("10"), d("0"), d("0"), "1 / quantity", 2);
        // Quantity is checked before the engine on an invoice. Here the engine
        // names the failure.
        assert!(broken.is_err());
    }

    #[test]
    fn a_formula_reads_the_products_weight_volume_and_category() {
        let facts = LineFacts {
            weight: d("1.5"),
            volume: d("0.2"),
            category: d("4"),
        };
        let (net, vat) = formula_line_of(
            d("2"),
            d("10"),
            d("0"),
            d("0"),
            "weight * quantity + volume + category",
            2,
            facts,
        )
        .expect("facts");
        assert_eq!(net, d("20.00"));
        assert_eq!(vat, d("7.20"));
        let (_, none) =
            formula_line(d("2"), d("10"), d("0"), d("0"), "weight * 10", 2).expect("no product");
        assert_eq!(none, d("0.00"));
    }

    #[test]
    fn kdv_matches_todays_line() {
        for (qty, price, discount, rate) in [
            ("2", "100", "0", "20"),
            ("3", "10.01", "0", "18"),
            ("1", "10", "10", "20"),
            ("1", "1.05", "0", "10"),
        ] {
            let places = 2;
            let ours = kdv_line(d(qty), d(price), d(discount), d(rate), places).expect("ours");
            let theirs =
                line_amounts(d(qty), d(price), d(discount), d(rate), places).expect("theirs");
            assert_eq!(ours, theirs, "{qty} {price} {discount} {rate}");
        }
    }

    #[test]
    fn withholding_matches_half_up_of_the_vat() {
        let vat = d("5.41");
        let fraction = d("0.5");
        let got = withheld(vat, fraction, 2).expect("withheld");
        let mut old = Rounding::HalfUp.apply(formula::multiply(vat, fraction).expect("times"), 2);
        old.rescale(2);
        assert_eq!(got, old);
        assert_eq!(got, d("2.71"));
    }

    #[test]
    fn an_included_price_splits_into_net_and_vat() {
        let policy = Policy {
            price: Price::Included,
            round_at: RoundAt::Line,
        };
        let line = |price: &str| TaxLine {
            qty: Decimal::ONE,
            unit_price: d(price),
            discount: Decimal::ZERO,
            weight: Decimal::ZERO,
            volume: Decimal::ZERO,
            category: Decimal::ZERO,
            charges: vec![charge("kdv", "20", "0", 10, false)],
        };
        let at_120 = &compute(&[line("120")], &policy, 2).expect("120")[0];
        assert_eq!(
            (at_120.net, at_120.of_group("kdv"), at_120.gross),
            (d("100.00"), d("20.00"), d("120.00"))
        );
        let at_100 = &compute(&[line("100")], &policy, 2).expect("100")[0];
        assert_eq!(
            (at_100.net, at_100.of_group("kdv"), at_100.gross),
            (d("83.33"), d("16.67"), d("100.00"))
        );
    }

    /// A price before tax, turned for a policy that includes it, comes to the
    /// quantity times that price and the rate on it, wherever the document
    /// rounds: for a third, a price of four places, an odd rate, and a
    /// currency of no places or of three.
    #[test]
    fn a_price_before_tax_keeps_its_net_where_prices_include_the_tax() {
        let mut wrong = Vec::new();
        for places in [0, 2, 3] {
            for qty in ["1", "3", "7", "10", "0.125", "1234.567"] {
                for price in [
                    "0",
                    "0.01",
                    "0.3333",
                    "10",
                    "33.3333",
                    "43.333333",
                    "999.995",
                ] {
                    for rate in ["0", "0.01", "1", "10", "18.18", "20"] {
                        let wanted = kdv_line(d(qty), d(price), Decimal::ZERO, d(rate), places)
                            .expect("before tax");
                        for round_at in [RoundAt::Line, RoundAt::Total] {
                            let policy = Policy {
                                price: Price::Included,
                                round_at,
                            };
                            let turned = price_from_before_tax(
                                d(qty),
                                d(price),
                                d(rate),
                                None,
                                &policy,
                                places,
                            )
                            .expect("a price");
                            let line = TaxLine {
                                qty: d(qty),
                                unit_price: turned,
                                discount: Decimal::ZERO,
                                weight: Decimal::ZERO,
                                volume: Decimal::ZERO,
                                category: Decimal::ZERO,
                                charges: vec![charge("kdv", rate, "0", 10, false)],
                            };
                            let line = &compute(&[line], &policy, places).expect("read")[0];
                            let found = (line.net, line.of_group("kdv"));
                            if found != wanted {
                                wrong.push(format!(
                                    "{qty} at {price}, {rate}%, {places} places, {round_at:?}: \
                                     {turned} reads {found:?}, not {wanted:?}"
                                ));
                            }
                        }
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// The price with the fewest places is kept; and where the tax is not in
    /// the price, or is a formula or nought, the price stays as it was given.
    #[test]
    fn a_price_before_tax_is_turned_only_where_the_policy_takes_tax_out() {
        let included = Policy {
            price: Price::Included,
            round_at: RoundAt::Line,
        };
        let by_total = Policy {
            price: Price::Excluded,
            round_at: RoundAt::Total,
        };
        for (policy, rate, formula, wanted) in [
            (included, "20", None, "40"),
            (included, "20", Some(" "), "40"),
            (included, "20", Some("qty * 2"), "33.3333"),
            (included, "0", None, "33.3333"),
            (Policy::today(), "20", None, "33.3333"),
            (by_total, "20", None, "33.3333"),
        ] {
            let turned = price_from_before_tax(d("3"), d("33.3333"), d(rate), formula, &policy, 2)
                .expect("a price");
            assert_eq!(turned, d(wanted), "{policy:?} {rate} {formula:?}");
        }
    }

    #[test]
    fn a_fixed_amount_per_unit_is_added_on_top() {
        let included = Policy {
            price: Price::Included,
            round_at: RoundAt::Line,
        };
        let line = TaxLine {
            qty: d("2"),
            unit_price: d("120"),
            discount: Decimal::ZERO,
            weight: Decimal::ZERO,
            volume: Decimal::ZERO,
            category: Decimal::ZERO,
            charges: vec![
                charge("kdv", "20", "0", 10, false),
                charge("otv", "0", "1", 15, false),
            ],
        };
        let worked = &compute(&[line], &included, 2).expect("included")[0];
        assert_eq!(worked.net, d("200.00"));
        assert_eq!(worked.of_group("kdv"), d("40.00"));
        assert_eq!(worked.of_group("otv"), d("2.00"));
        assert_eq!(worked.gross, d("242.00"));
    }

    #[test]
    fn a_tax_computed_on_an_earlier_tax_uses_that_tax() {
        let line = TaxLine {
            qty: Decimal::ONE,
            unit_price: d("100"),
            discount: Decimal::ZERO,
            weight: Decimal::ZERO,
            volume: Decimal::ZERO,
            category: Decimal::ZERO,
            charges: vec![
                charge("kdv", "20", "0", 10, false),
                charge("withholding", "50", "0", 20, true),
            ],
        };
        let worked = &compute(&[line], &Policy::today(), 2).expect("on tax")[0];
        assert_eq!(worked.of_group("kdv"), d("20.00"));
        assert_eq!(worked.of_group("withholding"), d("10.00"));
        assert_eq!(worked.gross, d("120.00"));
    }

    #[test]
    fn rounding_per_total_leaves_the_drift_on_the_last_line() {
        let policy = Policy {
            price: Price::Excluded,
            round_at: RoundAt::Total,
        };
        let one = TaxLine {
            qty: Decimal::ONE,
            unit_price: d("1.05"),
            discount: Decimal::ZERO,
            weight: Decimal::ZERO,
            volume: Decimal::ZERO,
            category: Decimal::ZERO,
            charges: vec![charge("kdv", "10", "0", 10, false)],
        };
        let worked = compute(&[one.clone(), one], &policy, 2).expect("total");
        assert_eq!(worked[0].of_group("kdv"), d("0.11"));
        assert_eq!(worked[1].of_group("kdv"), d("0.10"));
        assert_eq!(
            worked[0].of_group("kdv") + worked[1].of_group("kdv"),
            d("0.21")
        );
    }

    #[test]
    fn slices_split_a_charge_and_refuse_shares_that_do_not_add_to_100() {
        let mut split = charge("kdv", "20", "0", 10, false);
        split.slices = vec![
            Slice {
                account: "391".into(),
                tag: "KDV".into(),
                percent: d("70"),
            },
            Slice {
                account: "391.01".into(),
                tag: "KDV".into(),
                percent: d("30"),
            },
        ];
        let line = |charges| TaxLine {
            qty: Decimal::ONE,
            unit_price: d("100"),
            discount: Decimal::ZERO,
            weight: Decimal::ZERO,
            volume: Decimal::ZERO,
            category: Decimal::ZERO,
            charges,
        };
        let worked = &compute(&[line(vec![split])], &Policy::today(), 2).expect("split")[0];
        assert_eq!(
            (worked.net, worked.of_group("kdv"), worked.gross),
            (d("100.00"), d("20.00"), d("120.00"))
        );
        assert_eq!(
            worked.taxes[0].parts,
            vec![
                Part {
                    account: "391".into(),
                    tag: "KDV".into(),
                    amount: d("14.00"),
                },
                Part {
                    account: "391.01".into(),
                    tag: "KDV".into(),
                    amount: d("6.00"),
                },
            ]
        );

        let plain = &compute(
            &[line(vec![charge("kdv", "20", "0", 10, false)])],
            &Policy::today(),
            2,
        )
        .expect("plain")[0];
        assert!(plain.taxes[0].parts.is_empty());
        assert_eq!(plain.of_group("kdv"), d("20.00"));

        let mut short = charge("kdv", "20", "0", 10, false);
        short.slices = vec![
            Slice {
                account: "391".into(),
                tag: "KDV".into(),
                percent: d("70"),
            },
            Slice {
                account: "391.01".into(),
                tag: "KDV".into(),
                percent: d("20"),
            },
        ];
        let refused = compute(&[line(vec![short])], &Policy::today(), 2).expect_err("not 100");
        assert_eq!(refused.code, "invoice.tax_slices");
        assert_eq!(refused.field.as_deref(), Some("slices"));
    }
}
