//! What a supplier's bill asks beyond or below the receipts it bills, put on
//! the stock value.
//!
//! The books put that difference on 153, so the goods on the shelf are worth
//! it too. It is spread over the billed receipts by what each was worth, in
//! whole minor units with the remainder on the last one, and each share is
//! added to the running value of the receipt's product as a landed cost's is:
//! whatever of it is still on the shelf carries the whole share. A share below
//! nought never takes the running value below nought, and an empty shelf
//! carries nothing: what the shelf cannot carry belongs to the goods that
//! already left, so it goes from 153 to the cost of goods in the same
//! transaction, and 153 and the valuation stay equal.

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use xlarge_platform::books;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// A receipt a bill covers, as the document that received it knows it.
#[derive(Debug, Clone)]
pub struct BilledReceipt {
    /// The document the goods arrived on: `receipt:<id>`.
    pub document: String,
    /// The product, by id, and the variant the goods were shelved on: none is
    /// the product's own shelf.
    pub product: String,
    pub variant: Option<String>,
    /// The shelf's code.
    pub place: String,
    pub qty: Decimal,
    /// What it was received at, in the workspace's currency.
    pub value: Decimal,
}

/// A bill whose total is not what its receipts were received at.
#[derive(Debug, Clone)]
pub struct BilledDifference {
    /// The bill as the books name it: `supplier_invoice:<id>`.
    pub bill: String,
    /// What a person reads it as: the supplier's number.
    pub reference: String,
    /// The company whose books the bill is in. A receipt whose shelf is gone
    /// is this company's.
    pub company: String,
    /// The day the books put the difference on.
    pub day: String,
    /// What the bill asks beyond the receipts; below nought when it asks less.
    pub difference: Decimal,
    /// The places of the workspace's currency.
    pub places: u32,
    pub receipts: Vec<BilledReceipt>,
}

/// The statement that puts a bill's difference on the stock value, not yet
/// run: the caller runs it in the transaction that writes the bill and tells
/// the books the difference, so neither is there without the other.
pub struct ValueShares {
    /// Every value is a parameter of `binds`.
    pub statement: String,
    /// The parameters of `statement`, named `$value_share…`, and the company
    /// wall's own.
    pub binds: Vec<(&'static str, serde_json::Value)>,
}

/// `difference` over the receipts by their value (by quantity when all of
/// them came in at nothing), to the minor unit.
fn spread(difference: Decimal, places: u32, receipts: &[BilledReceipt]) -> Result<Vec<Decimal>> {
    if difference.is_zero() {
        return Ok(vec![Decimal::ZERO; receipts.len()]);
    }
    let minor = Decimal::from(10u64.pow(places));
    let whole = (difference.abs() * minor)
        .to_i64()
        .ok_or_else(|| AppError::new("formula.overflow"))?;
    let priced = receipts.iter().any(|receipt| !receipt.value.is_zero());
    let weights: Vec<Decimal> = receipts
        .iter()
        .map(|receipt| if priced { receipt.value } else { receipt.qty })
        .collect();
    Ok(crate::landed::allocate(whole, &weights)?
        .into_iter()
        .map(|share| {
            let share = Decimal::new(share, places);
            if difference < Decimal::ZERO {
                -share
            } else {
                share
            }
        })
        .collect())
}

/// The statement of [`ValueShares`] for one bill.
pub fn billed(handle: &Handle, by: &str, bill: &BilledDifference) -> Result<ValueShares> {
    let rows: Vec<serde_json::Value> = spread(bill.difference, bill.places, &bill.receipts)?
        .into_iter()
        .zip(&bill.receipts)
        .filter(|(share, _)| !share.is_zero())
        .map(|(share, receipt)| {
            serde_json::json!({
                "document": receipt.document, "product": receipt.product,
                "variant": receipt.variant, "place": receipt.place,
                "share": share.to_string(),
            })
        })
        .collect();
    let (open, companies) = company::bound(handle);
    Ok(ValueShares {
        statement: statement(books::statement()),
        binds: vec![
            ("value_share_rows", rows.into()),
            ("value_share_bill", bill.bill.clone().into()),
            ("value_share_reference", bill.reference.clone().into()),
            ("value_share_company", bill.company.clone().into()),
            ("value_share_day", bill.day.clone().into()),
            ("value_share_by", by.into()),
            ("xl_open", open.into()),
            ("xl_companies", companies.into()),
        ],
    })
}

fn statement(books: &str) -> String {
    format!(
        "FOR $row IN $value_share_rows {{
             -- The company whose shelf the goods went onto, which is whose
             -- running value they are in. A person who is not in that company
             -- does not write its value.
             LET $shelf = (SELECT warehouse.company AS company FROM stock_location
                 WHERE code_key = fn::fold_key($row.place) LIMIT 1)[0];
             LET $share_company = IF $shelf = NONE
                 THEN type::record('company', $value_share_company)
                 ELSE $shelf.company ?? type::record('company', 'the') END;
             IF $xl_open = false AND record::id($share_company) NOT IN $xl_companies {{
                 THROW '{{\"code\":\"identity.not_in_company\",\"field\":\"company\"}}'
             }};
             LET $product = type::record('product', $row.product);
             LET $variant = IF ($row.variant ?? NONE) = NONE THEN NONE
                            ELSE type::record('product_variant', $row.variant) END;
             LET $cost_key = record::id($variant ?? $product);
             LET $cost = type::record('stock_cost',
                 IF record::id($share_company) = 'the' THEN $cost_key
                 ELSE $cost_key + ':' + record::id($share_company) END);
             -- The goods may have sold out since the bill's day.
             LET $prior = (SELECT * FROM stock_move_cost
                 WHERE product = $product AND variant = $variant AND company = $share_company
                   AND (moved_on = NONE OR moved_on <= $value_share_day){READ_AND}
                 ORDER BY moved_on DESC, at DESC, move DESC LIMIT 1)[0];
             LET $on_hand = $prior.on_hand_qty ?? 0dec;
             LET $worth = IF $cost.last_day <= $value_share_day THEN $cost.value ?? 0dec
                          ELSE $prior.on_hand_value ?? 0dec END;
             LET $share = type::decimal($row.share);
             -- What the shelf carries: nothing when it is empty, and a share
             -- below nought only down to nought.
             LET $carried = IF $on_hand <= 0dec THEN 0dec
                 ELSE IF $share >= 0dec THEN $share
                 ELSE IF $worth <= 0dec THEN 0dec
                 ELSE IF $worth + $share < 0dec THEN 0dec - $worth
                 ELSE $share END;
             CREATE stock_value_share SET
                 company = $share_company, product = $product, variant = $variant,
                 bill = $value_share_bill, document = $row.document,
                 reference = $value_share_reference, day = $value_share_day,
                 value = $carried, left_already = $share - $carried,
                 by = type::record('app_user', $value_share_by);
             IF $carried != 0dec {{
                 LET $charge_day = $value_share_day;
                 LET $move_company = $share_company;
                 {charge}
             }};
         }};
         LET $value_share_left = <decimal> math::sum(SELECT VALUE left_already
             FROM stock_value_share WHERE bill = $value_share_bill{READ_AND});
         -- The books put the whole difference on 153. What no shelf carries
         -- goes on to the cost of the goods that left, or comes off it.
         IF $value_share_left != 0dec {{
             LET $books_document = $value_share_bill + ':left';
             LET $books_kind = IF $value_share_left > 0dec
                 THEN '{dearer}' ELSE '{cheaper}' END;
             LET $books_day = $value_share_day;
             LET $books_reference = $value_share_reference;
             LET $books_company = $value_share_company;
             -- No customer's: which of them took the goods is not known.
             LET $books_partner = NONE;
             LET $books_lines = SELECT record::id(product) AS product,
                     product.sku AS sku, product.name AS name,
                     '0' AS qty, <string> math::abs(left_already) AS cost
                 FROM stock_value_share
                 WHERE bill = $value_share_bill AND left_already != 0dec{READ_AND};
             LET $books_amount = math::abs($value_share_left);
             {books};
         }}",
        charge = crate::actions::charge_costs(),
        dearer = books::kind::DELIVERY_COST,
        cheaper = books::kind::RETURN_COST,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("a number")
    }

    fn receipt(qty: &str, value: &str) -> BilledReceipt {
        BilledReceipt {
            document: "receipt:1".into(),
            product: "p".into(),
            variant: None,
            place: "STOCK".into(),
            qty: d(qty),
            value: d(value),
        }
    }

    #[test]
    fn a_difference_is_shared_by_value_and_sums_to_itself_either_way() {
        let thirds = [receipt("1", "10"), receipt("1", "10"), receipt("1", "10")];
        assert_eq!(
            spread(d("1.00"), 2, &thirds).expect("shares"),
            [d("0.33"), d("0.33"), d("0.34")]
        );
        assert_eq!(
            spread(d("-1.00"), 2, &thirds).expect("shares"),
            [d("-0.33"), d("-0.33"), d("-0.34")]
        );
        let unequal = [receipt("9", "100"), receipt("1", "300")];
        assert_eq!(
            spread(d("8"), 0, &unequal).expect("shares"),
            [d("2"), d("6")]
        );
    }

    #[test]
    fn receipts_at_nothing_share_by_quantity() {
        let free = [receipt("1", "0"), receipt("3", "0")];
        assert_eq!(
            spread(d("4.00"), 2, &free).expect("shares"),
            [d("1.00"), d("3.00")]
        );
    }
}
