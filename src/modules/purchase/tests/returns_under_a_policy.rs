//! Goods sent back to a supplier where the workspace's own prices include the
//! tax. A purchase price never does, so the return invoice, the books and the
//! shelf come to the same amounts whatever the workspace chose for its sales.

use rust_decimal::Decimal;
use xlarge_module_invoice::model::Invoice;
use xlarge_module_invoice::tax_engine::{self, PolicyChange};
use xlarge_module_purchase::{payments, returns, supplier_invoices};
use xlarge_platform::error::{AppError, Result};

use crate::rules::{
    World, balance_of, d, issued_at, post_due, posted_lines, ready, received_in, sending_back,
    sent_back_at, stock_cost_and_shelves, with_the_books,
};

/// Whether a price includes the tax, and where a document rounds: the
/// workspace's four choices, today's first.
const POLICIES: [(bool, &str); 4] = [
    (false, "line"),
    (false, "total"),
    (true, "line"),
    (true, "total"),
];

async fn policy(world: &World, (included, rounding): (bool, &str)) -> Result<()> {
    tax_engine::set_policy(
        &world.boss,
        PolicyChange {
            price_included: included,
            rounding: rounding.into(),
        },
    )
    .await
    .map(|_| ())
}

/// Goods received, billed or not, and sent back in one or more parts.
struct Case {
    qty: &'static str,
    price: &'static str,
    /// The supplier's bill: its net and its VAT.
    bill: Option<(&'static str, &'static str)>,
    /// What goes back: the quantity, and the net and the VAT of its invoice.
    back: &'static [(&'static str, &'static str, &'static str)],
    /// At the end: 153 and the shelves, 621, 320, 191 and 391, debits less
    /// credits.
    books: [&'static str; 5],
}

const CASES: &[Case] = &[
    // A dearer bill: whole, in part, and in two parts.
    Case {
        qty: "10",
        price: "10",
        bill: Some(("120", "24")),
        back: &[("10", "120", "24")],
        books: ["0", "0", "0", "24", "-24"],
    },
    Case {
        qty: "10",
        price: "10",
        bill: Some(("120", "24")),
        back: &[("4", "48", "9.60")],
        books: ["72", "0", "-86.40", "24", "-9.60"],
    },
    Case {
        qty: "10",
        price: "10",
        bill: Some(("120", "24")),
        back: &[("4", "48", "9.60"), ("6", "72", "14.40")],
        books: ["0", "0", "0", "24", "-24"],
    },
    // No bill yet: the supplier is owed the receipt and owes its return back.
    Case {
        qty: "10",
        price: "10",
        bill: None,
        back: &[("10", "100", "20")],
        books: ["0", "0", "20", "0", "-20"],
    },
    Case {
        qty: "10",
        price: "10",
        bill: None,
        back: &[("4", "40", "8")],
        books: ["60", "0", "-52", "0", "-8"],
    },
    Case {
        qty: "10",
        price: "10",
        bill: None,
        back: &[("4", "40", "8"), ("6", "60", "12")],
        books: ["0", "0", "20", "0", "-20"],
    },
    // A third that never ends, and a price of four places.
    Case {
        qty: "3",
        price: "33.3333",
        bill: Some(("130", "26")),
        back: &[("1", "43.33", "8.67"), ("2", "86.67", "17.33")],
        books: ["0", "0", "0", "26", "-26"],
    },
    // A bill that asks no VAT, and one whose VAT is not the line's rate.
    Case {
        qty: "10",
        price: "10",
        bill: Some(("120", "0")),
        back: &[("10", "120", "0")],
        books: ["0", "0", "0", "0", "0"],
    },
    Case {
        qty: "10",
        price: "10",
        bill: Some(("110", "20")),
        back: &[("10", "110", "20")],
        books: ["0", "0", "0", "20", "-20"],
    },
];

/// What the database itself works out for an invoice.
async fn total_of(world: &World, id: &str) -> Result<Decimal> {
    let total: Option<Decimal> = world
        .handle
        .conn()
        .query("SELECT VALUE total FROM type::record('invoice', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(total.expect("its total"))
}

/// Whether the e-invoice file says the invoice's net, VAT and gross.
async fn file_says(world: &World, invoice: &Invoice) -> Result<bool> {
    let seller = xlarge_module_invoice::identity::get(&world.handle).await?;
    let xml = xlarge_module_invoice::ubl::document(invoice, &seller);
    Ok([
        ("LineExtensionAmount", invoice.net),
        ("TaxAmount", invoice.vat),
        ("PayableAmount", invoice.net + invoice.vat),
    ]
    .iter()
    .all(|(tag, amount)| xml.contains(&format!("<cbc:{tag} currencyID=\"TRY\">{amount:.2}<"))))
}

/// The goods of each case go back under each policy. The return invoice is
/// what the supplier billed, or the order where nobody did, on the screen, in
/// the database, on its lines once issued and in its file; the stock account
/// ends at what the shelves are worth, and the supplier, the VAT and the cost
/// of goods hold the same amounts as where prices do not include the tax.
#[tokio::test]
async fn goods_sent_back_leave_the_books_as_they_leave_the_shelf_under_every_policy() -> Result<()>
{
    let mut wrong = Vec::new();
    for case in CASES {
        for chosen in POLICIES {
            let named = format!(
                "{chosen:?}: {} at {} billed {:?} back {:?}",
                case.qty, case.price, case.bill, case.back
            );
            let mut world = ready().await?;
            with_the_books(&mut world).await?;
            policy(&world, chosen).await?;
            let receipt = received_in(&world, "TRY", case.qty, case.price).await?;
            let bill = match case.bill {
                Some((net, vat)) => Some(bill_at(&world, &receipt, net, vat).await?),
                None => None,
            };
            for (qty, net, vat) in case.back {
                let back = returns::send_back(&world.buyer, sending_back(&receipt, qty)).await?;
                let id = back.invoice.expect("its invoice");
                let draft = xlarge_module_invoice::invoices::get(&world.handle, &id).await?;
                let in_the_database = total_of(&world, &id).await?;
                issued_at(&world, id.clone(), None).await?;
                let issued = xlarge_module_invoice::invoices::get(&world.handle, &id).await?;
                let wanted = (d(net), d(vat));
                if (draft.net, draft.vat) != wanted
                    || in_the_database != d(net) + d(vat)
                    || (issued.net, issued.vat) != wanted
                    || !file_says(&world, &issued).await?
                {
                    wrong.push(format!(
                        "{named}: {qty} went back at {} and {}, {in_the_database} in the database",
                        draft.net, draft.vat
                    ));
                }
            }
            let (stock, cost, shelves, _) = stock_cost_and_shelves(&world).await?;
            let mut books = vec![stock, cost];
            for account in ["320", "191", "391"] {
                books.push(balance_of(&world.handle, account).await?);
            }
            if books != case.books.map(d) || shelves != stock {
                wrong.push(format!(
                    "{named}: 153, 621, 320, 191 and 391 are {books:?}, not {:?}, \
                     and the shelves {shelves}",
                    case.books
                ));
            }
            // The bill's own count of what went back is the invoices' too.
            if let Some(bill) = bill {
                let open = payments::settled(&world.handle, &bill).await?.open;
                if open != -books[2] {
                    wrong.push(format!("{named}: {open} is open on the bill"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// The supplier's bill for the receipt's order, its VAT as the paper has it.
async fn bill_at(world: &World, receipt: &str, net: &str, vat: &str) -> Result<String> {
    let order: Option<String> = world
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(order_line.purchase_order)
             FROM type::record('purchase_receipt', $receipt)",
        )
        .bind(("receipt", receipt.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let bill = supplier_invoices::enter(
        &world.buyer,
        xlarge_module_purchase::model::NewSupplierInvoice {
            id: order.expect("its order"),
            number: "ABC2026000000123".into(),
            day: world.buyer.today().to_string(),
            net: Some(Some(d(net))),
            vat: Some(Some(d(vat))),
        },
    )
    .await?;
    Ok(bill.id)
}

/// Dollars bought at 30 and sent back at 40: the supplier owes 100 dollars and
/// their VAT back where prices include the tax too.
#[tokio::test]
async fn dollars_sent_back_are_the_same_where_prices_include_the_tax() -> Result<()> {
    for chosen in POLICIES {
        let mut world = ready().await?;
        with_the_books(&mut world).await?;
        policy(&world, chosen).await?;
        let receipt = received_in(&world, "USD", "10", "10").await?;
        let document = sent_back_at(&world, &receipt, "10", Some("40")).await?;
        let ran = post_due(&world).await?;
        assert!(ran.refused.is_empty(), "{:?}", ran.refused);
        assert_eq!(
            posted_lines(&world.handle, &document).await?,
            vec![
                (
                    "320".into(),
                    d("4800"),
                    d("0"),
                    Some(world.supplier.clone())
                ),
                ("153".into(), d("0"), d("3000"), None),
                ("391".into(), d("0"), d("800"), None),
                ("646".into(), d("0"), d("1000"), None),
            ],
            "{chosen:?}"
        );
        assert_eq!(balance_of(&world.handle, "153").await?, d("0"));
    }
    Ok(())
}
