/// The profiles a workspace starts with (spec 027, the company's corrections):
/// the VAT of a return goes to 391 for the one who issues its invoice and to
/// 191 for the one who receives it. The accountant confirms (question 24);
/// if they say otherwise, only rows change.
/// A default profile line: its side, which amount, the account's code, and
/// whether it carries the partner.
pub(super) type DefaultLine = (&'static str, &'static str, &'static str, bool);

pub(super) fn defaults() -> Vec<(&'static str, Vec<DefaultLine>)> {
    // What the customer owes is the gross less the VAT they withhold. The
    // withheld line ships with no account: the workspace names one, and a
    // posting with a withheld amount and an empty account is refused (spec 163).
    let sale = |revenue: &'static str| {
        vec![
            ("debit", "owed", "120", true),
            ("debit", "withheld", "", false),
            ("credit", "net", revenue, false),
            ("credit", "vat", "391", false),
        ]
    };
    let counter = |into: &'static str| {
        vec![
            ("debit", "gross", into, false),
            ("credit", "net", "600", false),
            ("credit", "vat", "391", false),
        ]
    };
    let counter_back = |from: &'static str| {
        vec![
            ("debit", "net", "600", false),
            ("debit", "vat", "391", false),
            ("credit", "gross", from, false),
        ]
    };
    let paid = |into: &'static str| {
        vec![
            ("debit", "gross", into, false),
            ("credit", "gross", "120", true),
        ]
    };
    // A payment to a supplier (spec 142): 320 against the account the money
    // left. Voiding writes the opposite entry.
    let to_supplier = |from: &'static str| {
        vec![
            ("debit", "gross", "320", true),
            ("credit", "gross", from, false),
        ]
    };
    let to_supplier_back = |into: &'static str| {
        vec![
            ("debit", "gross", into, false),
            ("credit", "gross", "320", true),
        ]
    };
    vec![
        ("sale.home", sale("600")),
        ("sale.abroad", sale("601")),
        // A price credit note (spec 178). It reverses the revenue the sale
        // posted — 600 at home, 601 abroad — and the output VAT on 391.
        // Not 610 or 611: those are goods coming back, and this note has
        // no quantity, so stock does not move.
        (
            "credit.price",
            vec![
                ("debit", "net", "600", false),
                ("debit", "vat", "391", false),
                ("credit", "owed", "120", true),
            ],
        ),
        (
            "credit.price.abroad",
            vec![
                ("debit", "net", "601", false),
                ("debit", "vat", "391", false),
                ("credit", "owed", "120", true),
            ],
        ),
        // A price debit note (spec 178) adds the revenue and the output VAT
        // the same way a sale does. 600 at home, 601 abroad. Not a new
        // invoice of goods: the lines are amounts, so stock does not move.
        (
            "debit.note",
            vec![
                ("debit", "owed", "120", true),
                ("credit", "net", "600", false),
                ("credit", "vat", "391", false),
            ],
        ),
        (
            "debit.note.abroad",
            vec![
                ("debit", "owed", "120", true),
                ("credit", "net", "601", false),
                ("credit", "vat", "391", false),
            ],
        ),
        // Cash rounding (spec 178), posted apart from the sale so the
        // revenue and the output VAT stay the lines' own amounts. `*` is
        // the account the invoice copied from the setting.
        (
            "sale.rounding.up",
            vec![
                ("debit", "owed", "120", true),
                ("credit", "gross", OWN_ACCOUNT, false),
            ],
        ),
        (
            "sale.rounding.down",
            vec![
                ("debit", "gross", OWN_ACCOUNT, false),
                ("credit", "owed", "120", true),
            ],
        ),
        // A foreign-currency payment's realised difference (spec 178, A8).
        // The payment itself still clears the receivable at the invoice's
        // rate. This entry is the gap to the rate of the day the money
        // arrived: a gain on 646, a loss on 656, against the same cash
        // account the payment used (`*`).
        (
            "fx.gain",
            vec![
                ("debit", "gross", OWN_ACCOUNT, false),
                ("credit", "gross", "646", false),
            ],
        ),
        (
            "fx.loss",
            vec![
                ("debit", "gross", "656", false),
                ("credit", "gross", OWN_ACCOUNT, false),
            ],
        ),
        ("payment.cash", paid("100")),
        ("payment.transfer", paid("102")),
        ("payment.card", paid("102")),
        ("payment.cheque", paid("101")),
        ("payment.other", paid("100")),
        // A customer's return with their own invoice: their VAT is ours to deduct.
        (
            "return.invoice",
            vec![
                ("debit", "net", "610", false),
                ("debit", "vat", "191", false),
                ("credit", "owed", "120", true),
                ("credit", "withheld", "", false),
            ],
        ),
        // A consumer's return on an expense slip or a return form: the VAT we
        // calculated is corrected.
        (
            "return.slip",
            vec![
                ("debit", "net", "610", false),
                ("debit", "vat", "391", false),
                ("credit", "owed", "120", true),
                ("credit", "withheld", "", false),
            ],
        ),
        // Our IADE to a supplier: we issue it, so its VAT is calculated. 153
        // gives up what the goods took off the stock (`other`), at the rate
        // they came in at; the IADE is at the rate of its own day, and what
        // lies between the two is realised here: a gain on 646, a loss on
        // 656. In the workspace's own currency there is neither.
        (
            "return.supplier",
            vec![
                ("debit", "owed", "320", true),
                ("debit", "withheld", "", false),
                ("credit", "other", "153", false),
                ("credit", "vat", "391", false),
                ("credit", "gain", RATE_GAIN, false),
                ("debit", "loss", RATE_LOSS, false),
            ],
        ),
        // Goods delivered leave the shelf at the average of their moment:
        // the cost of what was sold, never 770 as the previous system posted
        // it (spec 079; the accountant's M5).
        (
            "delivery.cost",
            vec![
                ("debit", "gross", "621", false),
                ("credit", "gross", "153", false),
            ],
        ),
        // A customer's goods back on a shelf put their cost back.
        (
            "return.cost",
            vec![
                ("debit", "gross", "153", false),
                ("credit", "gross", "621", false),
            ],
        ),
        // A stocktake surplus, a shortage, and scrap (spec 143). The
        // accounts are rows: a later name changes the row, not this run.
        (
            "stocktake.surplus",
            vec![
                ("debit", "gross", "153", false),
                ("credit", "gross", "397", false),
            ],
        ),
        (
            "stocktake.shortage",
            vec![
                ("debit", "gross", "197", false),
                ("credit", "gross", "153", false),
            ],
        ),
        (
            "stock.scrap",
            vec![
                ("debit", "gross", "689", false),
                ("credit", "gross", "153", false),
            ],
        ),
        // Goods received, at what was paid without VAT, owed to the supplier;
        // their invoice adds its VAT and any difference in price.
        (
            "receipt.stock",
            vec![
                ("debit", "gross", "153", false),
                ("credit", "gross", "320", true),
            ],
        ),
        // The supplier's invoice: its VAT is ours to deduct, owed to them.
        (
            "supplier.vat",
            vec![
                ("debit", "gross", "191", false),
                ("credit", "gross", "320", true),
            ],
        ),
        // What it asks beyond what the goods were received at is what the
        // goods cost (153); what it asks below comes off them.
        (
            "supplier.dearer",
            vec![
                ("debit", "gross", "153", false),
                ("credit", "gross", "320", true),
            ],
        ),
        (
            "supplier.cheaper",
            vec![
                ("debit", "gross", "320", true),
                ("credit", "gross", "153", false),
            ],
        ),
        // A supplier's debit note is a further price difference and input VAT,
        // owed to the supplier as one balanced document (spec 200).
        (
            "supplier.debit",
            vec![
                ("debit", "net", "153", false),
                ("debit", "vat", "191", false),
                ("credit", "gross", "320", true),
            ],
        ),
        // The cash rounding on a supplier's invoice, posted apart from its
        // cost and VAT: the buyer's side of `sale.rounding`. `*` is the
        // account the invoice copied from the seller's setting.
        (
            "supplier.rounding.up",
            vec![
                ("debit", "gross", OWN_ACCOUNT, false),
                ("credit", "gross", "320", true),
            ],
        ),
        (
            "supplier.rounding.down",
            vec![
                ("debit", "gross", "320", true),
                ("credit", "gross", OWN_ACCOUNT, false),
            ],
        ),
        // A counter sale (spec 088): the money in the till, due from the
        // card's bank or in the bank by transfer (spec 178, A47), the revenue
        // and its VAT; reversed, the other way. A session closed over or short
        // posts the difference once against the count accounts (A46).
        ("counter.cash", counter("100")),
        ("counter.card", counter("108")),
        ("counter.transfer", counter("102")),
        ("counter.cash_back", counter_back("100")),
        ("counter.card_back", counter_back("108")),
        ("counter.transfer_back", counter_back("102")),
        (
            "counter.over",
            vec![
                ("debit", "gross", "100", false),
                ("credit", "gross", "397", false),
            ],
        ),
        (
            "counter.short",
            vec![
                ("debit", "gross", "197", false),
                ("credit", "gross", "100", false),
            ],
        ),
        // A service job's parts (spec 090): what the customer is charged for
        // is the cost of what was sold; what they are not, under warranty,
        // is the business's own expense. Put back, the other way.
        (
            "service.cost",
            vec![
                ("debit", "gross", "621", false),
                ("credit", "gross", "153", false),
            ],
        ),
        (
            "service.cost_back",
            vec![
                ("debit", "gross", "153", false),
                ("credit", "gross", "621", false),
            ],
        ),
        (
            "service.warranty",
            vec![
                ("debit", "gross", "770", false),
                ("credit", "gross", "153", false),
            ],
        ),
        (
            "service.warranty_back",
            vec![
                ("debit", "gross", "153", false),
                ("credit", "gross", "770", false),
            ],
        ),
        // Goods made (spec 092): their components leave 153 and come back on
        // the goods, so only what the operations added is an entry, into
        // stock against the costs it is provided from (the previous
        // system's pair).
        (
            "production.conversion",
            vec![
                ("debit", "gross", "153", false),
                ("credit", "gross", "373", false),
            ],
        ),
        // Taking the goods apart (spec 178, C22): the operations' cost goes
        // back, the reverse of the pair above. The components' moves carry
        // no value of their own.
        (
            "production.conversion_back",
            vec![
                ("debit", "gross", "373", false),
                ("credit", "gross", "153", false),
            ],
        ),
        // A repair's spare parts (spec 094), as a service job's: charged, the
        // cost of what was sold; under warranty, the business's own expense.
        (
            "repair.cost",
            vec![
                ("debit", "gross", "621", false),
                ("credit", "gross", "153", false),
            ],
        ),
        (
            "repair.cost_back",
            vec![
                ("debit", "gross", "153", false),
                ("credit", "gross", "621", false),
            ],
        ),
        (
            "repair.warranty",
            vec![
                ("debit", "gross", "770", false),
                ("credit", "gross", "153", false),
            ],
        ),
        (
            "repair.warranty_back",
            vec![
                ("debit", "gross", "153", false),
                ("credit", "gross", "770", false),
            ],
        ),
        // An expense claim (spec 113), one entry a category: its net to the
        // category's own account (`*`), its VAT to deduct, owed to the
        // person; paid, what was owed against the account it was paid from.
        (
            "expense.claim",
            vec![
                ("debit", "net", OWN_ACCOUNT, false),
                ("debit", "vat", "191", false),
                ("credit", "gross", "335", false),
            ],
        ),
        (
            "expense.paid",
            vec![
                ("debit", "gross", "335", false),
                ("credit", "gross", OWN_ACCOUNT, false),
            ],
        ),
        // A fixed asset's month of depreciation (spec 114): its category's
        // expense account against its accumulated depreciation.
        (
            "asset.depreciation",
            vec![
                ("debit", "gross", OWN_ACCOUNT, false),
                ("credit", "gross", OWN_CONTRA, false),
            ],
        ),
        // A subcontractor's fee for goods made from our components (spec
        // 117): onto the goods' worth, owed to the subcontractor.
        // TODO(spec 178 C27): withholding (tevkifat) on a subcontractor's
        // supplier bill stays out until the accountant says which account
        // it posts to. Do not add a withholding line.
        (
            "subcontract.fee",
            vec![
                ("debit", "gross", "153", false),
                ("credit", "gross", "320", true),
            ],
        ),
        // A dropship purchase (spec 178, C18): the supplier's invoice is the
        // cost of goods. The goods never entered the warehouse, so 153 is
        // not in this entry.
        (
            "dropship.cost",
            vec![
                ("debit", "gross", "621", false),
                ("credit", "gross", "320", true),
            ],
        ),
        // A month's payroll closed (spec 130): what the wages cost, the
        // employer's share with them, against the net owed to the people, the
        // tax withheld and the social security owed. The accountant may move
        // the expense to 720 or 730 where the people make goods.
        (
            "payroll.closed",
            vec![
                ("debit", "gross", "770", false),
                ("credit", "remainder", "335", false),
                ("credit", "vat", "360", false),
                ("credit", "other", "361", false),
            ],
        ),
        // Cash is 100, a transfer or a card is 102, a cheque given is 103
        // (never 101, which holds cheques received).
        ("supplier.payment.cash", to_supplier("100")),
        ("supplier.payment.transfer", to_supplier("102")),
        ("supplier.payment.card", to_supplier("102")),
        ("supplier.payment.cheque", to_supplier("103")),
        ("supplier.payment.other", to_supplier("100")),
        ("supplier.payment.cash_back", to_supplier_back("100")),
        ("supplier.payment.transfer_back", to_supplier_back("102")),
        ("supplier.payment.card_back", to_supplier_back("102")),
        ("supplier.payment.cheque_back", to_supplier_back("103")),
        ("supplier.payment.other_back", to_supplier_back("100")),
        // Company A pays company B's supplier from A's bank (spec 189). A
        // does not hold the supplier payable: 136 against A's own bank. B
        // pays the bill: 320 against the intercompany payable 336.
        (
            "intercompany.payment.out",
            vec![
                ("debit", "gross", "136", true),
                ("credit", "gross", OWN_ACCOUNT, false),
            ],
        ),
        (
            "intercompany.payment.bill",
            vec![
                ("debit", "gross", "320", true),
                ("credit", "gross", "336", false),
            ],
        ),
        // Uninvoiced fulfilled orders recognise only net revenue or expense.
        // The temporary accounts reverse on the first day of the next period.
        (
            "accrual.sale",
            vec![
                ("debit", "net", "181", false),
                ("credit", "net", "600", false),
            ],
        ),
        (
            "accrual.purchase",
            vec![
                ("debit", "net", "153", false),
                ("credit", "net", "381", false),
            ],
        ),
    ]
}

/// Where a supplier return's rate gain and loss go until the owner says
/// otherwise.
pub(super) const RATE_GAIN: &str = "646";
pub(super) const RATE_LOSS: &str = "656";

/// What a profile line names to post to the document's own account (spec
/// 113): an expense's category's, or the bank it was paid from.
pub const OWN_ACCOUNT: &str = "*";

/// What a profile line names to post to the document's other own account
/// (spec 114): an asset category's accumulated depreciation.
pub const OWN_CONTRA: &str = "**";
