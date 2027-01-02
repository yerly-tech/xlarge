//! A received Peppol invoice lands as a supplier invoice draft, and the
//! `account_peppol` rows carry the participant ids (spec 192, group G).

use std::future::Future;
use std::pin::Pin;
use std::sync::{LazyLock, Mutex};

use xlarge_module_edocument::network::{self, Answering};
use xlarge_module_edocument::peppol::{
    self, AccessPoint, Document, Participant, Received, Response, ResponseMessage, Sent,
};
use xlarge_module_invoice::files::{self, Kind};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct Fake;

static FAKE: Fake = Fake;

const INVOICE: &str = r#"<Invoice><cbc:ID>PP-1</cbc:ID><cbc:UUID>uuid-pp-1</cbc:UUID><cbc:IssueDate>2026-11-16</cbc:IssueDate><cbc:DocumentCurrencyCode>EUR</cbc:DocumentCurrencyCode><cbc:TaxExclusiveAmount>100.00</cbc:TaxExclusiveAmount><cbc:TaxAmount>20.00</cbc:TaxAmount><cac:AccountingSupplierParty><cbc:RegistrationName>Acme GmbH</cbc:RegistrationName><cac:PartyTaxScheme><cbc:CompanyID>DE123</cbc:CompanyID></cac:PartyTaxScheme></cac:AccountingSupplierParty><cac:InvoiceLine><cbc:ID>1</cbc:ID><cbc:InvoicedQuantity>2</cbc:InvoicedQuantity><cbc:LineExtensionAmount>100.00</cbc:LineExtensionAmount><cbc:TaxAmount>20.00</cbc:TaxAmount><cac:Item><cbc:Name>A chair</cbc:Name></cac:Item></cac:InvoiceLine></Invoice>"#;

impl AccessPoint for Fake {
    fn send<'a>(
        &'a self,
        _document: &'a Document,
    ) -> Pin<Box<dyn Future<Output = Result<Sent>> + Send + 'a>> {
        Box::pin(async {
            Ok(Sent {
                id: "AP-1".into(),
                state: "sent".into(),
            })
        })
    }

    fn receive<'a>(
        &'a self,
        receiver: &'a Participant,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Received>>> + Send + 'a>> {
        Box::pin(async move {
            let waiting: Vec<Received> = WAITING
                .lock()
                .expect("waiting")
                .iter()
                .filter(|one| one.receiver == *receiver)
                .cloned()
                .collect();
            if !waiting.is_empty() {
                return Ok(waiting);
            }
            if receiver.id == TWO_COMPANIES {
                return Ok(vec![
                    addressed("T-FIRST", crate::company::FIRST_NUMBER, receiver),
                    addressed("T-SOUTH", crate::company::SOUTH_NUMBER, receiver),
                    addressed("T-NOBODY", "9999999999", receiver),
                ]);
            }
            if [IN_THE_PRICE, ON_THE_LINE].contains(&receiver.id.as_str()) {
                return Ok(vec![Received {
                    payload: discounted(receiver.id == ON_THE_LINE).into_bytes(),
                    ..addressed("D-1", "1111111111", receiver)
                }]);
            }
            Ok(vec![Received {
                id: "R-1".into(),
                sender: Participant {
                    scheme: "0088".into(),
                    id: "8690000000017".into(),
                },
                receiver: receiver.clone(),
                document_type: "invoice".into(),
                payload: INVOICE.as_bytes().to_vec(),
                received_at: "2026-11-17T08:00:00Z".into(),
            }])
        })
    }

    fn respond<'a>(
        &'a self,
        document: &'a str,
        response: &'a Response,
    ) -> Pin<Box<dyn Future<Output = Result<ResponseMessage>> + Send + 'a>> {
        Box::pin(async move {
            ANSWERED.lock().expect("answers").push(document.to_string());
            Ok(ResponseMessage {
                document: document.to_string(),
                status: response.status().to_string(),
                reason: response.reason().map(str::to_string),
                at: "2026-11-17T09:00:00Z".into(),
            })
        })
    }

    fn responses<'a>(
        &'a self,
        document: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ResponseMessage>>> + Send + 'a>> {
        Box::pin(async move {
            Ok(vec![ResponseMessage {
                document: document.to_string(),
                status: "acknowledged".into(),
                reason: None,
                at: "2026-11-17T09:00:00Z".into(),
            }])
        })
    }
}

static WIRED: LazyLock<()> = LazyLock::new(|| peppol::wire(&FAKE));

/// The one fake of this binary, for its other tests.
pub(crate) fn wired() {
    LazyLock::force(&WIRED);
}

/// The participant whose documents are addressed to two companies.
pub(crate) const TWO_COMPANIES: &str = "two-companies";

/// The participants who are sent our own invoice with a discount: in the line's
/// price, as we write it, and as an amount on the line.
pub(crate) const IN_THE_PRICE: &str = "in-the-price";
pub(crate) const ON_THE_LINE: &str = "on-the-line";

fn discounted(on_the_line: bool) -> String {
    let (invoice, seller) = super::incoming::discounted();
    let xml = files::document(&invoice, &seller, None, None, Kind::Peppol);
    let (price, full) = (">100.00</cbc:PriceAmount>", ">125.00</cbc:PriceAmount>");
    assert!(xml.contains(price), "{xml}");
    if !on_the_line {
        return xml;
    }
    xml.replace(price, full).replace(
        "<cac:Item>",
        r#"<cac:AllowanceCharge><cbc:ChargeIndicator>false</cbc:ChargeIndicator><cbc:AllowanceChargeReason>Discount</cbc:AllowanceChargeReason><cbc:Amount currencyID="TRY">250.00</cbc:Amount></cac:AllowanceCharge><cac:Item>"#,
    )
}

/// What waits at the network for a test's own participant.
static WAITING: Mutex<Vec<Received>> = Mutex::new(Vec::new());

/// Put documents at the network, each for the receiver it names.
pub(crate) fn waits(documents: Vec<Received>) {
    wired();
    WAITING.lock().expect("waiting").extend(documents);
}

static ANSWERED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Whether the network was told anything about this document.
pub(crate) fn answered(document: &str) -> bool {
    ANSWERED
        .lock()
        .expect("answers")
        .iter()
        .any(|told| told == document)
}

/// `INVOICE` under this id, addressed to the buyer with this tax number.
fn addressed(id: &str, buyer: &str, receiver: &Participant) -> Received {
    let party = format!(
        "<cac:AccountingCustomerParty><cac:PartyTaxScheme><cbc:CompanyID>{buyer}</cbc:CompanyID></cac:PartyTaxScheme></cac:AccountingCustomerParty><cac:InvoiceLine>"
    );
    Received {
        id: id.into(),
        sender: Participant {
            scheme: "0088".into(),
            id: "8690000000017".into(),
        },
        receiver: receiver.clone(),
        document_type: "invoice".into(),
        payload: INVOICE
            .replace("uuid-pp-1", id)
            .replace("PP-1", id)
            .replace("<cac:InvoiceLine>", &party)
            .into_bytes(),
        received_at: "2026-11-17T08:00:00Z".into(),
    }
}

pub(crate) async fn ready() -> Result<xlarge_platform::db::Handle> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    xlarge_platform::identity::migrate(&handle).await?;
    xlarge_module_edocument::migrate(&handle).await?;
    Ok(handle)
}

#[tokio::test]
async fn a_received_invoice_lands_as_a_supplier_invoice_draft() -> Result<()> {
    LazyLock::force(&WIRED);
    let handle = ready().await?;
    let receiver = Participant {
        scheme: "0088".into(),
        id: "8690000000024".into(),
    };
    let rows = network::receive_from(&handle, &receiver).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].direction, "received");
    assert_eq!(rows[0].sender_id, "8690000000017");
    assert_eq!(rows[0].receiver_id, "8690000000024");
    assert!(rows[0].draft.is_some());

    let drafts: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT supplier_name, number, net_kurus FROM edocument_draft")
        .await?
        .take(0)?;
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0]["supplier_name"], "Acme GmbH");
    assert_eq!(drafts[0]["number"], "PP-1");
    assert_eq!(drafts[0]["net_kurus"], 10_000);

    let screen = network::screen(&handle).await?;
    assert_eq!(screen.documents.len(), 1);
    assert_eq!(screen.documents[0].document_id, "R-1");

    let again = network::receive_from(&handle, &receiver).await?;
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].id, rows[0].id);
    let drafts_after: Vec<String> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM edocument_draft")
        .await?
        .take(0)?;
    assert_eq!(drafts_after.len(), 1, "{drafts_after:?}");
    let kept: Vec<String> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM account_peppol WHERE direction = 'received'")
        .await?
        .take(0)?;
    assert_eq!(kept.len(), 1, "{kept:?}");
    Ok(())
}

/// A second send of an invoice that already has a row does not call the
/// access point again. The row already kept is the answer.
#[tokio::test]
async fn sending_an_invoice_twice_returns_the_row_already_kept() -> Result<()> {
    LazyLock::force(&WIRED);
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_edocument::migrate(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "mia@example.com".into(),
            name: "Mia".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "mia@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    handle
        .conn()
        .query(
            "CREATE account_peppol SET
                 direction = 'sent', document_id = 'AP-kept',
                 sender_scheme = '0088', sender_id = '8690000000024',
                 receiver_scheme = '0088', receiver_id = '8690000000017',
                 document_type = 'invoice', state = 'sent', invoice = 'inv-kept'",
        )
        .await?
        .check()?;
    let row = network::send_invoice(&ctx, "inv-kept").await?;
    assert_eq!(row.document_id, "AP-kept");
    assert_eq!(row.state, "sent");
    let kept: Vec<String> = handle
        .conn()
        .query(
            "SELECT VALUE document_id FROM account_peppol
             WHERE invoice = 'inv-kept' AND direction = 'sent'",
        )
        .await?
        .take(0)?;
    assert_eq!(kept, vec!["AP-kept".to_string()]);
    Ok(())
}

#[tokio::test]
async fn a_responses_reason_is_kept_with_the_document() -> Result<()> {
    LazyLock::force(&WIRED);
    let handle = ready().await?;
    let receiver = Participant {
        scheme: "0088".into(),
        id: "8690000000024".into(),
    };
    network::receive_from(&handle, &receiver).await?;
    let answers = network::receive_responses(&handle, "R-1").await?;
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].status, "acknowledged");
    assert_eq!(answers[0].direction, "received");
    let screen = network::screen(&handle).await?;
    assert_eq!(screen.responses.len(), 1);
    Ok(())
}

/// Answering a document moves the counter the module declares. The state
/// changes and the version moves with it.
#[tokio::test]
async fn answering_a_document_moves_its_version() -> Result<()> {
    LazyLock::force(&WIRED);
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_edocument::migrate(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "mia@example.com".into(),
            name: "Mia".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "mia@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let receiver = Participant {
        scheme: "0088".into(),
        id: "8690000000024".into(),
    };
    network::receive_from(ctx.handle(), &receiver).await?;
    let before = network::screen(ctx.handle()).await?;
    assert_eq!(before.documents[0].version, 1);
    network::respond(
        &ctx,
        Answering {
            document: "R-1".into(),
            status: "acknowledged".into(),
            reason: None,
        },
    )
    .await?;
    let after = network::screen(ctx.handle()).await?;
    assert_eq!(after.documents[0].state, "acknowledged");
    assert_eq!(after.documents[0].version, 2);
    Ok(())
}
