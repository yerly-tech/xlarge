use super::{defaults, journal_of};

fn books(kind: &str) -> &'static str {
    match kind {
        "receipt.stock"
        | "supplier.vat"
        | "supplier.dearer"
        | "supplier.cheaper"
        | "supplier.debit"
        | "supplier.rounding.up"
        | "supplier.rounding.down"
        | "subcontract.fee"
        | "dropship.cost"
        | "intercompany.payment.bill" => "purchase",
        "counter.cash"
        | "counter.cash_back"
        | "counter.over"
        | "counter.short"
        | "supplier.payment.cash"
        | "supplier.payment.other"
        | "supplier.payment.cash_back"
        | "supplier.payment.other_back" => "cash",
        "counter.card"
        | "counter.card_back"
        | "counter.transfer"
        | "counter.transfer_back"
        | "expense.paid"
        | "supplier.payment.transfer"
        | "supplier.payment.card"
        | "supplier.payment.cheque"
        | "supplier.payment.transfer_back"
        | "supplier.payment.card_back"
        | "supplier.payment.cheque_back"
        | "intercompany.payment.out" => "bank",
        _ => "general",
    }
}

#[test]
fn every_posting_profile_kind_has_a_label() {
    for (kind, _) in defaults() {
        let code = format!("accounting.profile.{kind}");
        for language in xlarge_platform::i18n::LANGUAGES {
            let label = xlarge_platform::i18n::say_from(crate::dictionary, language, &code, &[]);
            assert!(
                !label.trim().is_empty() && label != code,
                "{language} has no label for {code}"
            );
        }
    }
}

#[test]
fn every_books_kind_chooses_its_journal() {
    for kind in xlarge_platform::books::kind::ALL {
        assert_eq!(journal_of(kind), books(kind), "{kind}");
    }
}

#[test]
fn an_invoice_a_payment_and_a_note_choose_theirs() {
    for profile in [
        "sale.home",
        "sale.abroad",
        "sale.rounding.up",
        "sale.rounding.down",
        "credit.price",
        "credit.price.abroad",
        "debit.note",
        "debit.note.abroad",
        "return.invoice",
        "return.slip",
    ] {
        assert_eq!(journal_of(profile), "sales", "{profile}");
    }
    assert_eq!(journal_of("payment.cash"), "cash");
    assert_eq!(journal_of("payment.other"), "cash");
    assert_eq!(journal_of("payment.transfer"), "bank");
    assert_eq!(journal_of("payment.card"), "bank");
    assert_eq!(journal_of("payment.cheque"), "bank");
    assert_eq!(journal_of("fx.gain"), "bank");
    assert_eq!(journal_of("fx.loss"), "bank");
    assert_eq!(journal_of("return.supplier"), "purchase");
    assert_eq!(journal_of("expense.claim"), "general");
    assert_eq!(journal_of("delivery.cost"), "general");
    assert_eq!(journal_of("payroll.closed"), "general");
}
