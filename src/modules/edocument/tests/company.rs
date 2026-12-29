//! An e-document belongs to one company (spec 189): a sent one to its
//! invoice's, a received one to the company it is addressed to, a despatch
//! file to its delivery's. Two companies, one person in each, one in both and
//! the server.

use serde_json::{Value, json};
use xlarge_module_edocument::network;
use xlarge_module_edocument::peppol::Participant;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;

use crate::{gib, peppol};

const PASSWORD: &str = "a long enough password";
pub(crate) const FIRST_NUMBER: &str = "1111111114";
pub(crate) const SOUTH_NUMBER: &str = "2222222228";

struct World {
    gib: gib::World,
    registry: Registry,
    /// In `the`, the workspace's first company, and in no other.
    first: Ctx,
    /// In `south` and in no other.
    south: Ctx,
    /// In both, working in `the`.
    both: Ctx,
    server: Ctx,
}

async fn member(db: &Db, handle: &Handle, companies: &[&str]) -> Result<Ctx> {
    let email = format!("{}@acme.test", companies.join("-"));
    let user = identity::create_user(
        handle,
        NewUser {
            email: email.clone(),
            name: "Somebody".into(),
            role: Role::Owner,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    for company in companies {
        identity::add_company_member(handle, company, &user.id).await?;
    }
    let grant = identity::sign_in(handle, &email, PASSWORD).await?;
    // Works in the first one named, not the first by its id.
    handle
        .conn()
        .query(
            "UPDATE session SET current_company = type::record('company', $company)
             WHERE user = type::record('app_user', $user)",
        )
        .bind(("company", companies[0].to_string()))
        .bind(("user", user.id))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn rows(handle: &Handle, sql: &str) -> Result<Vec<Value>> {
    let mut response = handle.conn().query(sql).await.map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn done(handle: &Handle, sql: &str) -> Result<()> {
    handle
        .conn()
        .query(sql)
        .await
        .map_err(AppError::from)?
        .check()
        .map(|_| ())
        .map_err(AppError::from)
}

async fn world() -> Result<World> {
    peppol::wired();
    let (db, gib) = gib::ready_with_db().await?;
    done(
        &gib.handle,
        &format!(
            "UPDATE company:the SET tax_number = '{FIRST_NUMBER}';
             CREATE company:south SET name = 'South', tax_number = '{SOUTH_NUMBER}';"
        ),
    )
    .await?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_invoice::actions::definitions())?;
    registry.add(xlarge_module_edocument::actions::definitions())?;
    registry.about(xlarge_module_edocument::actions::SUBJECTS)?;
    registry.say_write_companies(&xlarge_module_edocument::actions::COMPANIES)?;
    Ok(World {
        registry,
        first: member(&db, &gib.handle, &["the"]).await?,
        south: member(&db, &gib.handle, &["south"]).await?,
        both: member(&db, &gib.handle, &["the", "south"]).await?,
        server: Ctx::system(&db, &Store::in_memory(), "acme").await?,
        gib,
    })
}

/// A UBL-TR invoice from a supplier, addressed to the buyer with this number.
fn addressed(number: &str, buyer: &str) -> String {
    let buyer = match buyer {
        "" => String::new(),
        tax => format!(
            r#"<cac:AccountingCustomerParty><cac:Party><cac:PartyIdentification><cbc:ID schemeID="VKN">{tax}</cbc:ID></cac:PartyIdentification></cac:Party></cac:AccountingCustomerParty>"#
        ),
    };
    format!(
        r#"<Invoice><cbc:CustomizationID>TR1.2</cbc:CustomizationID><cbc:ProfileID>TEMELFATURA</cbc:ProfileID><cbc:ID>{number}</cbc:ID><cbc:UUID>uuid-{number}</cbc:UUID><cbc:IssueDate>2026-09-30</cbc:IssueDate><cbc:InvoiceTypeCode>SATIS</cbc:InvoiceTypeCode><cac:AccountingSupplierParty><cac:Party><cac:PartyName><cbc:Name>Reagent Co</cbc:Name></cac:PartyName></cac:Party></cac:AccountingSupplierParty>{buyer}<cac:TaxTotal><cbc:TaxAmount currencyID="TRY">20.00</cbc:TaxAmount></cac:TaxTotal><cac:LegalMonetaryTotal><cbc:TaxExclusiveAmount currencyID="TRY">100.00</cbc:TaxExclusiveAmount></cac:LegalMonetaryTotal><cac:InvoiceLine><cbc:ID>1</cbc:ID><cbc:InvoicedQuantity unitCode="KGM">1</cbc:InvoicedQuantity><cbc:LineExtensionAmount currencyID="TRY">100.00</cbc:LineExtensionAmount><cac:Item><cbc:Name>Acid of {number}</cbc:Name></cac:Item></cac:InvoiceLine></Invoice>"#
    )
}

impl World {
    async fn asks(&self, who: &Ctx, action: &str, input: Value) -> Result<Value> {
        self.registry.call(who, action, input).await
    }

    /// The numbers of the drafts this person is shown.
    async fn listed(&self, who: &Ctx) -> Result<Vec<String>> {
        let page = self
            .asks(who, "edocument.list", json!({ "includeArchived": true }))
            .await?;
        Ok(page["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .map(|row| row["number"].as_str().expect("a number").to_string())
            .collect())
    }

    /// The network's ids of the Peppol documents this person is shown.
    async fn on_the_network(&self, who: &Ctx) -> Result<Vec<String>> {
        let screen = self.asks(who, "edocument.peppol", json!({})).await?;
        let mut ids: Vec<String> = screen["documents"]
            .as_array()
            .expect("documents")
            .iter()
            .map(|row| row["documentId"].as_str().expect("an id").to_string())
            .collect();
        ids.sort();
        Ok(ids)
    }

    /// What an answer says, its refusal included, with what was asked about
    /// taken out: two that read the same tell the asker the same.
    async fn said(&self, who: &Ctx, action: &str, input: Value, about: &str) -> String {
        let words = match self.asks(who, action, input).await {
            Ok(answer) => answer.to_string(),
            Err(err) => format!(
                "{} {} {:?} {:?}",
                err.status, err.code, err.field, err.params
            ),
        };
        words.replace(about, "*")
    }
}

/// A file goes to the company whose tax number it gives for the buyer, or to
/// the one it was read in. The lists, one draft and its lines, and every write
/// that names one stay in that company.
#[tokio::test]
async fn a_draft_is_the_company_s_the_file_is_addressed_to() -> Result<()> {
    let world = world().await?;
    let receive = async |who: &Ctx, number: &str, buyer: &str| {
        world
            .asks(
                who,
                "edocument.receive",
                json!({ "file": addressed(number, buyer) }),
            )
            .await
    };
    let of_first = receive(&world.first, "FIRST1", FIRST_NUMBER).await?;
    let of_south = receive(&world.both, "SOUTH1", SOUTH_NUMBER).await?;
    receive(&world.south, "SOUTH2", "").await?;
    receive(&world.south, "SOUTH3", "9999999999").await?;
    receive(&world.both, "FIRST2", "").await?;
    let refused = receive(&world.first, "SOUTH4", SOUTH_NUMBER)
        .await
        .expect_err("addressed to another company");
    assert_eq!(refused.code, "identity.not_in_company");

    assert_eq!(world.listed(&world.first).await?, ["FIRST1", "FIRST2"]);
    assert_eq!(
        world.listed(&world.south).await?,
        ["SOUTH1", "SOUTH2", "SOUTH3"]
    );
    for who in [&world.both, &world.server] {
        assert_eq!(world.listed(who).await?.len(), 5);
    }
    let shown = rows(
        &world.south.handle().company_read(),
        "SELECT VALUE number FROM edocument_draft ORDER BY number",
    )
    .await?;
    assert_eq!(shown, ["SOUTH1", "SOUTH2", "SOUTH3"]);

    let mut wrong = Vec::new();
    for (who, other) in [(&world.first, &of_south), (&world.south, &of_first)] {
        let id = other["id"].as_str().expect("an id");
        for (action, rest) in [
            ("edocument.get", json!({})),
            ("edocument.archive", json!({ "version": 1 })),
            ("edocument.restore", json!({ "version": 1 })),
            (
                "edocument.confirm",
                json!({ "version": 1, "orderId": "01NOORDER" }),
            ),
        ] {
            let mut theirs = rest.clone();
            theirs["id"] = json!(id);
            let mut nobodys = rest;
            nobodys["id"] = json!("01NOTHERE");
            let theirs = world.said(who, action, theirs, id).await;
            let nobodys = world.said(who, action, nobodys, "01NOTHERE").await;
            if theirs != nobodys {
                wrong.push(format!("{action}: {theirs}, and not {nobodys}"));
            }
        }
        let lines = xlarge_module_edocument::actions::lines(who.handle(), id).await?;
        if !lines.is_empty() {
            wrong.push(format!("the lines of {id} are shown"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    for who in [&world.south, &world.both, &world.server] {
        let got = world
            .asks(who, "edocument.get", json!({ "id": of_south["id"] }))
            .await?;
        assert_eq!(got["lines"][0]["name"], "Acid of SOUTH1");
        assert_eq!(got["version"], 1);
    }
    Ok(())
}

/// The network hands over everything addressed to the workspace. Each document
/// is kept in its own company whoever asked, and only its people see it,
/// answer it or read what was answered.
#[tokio::test]
async fn a_peppol_document_is_the_company_s_it_is_addressed_to() -> Result<()> {
    let world = world().await?;
    let everybody = Participant {
        scheme: "0088".into(),
        id: peppol::TWO_COMPANIES.into(),
    };
    let ids = |rows: Vec<network::Row>| -> Vec<String> {
        rows.into_iter().map(|row| row.document_id).collect()
    };
    let received = network::receive_from(world.south.handle(), &everybody).await?;
    assert_eq!(ids(received), ["T-SOUTH"]);
    assert_eq!(world.on_the_network(&world.south).await?, ["T-SOUTH"]);
    // The file that names no company is the first one's.
    let of_first = ["T-FIRST", "T-NOBODY"];
    assert_eq!(world.on_the_network(&world.first).await?, of_first);
    let again = network::receive_from(world.first.handle(), &everybody).await?;
    assert_eq!(ids(again), of_first);
    for who in [&world.both, &world.server] {
        assert_eq!(world.on_the_network(who).await?.len(), 3);
    }
    assert_eq!(world.listed(&world.south).await?, ["T-SOUTH"]);
    assert_eq!(world.listed(&world.first).await?, of_first);

    let answer = |document: &str| json!({ "document": document, "status": "accepted" });
    let mut wrong = Vec::new();
    for (who, other) in [(&world.first, "T-SOUTH"), (&world.south, "T-FIRST")] {
        for (action, theirs, nobodys) in [
            (
                "edocument.peppol_respond",
                answer(other),
                answer("T-NOTHERE"),
            ),
            (
                "edocument.peppol_responses",
                json!({ "document": other }),
                json!({ "document": "T-NOTHERE" }),
            ),
        ] {
            let theirs = world.said(who, action, theirs, other).await;
            let nobodys = world.said(who, action, nobodys, "T-NOTHERE").await;
            if theirs != nobodys {
                wrong.push(format!("{action}: {theirs}, and not {nobodys}"));
            }
        }
        assert!(
            !peppol::answered(other),
            "the network was told about {other}"
        );
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    world
        .asks(&world.both, "edocument.peppol_respond", answer("T-SOUTH"))
        .await?;
    for (who, count) in [(&world.first, 0), (&world.south, 1), (&world.server, 1)] {
        let screen = world.asks(who, "edocument.peppol", json!({})).await?;
        assert_eq!(
            screen["responses"].as_array().map(Vec::len),
            Some(count),
            "{screen}"
        );
    }
    Ok(())
}

/// A sent document is its invoice's company's: asked to send that invoice,
/// somebody of the other company is told the invoice is not there.
#[tokio::test]
async fn a_sent_document_is_its_invoice_s_company_s() -> Result<()> {
    let world = world().await?;
    let customer = gib::company(&world.gib, "Deniz Su", FIRST_NUMBER).await?;
    let made = |ctx: Ctx| gib::World {
        handle: world.gib.handle.clone(),
        ctx,
    };
    let invoice = gib::draft(&made(world.south.clone()), &customer, None, &[]).await?;
    let id = invoice.row.id.as_str();
    done(
        &world.gib.handle,
        &format!(
            "CREATE account_peppol SET company = company:south,
                 direction = 'sent', document_id = 'T-SENT',
                 sender_scheme = '0088', sender_id = '1', receiver_scheme = '0088',
                 receiver_id = '2', document_type = 'invoice', state = 'sent', invoice = '{id}'"
        ),
    )
    .await?;
    let ask = |invoice: &str| json!({ "invoice": invoice });
    let theirs = world
        .said(&world.first, "edocument.peppol_send", ask(id), id)
        .await;
    let nobodys = world
        .said(&world.first, "edocument.peppol_send", ask("01NO"), "01NO")
        .await;
    assert_eq!(theirs, nobodys);
    for who in [&world.south, &world.both] {
        let kept = world.asks(who, "edocument.peppol_send", ask(id)).await?;
        assert_eq!(kept["documentId"], "T-SENT");
    }
    assert!(world.on_the_network(&world.first).await?.is_empty());
    // A document that was sent is the other side's to answer.
    let answer = |document: &str| json!({ "document": document, "status": "accepted" });
    for who in [&world.south, &world.both, &world.server] {
        let sent = world
            .said(who, "edocument.peppol_respond", answer("T-SENT"), "T-SENT")
            .await;
        let nobodys = world
            .said(who, "edocument.peppol_respond", answer("T-NONE"), "T-NONE")
            .await;
        assert_eq!(sent, nobodys);
    }
    assert!(!peppol::answered("T-SENT"));
    Ok(())
}

/// A despatch file is asked for in its delivery's company, which is the
/// order's.
#[tokio::test]
async fn a_despatch_file_is_its_delivery_s_company_s() -> Result<()> {
    let world = world().await?;
    gib::whole_seller(&world.gib).await?;
    let customer = gib::company(&world.gib, "Deniz Su", "1234567890").await?;
    let id = gib::shipped(&world.gib, &customer).await?;
    let ask = |id: &str| {
        json!({ "id": id, "plate": "34 ABC 34", "driverFirstName": "Mehmet",
                "driverFamilyName": "Demir", "driverNumber": "10000000146" })
    };
    let file = world
        .asks(&world.first, "edocument.download_despatch", ask(&id))
        .await?;
    let company = async || {
        xlarge_platform::company::reads_record(&world.gib.handle, "edocument_despatch", &id).await
    };
    assert_eq!(company().await?, Some(Some("the".to_string())));
    for (theirs, about) in [(ask(&id), id.as_str())] {
        let theirs = world
            .said(&world.south, "edocument.download_despatch", theirs, about)
            .await;
        let nobodys = world
            .said(
                &world.south,
                "edocument.download_despatch",
                ask("01NO"),
                "01NO",
            )
            .await;
        assert_eq!(theirs, nobodys);
    }
    for who in [&world.both, &world.server] {
        let again = world
            .asks(who, "edocument.download_despatch", ask(&id))
            .await?;
        assert_eq!(again["number"], file["number"]);
    }
    Ok(())
}

/// A workspace of schema version 9, where a UUID was one draft in the whole
/// workspace. The upgrade keeps each row as it is, and a second company then
/// has its own.
#[tokio::test]
async fn a_uuid_is_one_draft_in_each_company_after_the_upgrade() -> Result<()> {
    let world = world().await?;
    let handle = &world.gib.handle;
    let one = |name: &str, company: &str| {
        format!(
            "CREATE edocument_draft SET company = company:{company}, supplier_name = 'Reagent Co',
                 number = '{name}', day = '2026-09-30', currency = 'TRY', net_kurus = 1,
                 vat_kurus = 0, uuid = 'one-file';"
        )
    };
    done(
        handle,
        &format!(
            "DEFINE INDEX OVERWRITE edocument_draft_uuid ON edocument_draft FIELDS uuid UNIQUE;
             {} UPDATE _schema_version:edocument SET version = 9, fingerprint = NONE;",
            one("BEFORE", "the")
        ),
    )
    .await?;
    assert!(done(handle, &one("SECOND", "south")).await.is_err());
    let all = "SELECT * FROM edocument_draft";
    let before = rows(handle, all).await?;
    xlarge_module_edocument::migrate(handle).await?;
    assert_eq!(rows(handle, all).await?, before);
    done(handle, &one("SECOND", "south")).await?;
    let again = done(handle, &one("THIRD", "the")).await;
    assert_eq!(again.expect_err("one in a company").code, "db.duplicate");
    Ok(())
}

/// A workspace of the version before: its e-documents have no company. The
/// upgrade gives each its document's, once.
#[tokio::test]
async fn an_e_document_from_before_is_given_its_document_s_company() -> Result<()> {
    let world = world().await?;
    let handle = &world.gib.handle;
    let mut old = String::from(
        "DEFINE TABLE IF NOT EXISTS purchase_invoice SCHEMALESS;
         DEFINE TABLE IF NOT EXISTS purchase_order SCHEMALESS;
         CREATE purchase_invoice:south SET company = company:south;
         CREATE purchase_order:south SET company = company:south;
         REMOVE FIELD company ON edocument_draft;
         REMOVE FIELD company ON account_peppol;
         REMOVE FIELD stock_delivery ON edocument_despatch;
         CREATE edocument_despatch:one SET number = 'EIR2026000000001';",
    );
    for (name, more) in [
        ("billed", "purchase_invoice = 'south', confirmed = true"),
        ("ordered", "order_id = 'south'"),
        ("gone", "purchase_invoice = 'gone'"),
        ("bare", "confirmed = false"),
    ] {
        old.push_str(&format!(
            "CREATE edocument_draft:{name} SET supplier_name = 'Reagent Co', number = '{name}',
                 day = '2026-09-30', currency = 'TRY', net_kurus = 1, vat_kurus = 0,
                 uuid = '{name}', {more};
             CREATE edocument_draft_line SET draft = edocument_draft:{name}, position = 1,
                 name = 'Acid', qty = 1dec, net_kurus = 1, vat_kurus = 0;
             CREATE account_peppol SET direction = 'received', document_id = '{name}',
                 sender_scheme = '0088', sender_id = '1', receiver_scheme = '0088',
                 receiver_id = '2', document_type = 'invoice', state = 'received',
                 draft = '{name}';"
        ));
    }
    old.push_str("UPDATE _schema_version:edocument SET version = 8, fingerprint = NONE;");
    done(handle, &old).await?;
    xlarge_module_edocument::migrate(handle).await?;
    let companies = "RETURN array::concat(
        (SELECT VALUE string::concat('draft ', number, ' ', record::id(company), ' ',
             <string> version) FROM edocument_draft ORDER BY number),
        (SELECT VALUE string::concat('peppol ', document_id, ' ', record::id(company), ' ',
             <string> version) FROM account_peppol ORDER BY document_id),
        (SELECT VALUE <string> stock_delivery FROM edocument_despatch))";
    let given = rows(handle, companies).await?;
    let mut given_sorted: Vec<String> = given
        .iter()
        .map(|row| row.as_str().expect("words").to_string())
        .collect();
    given_sorted.sort();
    assert_eq!(
        given_sorted,
        [
            "draft bare the 2",
            "draft billed south 2",
            "draft gone the 2",
            "draft ordered south 2",
            "peppol bare the 2",
            "peppol billed south 2",
            "peppol gone the 2",
            "peppol ordered south 2",
            "stock_delivery:one",
        ]
    );
    assert_eq!(world.listed(&world.south).await?, ["billed", "ordered"]);
    // Nothing more to give: the same file again changes nothing.
    done(
        handle,
        "UPDATE _schema_version:edocument SET fingerprint = NONE",
    )
    .await?;
    xlarge_module_edocument::migrate(handle).await?;
    assert_eq!(rows(handle, companies).await?, given);
    Ok(())
}
