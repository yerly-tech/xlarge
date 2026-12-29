//! Invoices and the workspace's fiscal identity as they cross the wire
//! (spec 020).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

fn autopost_off() -> String {
    "no".into()
}

/// An invoice's own fields, as the database keeps them.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct InvoiceRow {
    pub id: String,
    /// `EAR2026000000001`, once issued.
    pub number: Option<String>,
    /// `efatura`, `ticari`, `kamu`, `earsiv` or `export`, once issued.
    pub profile: Option<String>,
    /// A domestic sale recorded for later export (UBL-TR type IHRACKAYITLI).
    #[serde(default)]
    pub registered_export: bool,
    /// `draft`, `issued` or `cancelled`.
    pub state: String,
    /// Brought from another program (spec 164). The posting run leaves it alone.
    #[serde(default)]
    pub brought: bool,
    pub partner: String,
    pub sales_order: Option<String>,
    pub sales_order_code: Option<String>,
    pub currency: String,
    pub base_currency: String,
    /// The places its amounts are written to, kept from its currency.
    pub places: i64,
    /// Whose sale it is, by the address they sign in with.
    pub salesperson: Option<String>,
    pub rate: Option<Decimal>,
    pub rate_kind: Option<String>,
    pub rate_day: Option<String>,
    pub written_on: String,
    pub issued_on: Option<String>,
    pub payment_days: i64,
    pub due_on: String,
    /// The term copied onto this invoice, when one was applied (spec 178).
    #[serde(default)]
    pub payment_term: Option<String>,
    #[serde(default)]
    pub payment_term_name: Option<String>,
    #[serde(default)]
    pub payment_discount_percent: Option<Decimal>,
    #[serde(default)]
    pub payment_discount_days: Option<i64>,
    pub note: Option<String>,
    /// The cash-rounding plug, stored at issue. Nought when rounding is off.
    #[serde(default)]
    pub rounding: Decimal,
    /// The account that plug posts to, copied from the setting at issue.
    #[serde(default)]
    pub rounding_account: Option<String>,
    /// An Incoterms 2020 code, or none.
    #[serde(default)]
    pub incoterm: Option<String>,
    /// How an export travels, as UNECE Recommendation 19 numbers it, or none.
    #[serde(default)]
    pub transport_mode: Option<String>,
    /// What an invoice to a customer abroad sold: `goods`, a `service` or an
    /// `advance`, stored at issue. None at home, and on one issued before.
    #[serde(default)]
    pub sold_abroad: Option<String>,
    /// Which rules its e-invoice file was written to, stored at issue. None on
    /// a draft, and on an invoice issued before: that one keeps its old file.
    #[serde(default)]
    pub file_rules: Option<String>,
    /// `no` or `at_date`. A row from before the column reads as no (spec 196).
    #[serde(default = "autopost_off")]
    pub auto_post: String,
    /// The day the daily job posts this draft, when `auto_post` is `at_date`.
    #[serde(default)]
    pub post_on: Option<String>,
    /// Why the daily job left this draft, as the refusal's code and what the
    /// sentence names. None once it is issued.
    #[serde(default)]
    pub post_refused: Option<String>,
    #[serde(default)]
    pub post_refused_params: Option<std::collections::BTreeMap<String, String>>,
    pub customer_name: String,
    pub customer_tax_number: Option<String>,
    pub customer_tax_office: Option<String>,
    pub customer_address: Option<String>,
    pub customer_city: Option<String>,
    /// The customer's district, and a person's two names, copied at issue.
    #[serde(default)]
    pub customer_district: Option<String>,
    #[serde(default)]
    pub customer_first_name: Option<String>,
    #[serde(default)]
    pub customer_family_name: Option<String>,
    pub customer_country: String,
    pub customer_e_invoice: bool,
    pub cancelled_on: Option<String>,
    /// `sale`, or `return`: goods sent back to the supplier they were bought
    /// from, naming the supplier's own invoice (spec 025).
    pub kind: String,
    pub refers_to_number: Option<String>,
    pub refers_to_date: Option<String>,
    /// The IBAN its e-invoice files name, copied from the company's account
    /// when it was issued. None on a draft, and when
    /// the company had not exactly one account in this currency.
    #[serde(default)]
    pub seller_iban: Option<String>,
    /// The BIC copied beside that IBAN, when there was one.
    #[serde(default)]
    pub seller_bic: Option<String>,
    pub version: i64,
}

/// A line as the database keeps it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct LineRow {
    pub id: String,
    pub position: i64,
    /// The product's SKU, when the line names one.
    pub product: Option<String>,
    pub description: String,
    pub qty: Decimal,
    pub unit: Option<String>,
    pub unit_price: Decimal,
    pub discount: Decimal,
    pub vat_code: String,
    pub vat_rate: Decimal,
    pub exemption_code: Option<String>,
    /// The exemption in the dated list's words, copied at issue.
    #[serde(default)]
    pub exemption_reason: Option<String>,
    pub customs_code: Option<String>,
    /// A code from the withholding table, and the fraction copied onto the
    /// line when it was written. Both absent when the customer withholds nothing.
    pub withholding_code: Option<String>,
    pub withholding_fraction: Option<Decimal>,
    /// The declaration line this tax feeds, copied from the rate when the
    /// line was written. A label, not a form box. Absent when the rate names none.
    #[serde(default)]
    pub declaration_tag: Option<String>,
    /// The formula copied from the rate. Absent means the per cent is the VAT.
    #[serde(default)]
    pub vat_formula: Option<String>,
    /// `product` or `down_payment` (spec 191). A line written before the kind
    /// existed is a product line.
    #[serde(default = "product_line")]
    pub line_kind: String,
    /// The gross that was paid, signed. Empty on a product line, whose gross
    /// is worked out from the price.
    #[serde(default)]
    pub signed_gross: Option<Decimal>,
    /// The down-payment invoice a deduction line undoes.
    #[serde(default)]
    pub down_payment: Option<String>,
    /// The part of an order's loyalty discount taken off this line, in the
    /// currency's whole minor units (spec 200).
    #[serde(default)]
    pub loyalty_discount: i64,
}

fn product_line() -> String {
    "product".into()
}

/// A line and what it comes to.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    #[serde(flatten)]
    pub row: LineRow,
    /// The invoice's own currency, so a line shows dollars beside dollars.
    pub currency: String,
    pub net: Decimal,
    pub vat: Decimal,
    /// The VAT the customer withholds on this line. Nought when the line names no code.
    pub withheld: Decimal,
    pub gross: Decimal,
}

/// VAT at one rate, over what it was charged on.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VatShare {
    pub code: String,
    pub rate: Decimal,
    pub base: Decimal,
    pub vat: Decimal,
}

/// An invoice, its lines, its totals and what a screen may do with it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Invoice {
    #[serde(flatten)]
    pub row: InvoiceRow,
    pub lines: Vec<Line>,
    pub net: Decimal,
    pub vat: Decimal,
    /// The VAT the customer withholds, the sum of the lines. The amount owed
    /// is the gross less this (spec 163).
    pub withheld: Decimal,
    pub gross: Decimal,
    pub vat_by_rate: Vec<VatShare>,
    pub draft: bool,
    /// A draft whose customer and lines a person writes: not a return, whose
    /// are the purchase's (spec 025).
    pub editable: bool,
    /// A draft whose customer and currency a person corrects, or which they
    /// throw away: an advance's too, whose one line is the payment's.
    pub correctable: bool,
    pub issued: bool,
    /// What was paid and returned against it, what is still open — never
    /// below nought — and what came back past it, the customer's credit
    /// (spec 026).
    pub paid: Decimal,
    pub returned: Decimal,
    pub open: Decimal,
    pub credit: Decimal,
    /// `open`, `partly_paid` or `paid`, worked out (docs/invariants.md 375).
    pub payment_state: String,
    /// Issued with something still open: a payment may be recorded.
    pub payable: bool,
    pub payments: Vec<Payment>,
    pub returns: Vec<ReturnRow>,
    /// Installments of a payment term, worked out from what the invoice comes
    /// to. Absent when no term was applied.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terms: Option<PaymentSchedule>,
    /// Set when this invoice was just issued or cancelled and the other
    /// company's bill was already posted (spec 189). That bill stays as it was
    /// posted. Absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub intercompany_warning: Option<String>,
}

/// What a payment term comes to on one document (spec 178, A5).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaymentSchedule {
    pub name: String,
    pub payment_days: i64,
    pub due_on: String,
    pub lines: Vec<PaymentScheduleLine>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discount: Option<PaymentDiscount>,
}

/// One installment: its percentage, how many days after the document, the due
/// day that gives, and the amount in whole minor units.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct PaymentScheduleLine {
    pub percent: Decimal,
    pub days: i64,
    pub due_on: String,
    pub amount: Decimal,
}

/// An early-payment discount, such as 2 percent if paid within 10 days.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaymentDiscount {
    pub percent: Decimal,
    pub days: i64,
    pub until: String,
    pub amount: Decimal,
}

/// One installment of a term, as it is saved: a percentage and a number of days.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct PaymentInstallment {
    pub percent: Decimal,
    pub days: i64,
}

/// A row of the list.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct InvoiceSummary {
    pub id: String,
    pub number: Option<String>,
    pub customer_name: String,
    pub currency: String,
    pub state: String,
    pub profile: Option<String>,
    pub due_on: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewInvoice {
    /// The customer, by id.
    pub partner: String,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned_whole")]
    pub payment_days: Option<i64>,
    #[serde(default)]
    pub note: Option<String>,
}

/// A named payment term: net 30, 2/10 net 30, or installments (spec 178).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewPaymentTerm {
    pub name: String,
    #[serde(default)]
    pub discount_percent: Option<Decimal>,
    #[serde(default)]
    pub discount_days: Option<i64>,
    pub lines: Vec<PaymentInstallment>,
}

/// Copy a saved term onto a draft.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplyPaymentTerm {
    pub id: String,
    pub term: String,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InvoiceChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub partner: Option<String>,
    /// Whose sale it is, by the address they sign in with; an empty one
    /// clears it.
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub salesperson: Option<Option<String>>,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned_whole")]
    pub payment_days: Option<i64>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub note: Option<Option<String>>,
    /// A domestic sale recorded for later export. Left out, the flag stays.
    #[serde(default)]
    pub registered_export: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewLine {
    /// The invoice's id.
    pub id: String,
    /// The product's SKU; words alone when left out.
    #[serde(default)]
    pub product: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    pub qty: Decimal,
    #[serde(default)]
    pub unit: Option<String>,
    pub unit_price: Decimal,
    #[serde(default)]
    pub discount: Option<Decimal>,
    pub vat_code: String,
    /// A code from the withholding table. Left out, the line withholds nothing.
    /// The fraction is copied from the table; it is not typed here.
    #[serde(default)]
    pub withholding_code: Option<String>,
}

/// One code the withholding table holds. The table ships empty (spec 163).
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct WithholdingCode {
    pub code: String,
    pub name: String,
    pub fraction: Decimal,
}

/// Issue an invoice: in another currency, with the Central Bank's buying rate
/// of today typed in.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Issuing {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub rate: Option<Decimal>,
}

/// Opt a draft in to the daily job, or turn that off (spec 196).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Autopost {
    pub id: String,
    pub version: i64,
    /// `no` or `at_date`.
    pub auto_post: String,
    #[serde(default)]
    pub post_on: Option<String>,
}

/// Draft an invoice from a confirmed sales order.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FromOrder {
    pub sales_order: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct At {
    pub id: String,
    pub version: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InvoiceFilter {
    #[serde(default)]
    pub state: Option<String>,
}

/// The workspace's own fiscal identity.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Identity {
    pub legal_name: Option<String>,
    pub tax_number: Option<String>,
    pub tax_office: Option<String>,
    pub address: Option<String>,
    pub city: Option<String>,
    #[serde(default)]
    pub district: Option<String>,
    /// The two names of an owner whose tax number is a person's.
    #[serde(default)]
    pub first_name: Option<String>,
    #[serde(default)]
    pub family_name: Option<String>,
    pub efatura_letters: String,
    pub earsiv_letters: String,
    pub export_letters: String,
    /// Three letters the e-despatch series would start with. `EIR` until changed.
    pub eirsaliye_letters: String,
    /// The workspace switch. Ships off. This build still does not send.
    pub e_despatch: bool,
    pub version: i64,
}

/// The empty one a workspace starts with: nobody named, and the letters every
/// series begins with until they are changed.
impl Default for Identity {
    fn default() -> Self {
        Self {
            legal_name: None,
            tax_number: None,
            tax_office: None,
            address: None,
            city: None,
            district: None,
            first_name: None,
            family_name: None,
            efatura_letters: "EFT".into(),
            earsiv_letters: "EAR".into(),
            export_letters: "EXP".into(),
            eirsaliye_letters: "EIR".into(),
            e_despatch: false,
            version: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdentityChange {
    #[serde(default)]
    pub version: Option<i64>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub legal_name: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub tax_number: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub tax_office: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub address: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub city: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub district: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub first_name: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub family_name: Option<Option<String>>,
    #[serde(default)]
    pub efatura_letters: Option<String>,
    #[serde(default)]
    pub earsiv_letters: Option<String>,
    #[serde(default)]
    pub export_letters: Option<String>,
    #[serde(default)]
    pub eirsaliye_letters: Option<String>,
    #[serde(default)]
    pub e_despatch: Option<bool>,
}

/// What invoice keeps on a partner: whether it receives e-invoices, whether
/// it is marked as an e-despatch user, its tax office, and the country it is in.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct PartnerFiscal {
    pub id: String,
    pub e_invoice: bool,
    /// Set by hand. Ships off. This build does not look the partner up.
    pub e_despatch: bool,
    /// `temel`, `ticari` or `kamu`: the e-Fatura profile this partner takes
    /// when it receives e-invoices (spec 178).
    pub e_profile: String,
    pub tax_office: Option<String>,
    pub country: String,
    /// The fiscal position this partner names. None: one for the country,
    /// or the export position when the country is not TR (spec 178).
    pub fiscal_position: Option<String>,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartnerFiscalChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub e_invoice: Option<bool>,
    #[serde(default)]
    pub e_despatch: Option<bool>,
    #[serde(default)]
    pub e_profile: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub tax_office: Option<Option<String>>,
    #[serde(default)]
    pub country: Option<String>,
    /// The fiscal position's id. Missing leaves it. Present and empty clears it.
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub fiscal_position: Option<Option<String>>,
}

// ─────────────────────────── spec 026 ───────────────────────────

/// A payment against an invoice.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Payment {
    pub id: String,
    pub invoice: String,
    pub invoice_number: Option<String>,
    pub currency: String,
    pub paid_on: String,
    /// What was received. A refund never lowers it.
    pub amount: Decimal,
    /// What was given back of it, and what it still holds.
    pub refunded: Decimal,
    pub held: Decimal,
    /// `recorded`, `partly_refunded`, `refunded` or `voided`.
    pub state: String,
    /// `cash`, `transfer`, `card`, `cheque` or `other`.
    pub method: String,
    pub reference: Option<String>,
    pub recorded_by: String,
    pub voided_at: Option<String>,
    pub voided_by: Option<String>,
    pub void_reason: Option<String>,
    pub version: i64,
    /// Not voided: what it holds counts.
    pub live: bool,
    /// It may be voided as a mistake: it stands and nothing was given back.
    pub voidable: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewPayment {
    /// The invoice's id.
    pub id: String,
    pub paid_on: String,
    pub amount: Decimal,
    pub method: String,
    #[serde(default)]
    pub reference: Option<String>,
}

/// Void a payment or a return: the version read and why.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Voiding {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub void_reason: Option<String>,
}

/// A return's own fields.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ReturnRow {
    pub id: String,
    pub invoice: String,
    pub invoice_number: Option<String>,
    pub customer_name: String,
    pub currency: String,
    /// `return_invoice`, `expense_voucher` or `return_form`.
    pub document_kind: String,
    /// The customer's number on their return invoice, or the workspace's own.
    pub document_number: String,
    pub document_on: String,
    pub note: Option<String>,
    pub recorded_by: String,
    pub voided_at: Option<String>,
    pub voided_by: Option<String>,
    pub void_reason: Option<String>,
    pub version: i64,
    pub live: bool,
}

/// What came back of one invoice line.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ReturnLineRow {
    #[serde(skip_serializing)]
    pub(crate) allocated_net: Option<Decimal>,
    #[serde(skip_serializing)]
    pub(crate) allocated_vat: Option<Decimal>,
    #[serde(skip_serializing)]
    pub(crate) allocated_withheld: Option<Decimal>,
    pub id: String,
    /// The invoice's id.
    pub invoice: String,
    /// The invoice line's number.
    pub position: i64,
    pub description: String,
    pub qty: Decimal,
    pub unit: Option<String>,
    pub unit_price: Decimal,
    pub discount: Decimal,
    pub vat_code: String,
    pub vat_rate: Decimal,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReturnLine {
    #[serde(flatten)]
    pub row: ReturnLineRow,
    /// The return's currency, which is the invoice's own.
    pub currency: String,
    pub net: Decimal,
    pub vat: Decimal,
    /// The VAT the customer withheld on what came back: that part of the
    /// line's withholding.
    pub withheld: Decimal,
    pub gross: Decimal,
}

/// One invoice line, and how much of it may still come back.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Returnable {
    pub position: i64,
    pub description: String,
    pub unit: Option<String>,
    pub invoiced: Decimal,
    pub returned: Decimal,
    pub left: Decimal,
}

/// A return, its lines, what it comes to, and the invoice's lines beside it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Return {
    #[serde(flatten)]
    pub row: ReturnRow,
    pub lines: Vec<ReturnLine>,
    pub invoice_lines: Vec<Returnable>,
    pub net: Decimal,
    pub vat: Decimal,
    pub gross: Decimal,
    /// The workspace's own document, printed: an expense voucher or a return
    /// form.
    pub printable: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewReturn {
    /// The invoice's id.
    pub id: String,
    pub document_kind: String,
    /// The customer's return invoice number; the workspace's own documents
    /// take theirs from a series.
    #[serde(default)]
    pub document_number: Option<String>,
    pub document_on: String,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewReturnLine {
    /// The return's id.
    pub id: String,
    /// The invoice line's number.
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub position: i64,
    pub qty: Decimal,
}

/// One issued invoice on the receivables screen.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Receivable {
    pub id: String,
    pub number: Option<String>,
    pub partner: String,
    pub customer_name: String,
    pub currency: String,
    pub issued_on: Option<String>,
    pub due_on: String,
    /// Days past the due day; nought when not yet due.
    pub days_overdue: i64,
    pub gross: Decimal,
    /// VAT withheld on the invoice. The open amount is the gross less this.
    pub withheld: Decimal,
    pub paid: Decimal,
    pub returned: Decimal,
    pub open: Decimal,
    pub credit: Decimal,
    pub payment_state: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceivableFilter {
    /// `open` (the default) or `all`.
    #[serde(default)]
    pub show: Option<String>,
}

/// What the workspace owes a customer in one currency: returns past what was
/// open, which P6 pays back or sets against a later invoice.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Credit {
    pub id: String,
    pub customer_name: String,
    pub currency: String,
    pub credit: Decimal,
    /// The invoices it came from, by number.
    pub invoices: String,
}

/// One customer's open amount in one currency, by how long past due.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgingRow {
    pub id: String,
    pub customer_name: String,
    pub currency: String,
    pub not_due: Decimal,
    pub days_1_30: Decimal,
    pub days_31_60: Decimal,
    pub days_61_90: Decimal,
    pub over_90: Decimal,
    pub total: Decimal,
    pub credit: Decimal,
}

/// One salesperson's invoiced month.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Invoiced {
    pub person: String,
    pub name: String,
    pub invoices: i64,
    pub invoiced: Decimal,
    pub target: Option<Decimal>,
    pub reached: Option<Decimal>,
    pub commission_rate: Option<Decimal>,
    pub commission: Option<Decimal>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InvoicedMonth {
    pub month: String,
    pub currency: String,
    pub rows: Vec<Invoiced>,
    pub next_cursor: Option<String>,
}
