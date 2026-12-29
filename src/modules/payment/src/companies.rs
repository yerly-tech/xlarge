//! The company a payment from before schema version 16 is given (spec 189).

use std::collections::BTreeMap;

use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{of_records, reads_record};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// What a till names its payment's document by: this, and its sale. A kiosk
/// order paid before it was a sale goes by its own id there.
const OF_A_TILL: &str = "pos-sale:";

/// Give each payment that has no company its document's, and the workspace's
/// first where the document is gone or is every company's. Every document is
/// asked first, and the payments are written by one statement.
pub(crate) async fn give_old_payments_a_company(handle: &Handle) -> Result<()> {
    #[derive(Deserialize, SurrealValue)]
    struct Paid {
        kind: String,
        id: String,
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT document_kind AS kind, document_id AS id
             FROM payment_transaction WHERE company = NONE",
        )
        .await
        .map_err(AppError::from)?;
    let paid: Vec<Paid> = response.take(0).map_err(AppError::from)?;
    if paid.is_empty() {
        return Ok(());
    }
    let mut given = BTreeMap::new();
    for (kind, record, prefix) in [
        ("invoice", "invoice", ""),
        ("quote", "quote", ""),
        ("order", "sales_order", ""),
        ("cart", "pos_sale", OF_A_TILL),
    ] {
        let ids = paid
            .iter()
            .filter(|one| one.kind == kind)
            .filter_map(|one| one.id.strip_prefix(prefix).map(str::to_string))
            .collect();
        for (id, company) in of_records(handle, record, ids).await? {
            given.insert([kind, ":", prefix, &id].concat(), company);
        }
    }
    for one in paid.iter().filter(|one| one.kind == "cart") {
        let key = format!("cart:{}", one.id);
        if let Some(order) = one.id.strip_prefix(OF_A_TILL)
            && !given.contains_key(&key)
            && let Some(company) = reads_record(handle, "pos_guest_order", order)
                .await?
                .flatten()
        {
            given.insert(key, company);
        }
    }
    handle
        .guarded(
            "UPDATE payment_transaction SET
                 company = type::record('company',
                     $given[string::concat(document_kind, ':', document_id)] ?? 'the'),
                 version = version + 1
             WHERE company = NONE;",
        )
        .bind("given", serde_json::json!(given))
        .run()
        .await?;
    Ok(())
}
