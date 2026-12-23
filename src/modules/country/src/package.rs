// turkish-on-purpose: The source authority and its list terminology keep their own names.
//! The Turkiye package (spec 186): the chart, the rates, the export
//! position, and the dated GİB istisna and tevkifat lists. The chart, the
//! rates and the position are the seeds that already exist. The codes are
//! the file this package carries.

use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;

/// The statements the ledger already computes from the journal. The package
/// names them. It does not add one.
pub const STATEMENTS: [&str; 5] = [
    "accounting.trial_balance",
    "accounting.balance_sheet",
    "accounting.income_statement",
    "accounting.partner_statement",
    "accounting.partner_balance",
];

/// What a load added. A module the workspace does not have is left alone:
/// a free plan can hold the country without the ledger.
pub struct Applied {
    pub chart_added: usize,
    pub chart_total: usize,
    pub taxes_added: usize,
    pub fiscal: bool,
    // turkish-on-purpose: The official list's own term is measured here.
    /// İstisna rows this load wrote. A code already there is not counted.
    pub exemptions_added: usize,
    /// Tevkifat rows this load wrote into the invoice table.
    pub withholdings_added: usize,
}

/// Load `tr`. A code, a rate or a position already there is left as it is.
pub async fn apply(handle: &Handle) -> Result<Applied> {
    let mut chart_added = 0;
    let mut chart_total = 0;
    if xlarge_platform::schema::definitions_version(handle, "accounting")
        .await?
        .is_some()
    {
        let loaded = xlarge_module_accounting::published::load_chart(
            handle,
            xlarge_module_accounting::published::TEMPLATE,
        )
        .await?;
        chart_added = loaded.added;
        chart_total = loaded.total;
    }
    let mut taxes_added = 0;
    if xlarge_platform::schema::definitions_version(handle, "tax")
        .await?
        .is_some()
    {
        taxes_added = xlarge_module_tax::published::seed_rates(handle).await?;
    }
    let mut exemptions_added = 0;
    if xlarge_platform::schema::definitions_version(handle, "country")
        .await?
        .is_some()
    {
        exemptions_added = crate::gib::load_exemptions(handle).await?;
    }
    let mut fiscal = false;
    let mut withholdings_added = 0;
    if xlarge_platform::schema::definitions_version(handle, "invoice")
        .await?
        .is_some()
    {
        xlarge_module_invoice::published::ensure_export_position(handle).await?;
        fiscal = true;
        let rows: Vec<_> = crate::gib::list()
            .withholdings
            .iter()
            .map(|row| xlarge_module_invoice::published::WithholdingToLoad {
                code: row.code.clone(),
                name: row.name.clone(),
                fraction: row.fraction,
            })
            .collect();
        withholdings_added =
            xlarge_module_invoice::published::load_withholding_codes(handle, &rows).await?;
    }
    Ok(Applied {
        chart_added,
        chart_total,
        taxes_added,
        fiscal,
        exemptions_added,
        withholdings_added,
    })
}
