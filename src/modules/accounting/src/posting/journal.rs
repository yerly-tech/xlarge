/// Which journal a document's posting belongs to. The profile is the document
/// kind (`sale.home`, `receipt.stock`, `payment.cash`). A kind the books do
/// not name stays on the general journal, with the entries written by hand.
pub(crate) fn journal_of(profile: &str) -> &'static str {
    const CASH: &[&str] = &[
        "payment.cash",
        "payment.other",
        "supplier.payment.cash",
        "supplier.payment.other",
        "supplier.payment.cash_back",
        "supplier.payment.other_back",
        "counter.cash",
        "counter.cash_back",
        "counter.over",
        "counter.short",
    ];
    const BANK: &[&str] = &[
        "payment.transfer",
        "payment.card",
        "payment.cheque",
        "supplier.payment.transfer",
        "supplier.payment.card",
        "supplier.payment.cheque",
        "supplier.payment.transfer_back",
        "supplier.payment.card_back",
        "supplier.payment.cheque_back",
        "counter.card",
        "counter.card_back",
        "counter.transfer",
        "counter.transfer_back",
        "fx.gain",
        "fx.loss",
        "expense.paid",
        "intercompany.payment.out",
    ];
    const PURCHASE: &[&str] = &[
        "return.supplier",
        "receipt.stock",
        "supplier.vat",
        "supplier.dearer",
        "supplier.cheaper",
        "supplier.debit",
        "supplier.rounding.up",
        "supplier.rounding.down",
        "subcontract.fee",
        "dropship.cost",
        "intercompany.payment.bill",
    ];
    if CASH.contains(&profile) {
        return "cash";
    }
    if BANK.contains(&profile) {
        return "bank";
    }
    if PURCHASE.contains(&profile) {
        return "purchase";
    }
    if profile.starts_with("sale.")
        || profile.starts_with("credit.price")
        || profile.starts_with("debit.note")
        || profile == "return.invoice"
        || profile == "return.slip"
    {
        return "sales";
    }
    "general"
}
