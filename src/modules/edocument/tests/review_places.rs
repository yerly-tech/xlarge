//! What a place, a payment and an e-document answer across two companies of one
//! workspace. Every test states what the documents promise. A binary of its own,
//! because the network and the card provider are wired once for a process.

#![allow(dead_code)]

#[path = "gib.rs"]
mod gib;

use std::future::Future;
use std::pin::Pin;
use std::sync::{LazyLock, Mutex};

use serde_json::{Value, json};
use xlarge_module_edocument::network;
use xlarge_module_edocument::peppol::{
    self, AccessPoint, Document, Participant, Received, Response, ResponseMessage, Sent,
};
use xlarge_module_payment::cards::{self, CardIn, Charge, Charged, Token};
use xlarge_module_payment::engine;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;

const PASSWORD: &str = "a long enough password";
const FIRST_NUMBER: &str = "1111111114";
const SOUTH_NUMBER: &str = "2222222224";

struct Fake;
static FAKE: Fake = Fake;
/// What waits at the network: the receiver's id, the document's id, the file.
static WAITING: Mutex<Vec<(String, String, String)>> = Mutex::new(Vec::new());
/// The descriptions the card provider was asked to charge.
static CHARGED: Mutex<Vec<String>> = Mutex::new(Vec::new());
static WIRED: LazyLock<()> = LazyLock::new(|| {
    peppol::wire(&FAKE);
    cards::wire(&FAKE);
});

type Answer<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

impl AccessPoint for Fake {
    fn send<'a>(&'a self, _document: &'a Document) -> Answer<'a, Sent> {
        Box::pin(async { Err(AppError::internal("nothing is sent here")) })
    }
    fn receive<'a>(&'a self, receiver: &'a Participant) -> Answer<'a, Vec<Received>> {
        Box::pin(async move {
            Ok(WAITING
                .lock()
                .expect("waiting")
                .iter()
                .filter(|(to, _, _)| *to == receiver.id)
                .map(|(_, id, file)| Received {
                    id: id.clone(),
                    sender: Participant {
                        scheme: "0088".into(),
                        id: "8690000000017".into(),
                    },
                    receiver: receiver.clone(),
                    document_type: "invoice".into(),
                    payload: file.clone().into_bytes(),
                    received_at: "2026-11-17T08:00:00Z".into(),
                })
                .collect())
        })
    }
    fn respond<'a>(
        &'a self,
        _document: &'a str,
        _response: &'a Response,
    ) -> Answer<'a, ResponseMessage> {
        Box::pin(async { Err(AppError::internal("nothing is answered here")) })
    }
    fn responses<'a>(&'a self, _document: &'a str) -> Answer<'a, Vec<ResponseMessage>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

impl cards::Cards for Fake {
    fn store<'a>(
        &'a self,
        _card: &'a CardIn,
        _key: Option<&'a str>,
        _base: &'a str,
    ) -> Answer<'a, Token> {
        Box::pin(async {
            Ok(Token {
                token: "token-1".into(),
                brand: "VISA".into(),
                last_four: "1111".into(),
            })
        })
    }
    fn charge<'a>(
        &'a self,
        _provider: &'a str,
        _token: &'a str,
        charge: &'a Charge,
        _key: Option<&'a str>,
        _base: &'a str,
    ) -> Answer<'a, Charged> {
        Box::pin(async move {
            CHARGED
                .lock()
                .expect("charges")
                .push(charge.description.clone());
            Ok(Charged {
                reference: "pay-1".into(),
                state: "success".into(),
                amount_kurus: charge.amount_kurus,
            })
        })
    }
    fn forget<'a>(
        &'a self,
        _provider: &'a str,
        _token: &'a str,
        _key: Option<&'a str>,
        _base: &'a str,
    ) -> Answer<'a, ()> {
        Box::pin(async { Ok(()) })
    }
}

struct World {
    db: Db,
    gib: gib::World,
    registry: Registry,
    /// In the workspace's first company and in no other.
    first: Ctx,
    /// In South and in no other.
    south: Ctx,
    /// In both, working in the first.
    both: Ctx,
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

async fn rows(handle: &Handle, sql: &str) -> Result<Vec<Value>> {
    let mut response = handle.conn().query(sql).await.map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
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

/// South is made by the product's own action, as a customer makes it.
async fn world() -> Result<World> {
    LazyLock::force(&WIRED);
    // As the server wires it: a company that is added is given its partner.
    xlarge_platform::company_partner::wire(&xlarge_module_invoice::company_partner::MAKER);
    let (db, gib) = gib::ready_with_db().await?;
    let mut registry = Registry::new();
    registry.add(xlarge_platform::actions::definitions())?;
    registry.add(xlarge_module_partners::actions::definitions())?;
    registry.add(xlarge_module_invoice::actions::definitions())?;
    registry.add(xlarge_module_stock::actions::definitions())?;
    registry.add(xlarge_module_edocument::actions::definitions())?;
    registry
        .call(
            &gib.ctx,
            "identity.add_company",
            json!({ "id": "south", "name": "South" }),
        )
        .await?;
    Ok(World {
        first: member(&db, &gib.handle, &["the"]).await?,
        south: member(&db, &gib.handle, &["south"]).await?,
        both: member(&db, &gib.handle, &["the", "south"]).await?,
        registry,
        gib,
        db,
    })
}

/// The numbers written straight into the two companies' rows.
async fn numbered() -> Result<World> {
    let world = world().await?;
    done(
        &world.gib.handle,
        &format!(
            "UPDATE company:the SET tax_number = '{FIRST_NUMBER}';
             UPDATE company:south SET tax_number = '{SOUTH_NUMBER}';"
        ),
    )
    .await?;
    Ok(world)
}

/// An invoice from a supplier for the buyer with this number, or for nobody.
fn file(number: &str, buyer: &str) -> String {
    let buyer = match buyer {
        "" => String::new(),
        tax => format!(
            "<cac:AccountingCustomerParty><cac:Party><cac:PartyTaxScheme><cbc:CompanyID>{tax}</cbc:CompanyID></cac:PartyTaxScheme></cac:Party></cac:AccountingCustomerParty>"
        ),
    };
    format!(
        r#"<Invoice><cbc:CustomizationID>TR1.2</cbc:CustomizationID><cbc:ProfileID>TEMELFATURA</cbc:ProfileID><cbc:ID>{number}</cbc:ID><cbc:UUID>uuid-{number}</cbc:UUID><cbc:IssueDate>2026-09-30</cbc:IssueDate><cbc:InvoiceTypeCode>SATIS</cbc:InvoiceTypeCode><cac:AccountingSupplierParty><cac:Party><cac:PartyName><cbc:Name>Reagent Co</cbc:Name></cac:PartyName></cac:Party></cac:AccountingSupplierParty>{buyer}<cac:TaxTotal><cbc:TaxAmount currencyID="TRY">20.00</cbc:TaxAmount></cac:TaxTotal><cac:LegalMonetaryTotal><cbc:TaxExclusiveAmount currencyID="TRY">100.00</cbc:TaxExclusiveAmount></cac:LegalMonetaryTotal><cac:InvoiceLine><cbc:ID>1</cbc:ID><cbc:InvoicedQuantity unitCode="KGM">1</cbc:InvoicedQuantity><cbc:LineExtensionAmount currencyID="TRY">100.00</cbc:LineExtensionAmount><cac:Item><cbc:Name>Acid</cbc:Name></cac:Item></cac:InvoiceLine></Invoice>"#
    )
}

impl World {
    async fn asks(&self, who: &Ctx, action: &str, input: Value) -> Result<Value> {
        self.registry.call(who, action, input).await
    }

    /// The network hands over this file, asked for by somebody of the first
    /// company. The receiver is the test's own, so tests do not mix.
    async fn arrives(&self, id: &str, xml: &str) -> Result<()> {
        let to = format!("to-{id}");
        WAITING
            .lock()
            .expect("waiting")
            .push((to.clone(), id.to_string(), xml.to_string()));
        network::receive_from(
            self.first.handle(),
            &Participant {
                scheme: "0088".into(),
                id: to,
            },
        )
        .await?;
        Ok(())
    }

    /// The network's documents this person is shown.
    async fn network_of(&self, who: &Ctx) -> Result<Vec<String>> {
        let screen = self.asks(who, "edocument.peppol", json!({})).await?;
        Ok(screen["documents"]
            .as_array()
            .expect("documents")
            .iter()
            .map(|row| row["documentId"].as_str().expect("an id").to_string())
            .collect())
    }

    /// A person fills in what the company's own partner says of itself, on the
    /// partner's screen.
    async fn number_on_its_partner(&self, company: &str, said: Value) -> Result<()> {
        let partner = identity::company_of(&self.gib.handle, company)
            .await?
            .partner
            .expect("a company has its partner");
        let shown = self
            .asks(&self.both, "partners.get", json!({ "id": partner }))
            .await?;
        let mut change = said;
        change["id"] = json!(partner);
        change["version"] = shown["version"].clone();
        self.asks(&self.both, "partners.update", change).await?;
        Ok(())
    }

    async fn only_south_sees(&self, id: &str) -> Result<()> {
        self.only_south_sees_beside(id, &[]).await
    }

    /// [`Self::only_south_sees`], where the first company is shown `others`.
    async fn only_south_sees_beside(&self, id: &str, others: &[&str]) -> Result<()> {
        let (first, south) = (
            self.network_of(&self.first).await?,
            self.network_of(&self.south).await?,
        );
        assert!(
            first == others && south == [id],
            "{id} is South's; the first company is shown {first:?}, South {south:?}"
        );
        Ok(())
    }

    fn by(&self, who: &Ctx) -> gib::World {
        gib::World {
            handle: self.gib.handle.clone(),
            ctx: who.clone(),
        }
    }
}

/// "A received one is the company's whose tax number the file gives": for a
/// company made and numbered only through the product, on its partner's screen.
#[tokio::test]
async fn a_company_made_in_the_product_is_given_its_files() -> Result<()> {
    let world = world().await?;
    world
        .number_on_its_partner("south", json!({ "taxNumber": SOUTH_NUMBER }))
        .await?;
    world.arrives("MADE", &file("MADE", SOUTH_NUMBER)).await?;
    world.only_south_sees("MADE").await?;
    // A file of a number nobody has is the first company's.
    world
        .arrives("NOBODY", &file("NOBODY", "3333333339"))
        .await?;
    assert_eq!(world.network_of(&world.first).await?, ["NOBODY"]);
    world.only_south_sees_beside("MADE", &["NOBODY"]).await
}

/// The first company's number is also the one the workspace writes its
/// invoices with. A second company that has the same one does not take its
/// files.
#[tokio::test]
async fn the_invoice_identity_is_the_first_company_s_number() -> Result<()> {
    let world = world().await?;
    xlarge_module_invoice::identity::set(
        &world.south,
        serde_json::from_value(json!({ "legalName": "Acme", "taxNumber": FIRST_NUMBER }))
            .expect("an identity"),
    )
    .await?;
    world
        .number_on_its_partner("south", json!({ "taxNumber": FIRST_NUMBER }))
        .await?;
    world
        .arrives("SHARED", &file("SHARED", FIRST_NUMBER))
        .await?;
    assert_eq!(world.network_of(&world.first).await?, ["SHARED"]);
    assert!(world.network_of(&world.south).await?.is_empty());
    // A copy South's own reader loads is South's: it has the number too.
    let loaded = file("BY-HAND", FIRST_NUMBER);
    let load = json!({ "file": loaded });
    world.asks(&world.south, "edocument.receive", load).await?;
    let of = "SELECT VALUE record::id(company) FROM edocument_draft WHERE uuid = 'uuid-BY-HAND'";
    assert_eq!(rows(&world.gib.handle, of).await?, ["south"]);
    Ok(())
}

/// A company with no number of its own writes its invoices with the invoice
/// identity's, so a file to that number is taken where its reader works.
#[tokio::test]
async fn a_company_without_a_number_loads_a_file_to_the_identity_s() -> Result<()> {
    let world = world().await?;
    xlarge_module_invoice::identity::set(
        &world.south,
        serde_json::from_value(json!({ "legalName": "Acme", "taxNumber": FIRST_NUMBER }))
            .expect("an identity"),
    )
    .await?;
    for (who, name) in [(&world.south, "ONE"), (&world.first, "TWO")] {
        let load = json!({ "file": file(name, FIRST_NUMBER) });
        world.asks(who, "edocument.receive", load).await?;
    }
    let of = "SELECT VALUE string::concat(uuid, ' ', record::id(company))
              FROM edocument_draft ORDER BY uuid";
    let of = rows(&world.gib.handle, of).await?;
    assert_eq!(of.len(), 2);
    assert!(
        of[0].as_str().is_some_and(|row| row.ends_with(" south")),
        "{of:?}"
    );
    assert!(
        of[1].as_str().is_some_and(|row| row.ends_with(" the")),
        "{of:?}"
    );
    // With a number of its own, a file to the identity's is not South's.
    world
        .number_on_its_partner("south", json!({ "taxNumber": SOUTH_NUMBER }))
        .await?;
    let load = json!({ "file": file("THREE", FIRST_NUMBER) });
    let refused = world
        .asks(&world.south, "edocument.receive", load)
        .await
        .expect_err("it is the first company's");
    assert_eq!(refused.code, "identity.not_in_company");
    Ok(())
}

/// The company's own partner is joined to an older one that had the number.
/// The number is read where the merge left it.
#[tokio::test]
async fn a_company_whose_partner_was_joined_keeps_its_number() -> Result<()> {
    let world = world().await?;
    let own = identity::company_of(&world.gib.handle, "south")
        .await?
        .partner
        .expect("a company has its partner");
    done(
        &world.gib.handle,
        &format!(
            "CREATE partner:older SET code = 'OLDER', name = 'South Ltd', kind = 'supplier', country = 'TR',
                 tax_number = '{SOUTH_NUMBER}', created_at = d'2020-01-01T00:00:00Z';"
        ),
    )
    .await?;
    let join = json!({ "id": "older", "other": own });
    let joined = world.asks(&world.both, "partners.merge", join).await?;
    assert_eq!(joined["kept"], "older");
    world
        .arrives("JOINED", &file("JOINED", SOUTH_NUMBER))
        .await?;
    world.only_south_sees("JOINED").await
}

/// A German company's number with and without its country, and the same digits
/// of another country.
#[tokio::test]
async fn a_number_is_read_with_the_country_its_partner_says() -> Result<()> {
    let world = world().await?;
    world
        .number_on_its_partner(
            "south",
            json!({ "country": "DE", "taxNumber": "123456789" }),
        )
        .await?;
    let of = |id: &str, number: &str, country: &str| {
        file(id, number).replace(
            "<cac:PartyTaxScheme>",
            &format!("<cac:PostalAddress><cac:Country><cbc:IdentificationCode>{country}</cbc:IdentificationCode></cac:Country></cac:PostalAddress><cac:PartyTaxScheme>"),
        )
    };
    world
        .arrives("BARE", &of("BARE", "123456789", "DE"))
        .await?;
    world
        .arrives("WHOLE", &of("WHOLE", "DE 123 456 789", "DE"))
        .await?;
    world
        .arrives("ESTONIAN", &of("ESTONIAN", "EE123456789", "EE"))
        .await?;
    let mut south = world.network_of(&world.south).await?;
    south.sort();
    assert_eq!(south, ["BARE", "WHOLE"]);
    assert_eq!(world.network_of(&world.first).await?, ["ESTONIAN"]);
    Ok(())
}

/// A buyer's VAT number as Peppol writes it, with its country.
#[tokio::test]
async fn a_number_with_its_country_is_still_the_company_s() -> Result<()> {
    let world = numbered().await?;
    world
        .arrives("COUNTRY", &file("COUNTRY", &format!("TR{SOUTH_NUMBER}")))
        .await?;
    world.only_south_sees("COUNTRY").await
}

/// The Peppol file this product writes for a customer with South's number.
#[tokio::test]
async fn the_product_s_own_peppol_file_reaches_its_buyer() -> Result<()> {
    let world = numbered().await?;
    gib::whole_seller(&world.gib).await?;
    let buyer = gib::company(&world.gib, "South", SOUTH_NUMBER).await?;
    let draft = gib::draft(&world.gib, &buyer, None, &[(None, "KDV20", None)]).await?;
    let issued = gib::issue(&world.gib, &draft, None).await?;
    let printed = world
        .asks(
            &world.gib.ctx,
            "invoice.peppol",
            json!({ "id": issued.row.id }),
        )
        .await?;
    let xml = printed["printed"]["xml"].as_str().expect("a file");
    let party = xml
        .split("AccountingCustomerParty>")
        .nth(1)
        .unwrap_or_default();
    for piece in party
        .split('<')
        .filter(|piece| piece.contains(SOUTH_NUMBER))
    {
        println!("the buyer is named <{piece}");
    }
    world.arrives("OWNFILE", xml).await?;
    world.only_south_sees("OWNFILE").await
}

/// A file read by hand in the wrong company first. The company it is for
/// loads it and is told something true.
#[tokio::test]
async fn the_same_file_in_a_second_company_is_answered_truly() -> Result<()> {
    let world = world().await?;
    let xml = file("TWICE", SOUTH_NUMBER);
    world
        .asks(&world.first, "edocument.receive", json!({ "file": xml }))
        .await?;
    // South's number is known from now on: the file is South's by name.
    done(
        &world.gib.handle,
        &format!("UPDATE company:south SET tax_number = '{SOUTH_NUMBER}'"),
    )
    .await?;
    let told = world
        .asks(&world.south, "edocument.receive", json!({ "file": xml }))
        .await;
    let loaded = match told {
        Ok(loaded) => loaded,
        Err(err) => panic!(
            "South loads a file that names it and is told {} {}: {}",
            err.status,
            err.code,
            xlarge_platform::i18n::say("en", &err.code, &[])
        ),
    };
    // A second load in one company is the draft it has, and each has its own.
    let again = world
        .asks(&world.south, "edocument.receive", json!({ "file": xml }))
        .await?;
    assert_eq!(again["id"], loaded["id"]);
    let drafts = rows(
        &world.gib.handle,
        "SELECT VALUE record::id(company) FROM edocument_draft ORDER BY company",
    )
    .await?;
    assert_eq!(drafts, ["south", "the"]);
    Ok(())
}

/// Somebody of South loads a copy with the buyer taken out. The document that
/// then comes for the first company is still the first company's.
#[tokio::test]
async fn a_copy_without_its_buyer_does_not_take_the_document() -> Result<()> {
    let world = numbered().await?;
    world
        .asks(
            &world.south,
            "edocument.receive",
            json!({ "file": file("TAKEN", "") }),
        )
        .await?;
    world.arrives("TAKEN", &file("TAKEN", FIRST_NUMBER)).await?;
    let (first, south) = (
        world.network_of(&world.first).await?,
        world.network_of(&world.south).await?,
    );
    assert!(
        first == ["TAKEN"] && south.is_empty(),
        "it names the first company, which is shown {first:?}; South is shown {south:?}"
    );
    // It is read into a draft of the first company's own, and a further copy
    // of it on the network is that draft too.
    for id in ["READ", "AGAIN"] {
        world.arrives(id, &file("TAKEN", FIRST_NUMBER)).await?;
    }
    let mut drafts = rows(
        &world.gib.handle,
        "SELECT VALUE [document_id, record::id(company),
             record::id(type::record('edocument_draft', draft).company)]
         FROM account_peppol WHERE draft != NONE",
    )
    .await?;
    drafts.sort_by_key(ToString::to_string);
    assert_eq!(
        drafts,
        [
            json!(["AGAIN", "the", "the"]),
            json!(["READ", "the", "the"]),
            json!(["TAKEN", "the", "the"])
        ]
    );
    let read = rows(&world.gib.handle, "SELECT VALUE uuid FROM edocument_draft").await?;
    assert_eq!(read.len(), 2, "one in each company");
    Ok(())
}

/// Two companies with one number, neither the first: the first is not named.
#[tokio::test]
async fn a_number_two_companies_have_is_not_the_first_company_s() -> Result<()> {
    let world = numbered().await?;
    done(
        &world.gib.handle,
        &format!("CREATE company:north SET name = 'North', tax_number = '{SOUTH_NUMBER}'"),
    )
    .await?;
    world.arrives("SAME", &file("SAME", SOUTH_NUMBER)).await?;
    let first = world.network_of(&world.first).await?;
    assert!(first.is_empty(), "the first company is shown {first:?}");
    Ok(())
}

/// A supplier's place South made before places had a company, and received from:
/// on no warehouse, as the version before wrote it. South still receives from it.
#[tokio::test]
async fn an_outside_place_south_made_before_is_still_south_s() -> Result<()> {
    let world = world().await?;
    world
        .asks(
            &world.south,
            "stock.add_warehouse",
            json!({ "code": "SOUTHWH", "name": "South store" }),
        )
        .await?;
    world
        .asks(
            &world.south,
            "stock.add_location",
            json!({ "code": "SOUTHSHELF", "name": "Shelf", "kind": "internal" }),
        )
        .await?;
    world
        .asks(
            &world.south,
            "stock.add_location",
            json!({ "code": "SOUTHSUP", "name": "South supplier", "kind": "supplier" }),
        )
        .await?;
    let receive = async |from: &str| {
        xlarge_module_stock::actions::move_stock(
            world.south.handle(),
            &world.south.principal().user,
            "receipt",
            serde_json::from_value(json!({
                "sku": "BUFFER", "from": from, "to": "SOUTHSHELF", "qty": "1"
            }))
            .expect("a move"),
            "2026-10-02",
        )
        .await
        .map(|_| ())
    };
    receive("SUPPLIER").await?;
    receive("SOUTHSUP").await?;
    done(
        &world.gib.handle,
        "UPDATE stock_location SET warehouse = NONE, version += 1 WHERE code = 'SOUTHSUP';
         UPDATE _schema_version:stock SET version = 54, fingerprint = NONE;",
    )
    .await?;
    assert!(
        receive("SOUTHSUP").await.is_err(),
        "it reads as the first's"
    );
    xlarge_module_stock::migrate(&world.gib.handle).await?;
    xlarge_module_stock::extend(&world.gib.handle).await?;
    let theirs = receive("SOUTHSUP").await;
    assert!(
        theirs.is_ok(),
        "South receives from its own supplier: {theirs:?}"
    );
    Ok(())
}

/// One key in two companies: the card is charged once, and the second is not
/// shown the first one's charge.
#[tokio::test]
async fn one_charge_key_in_two_companies_charges_once() -> Result<()> {
    let world = world().await?;
    let handle = &world.gib.handle;
    xlarge_platform::entitlement::grant(&world.db, "acme", "payment", None, None).await?;
    xlarge_module_payment::migrate(handle).await?;
    let card = cards::store(
        &world.first,
        serde_json::from_value(json!({
            "provider": "iyzico", "cardNumber": "4111111111111111", "holder": "Ada Lens",
            "expireMonth": "12", "expireYear": "2030", "cvc": "123",
        }))
        .expect("a card"),
    )
    .await?;
    let asking = || {
        serde_json::from_value(json!({
            "card": card.id, "amountKurus": 100, "currency": "TRY",
            "description": "one-key", "idempotencyKey": "same-key",
        }))
        .expect("a charge")
    };
    cards::charge(&world.first, asking()).await?;
    let second = cards::charge(&world.south, asking()).await;
    let times = CHARGED
        .lock()
        .expect("charges")
        .iter()
        .filter(|said| *said == "one-key")
        .count();
    println!("the second company is told {second:?}");
    assert_eq!(times, 1, "the provider was asked {times} times");
    assert!(second.is_err(), "the other company's charge is shown");
    Ok(())
}

/// Money PayTR gave back is recorded by nobody's ask. A payment that is only
/// unfinished is finished by its own company's person and by no other.
#[tokio::test]
async fn returned_money_is_never_recorded_whoever_asks() -> Result<()> {
    let world = numbered().await?;
    let handle = &world.gib.handle;
    xlarge_platform::entitlement::grant(&world.db, "acme", "payment", None, None).await?;
    xlarge_module_payment::migrate(handle).await?;
    gib::whole_seller(&world.gib).await?;
    let buyer = gib::company(&world.gib, "Deniz Su", "1234567890").await?;
    let mut invoices = Vec::new();
    for name in ["RETURNED", "UNFINISHED"] {
        let by = world.by(&world.south);
        let draft = gib::draft(&by, &buyer, None, &[(None, "KDV20", None)]).await?;
        let issued = gib::issue(&by, &draft, None).await?;
        let returned = if name == "RETURNED" {
            "time::now()"
        } else {
            "NONE"
        };
        done(
            handle,
            &format!(
                "CREATE type::record('payment_transaction', '{name}') SET company = company:south,
                     state = 'done', amount_kurus = 12060, currency = 'TRY', provider = 'paytr',
                     document_kind = 'invoice', document_id = '{}', link = 'link-{name}',
                     provider_ref = 'ORDER{name}', done_on = '2026-10-02', test = false;
                 CREATE type::record('payment_try', 'ORDER{name}') SET state = 'paid',
                     payment = type::record('payment_transaction', '{name}'),
                     returned_at = {returned};",
                issued.row.id
            ),
        )
        .await?;
        invoices.push(issued.row.id);
    }
    let paid = async |at: usize| {
        xlarge_module_invoice::invoices::get(handle, &invoices[at])
            .await
            .map(|invoice| invoice.payments.len())
    };
    let theirs = engine::collect(&world.first, "UNFINISHED").await;
    let nobodys = engine::collect(&world.first, "NOTHERE").await;
    let code = |said: &Result<engine::Attempt>| said.as_ref().err().map(|err| err.code.clone());
    assert!(theirs.is_err());
    assert_eq!(code(&theirs), code(&nobodys));
    engine::paytr_ask(&world.first).await?;
    assert_eq!(
        (paid(0).await?, paid(1).await?),
        (0, 0),
        "by the first company"
    );
    for who in [&world.south, &world.both] {
        engine::paytr_ask(who).await?;
        let _ = engine::collect(who, "RETURNED").await;
        assert_eq!((paid(0).await?, paid(1).await?), (0, 1));
    }
    let server = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    engine::paytr_ask(&server).await?;
    assert_eq!((paid(0).await?, paid(1).await?), (0, 1), "by the server");
    Ok(())
}

/// [`file`] with this whole buyer in it.
fn bought_by(number: &str, party: &str) -> String {
    file(number, "").replacen(
        "<cac:TaxTotal>",
        &format!(
            "<cac:AccountingCustomerParty><cac:Party>{party}</cac:Party></cac:AccountingCustomerParty><cac:TaxTotal>"
        ),
        1,
    )
}

fn country(code: &str) -> String {
    format!(
        "<cac:PostalAddress><cbc:ID>7</cbc:ID><cbc:CityName>City</cbc:CityName><cac:Country><cbc:IdentificationCode>{code}</cbc:IdentificationCode><cbc:Name>Country</cbc:Name></cac:Country></cac:PostalAddress>"
    )
}

/// A buyer as the tax authority's files and as EN 16931 write it, beside its
/// other numbers: a branch, a trade register, a GLN.
#[tokio::test]
async fn a_whole_buyer_is_read_by_its_tax_number() -> Result<()> {
    let world = world().await?;
    let id = |scheme: &str, number: &str| {
        format!(
            r#"<cac:PartyIdentification><cbc:ID schemeID="{scheme}">{number}</cbc:ID></cac:PartyIdentification>"#
        )
    };
    let vat = |number: &str| {
        format!(
            "<cac:PartyTaxScheme><cbc:CompanyID>{number}</cbc:CompanyID><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:PartyTaxScheme>"
        )
    };
    let office = "<cac:PartyTaxScheme><cac:TaxScheme><cbc:Name>Kadikoy</cbc:Name></cac:TaxScheme></cac:PartyTaxScheme>";
    let gln = r#"<cbc:EndpointID schemeID="0088">8690000000017</cbc:EndpointID>"#;
    let legal = |number: &str| {
        format!(
            "<cac:PartyLegalEntity><cbc:RegistrationName>South</cbc:RegistrationName><cbc:CompanyID>{number}</cbc:CompanyID></cac:PartyLegalEntity>"
        )
    };
    let nameless = "<cac:PostalAddress><cbc:CityName>Izmir</cbc:CityName><cac:Country><cbc:Name>Turkiye</cbc:Name></cac:Country></cac:PostalAddress>";
    let person = "10000000146";
    let mut wrong = Vec::new();
    for (at, (of, number, party)) in [
        // UBL-TR: a company, its trade register, its branch.
        (
            "TR",
            SOUTH_NUMBER,
            [
                &id("MERSISNO", "0222222222400015"),
                &id("SUBENO", "0001"),
                &id("VKN", SOUTH_NUMBER),
                nameless,
                office,
            ]
            .concat(),
        ),
        ("TR", SOUTH_NUMBER, [&id("VKN", SOUTH_NUMBER), country("TR").as_str(), office].concat()),
        // Its address abroad does not make it another country's number.
        ("TR", SOUTH_NUMBER, [&id("VKN", SOUTH_NUMBER), country("DE").as_str(), office].concat()),
        // UBL-TR: a person.
        (
            "TR",
            person,
            [
                &id("TCKN", person),
                nameless,
                "<cac:Person><cbc:FirstName>Deniz</cbc:FirstName><cbc:FamilyName>Su</cbc:FamilyName></cac:Person>",
            ]
            .concat(),
        ),
        // EN 16931.
        (
            "TR",
            SOUTH_NUMBER,
            [
                gln,
                &id("0088", "8690000000017"),
                &country("TR"),
                &vat("TR2222222224"),
                &legal("270001"),
            ]
            .concat(),
        ),
        (
            "TR",
            SOUTH_NUMBER,
            [
                r#"<cbc:EndpointID schemeID="9952">2222222224</cbc:EndpointID>"#,
                &country("TR"),
                &legal("270001"),
            ]
            .concat(),
        ),
        ("DE", "123456789", [gln, &country("DE"), &vat("DE123456789"), &legal("HRB 1234")].concat()),
        ("DE", "DE123456789", [gln, &country("AT"), &vat("DE123456789"), &legal("HRB 1234")].concat()),
        ("GR", "123456789", [gln, &country("GR"), &vat("EL123456789")].concat()),
        ("FR", "FR12345678901", [gln, &country("FR"), &vat("FR12345678901"), &legal("345678901")].concat()),
        ("NL", "NL123456789B01", [gln, &country("NL"), &vat("NL123456789B01")].concat()),
    ]
    .into_iter()
    .enumerate()
    {
        world
            .number_on_its_partner("south", json!({ "country": of, "taxNumber": number }))
            .await?;
        let name = format!("WHOLE{at}");
        world.arrives(&name, &bought_by(&name, &party)).await?;
        if !world.network_of(&world.south).await?.contains(&name) {
            wrong.push((at, of, number, party));
        }
    }
    assert!(wrong.is_empty(), "not South's: {wrong:?}");
    Ok(())
}

/// The upgrade stopped before its version was written, and started again: a
/// place that was given stays given, and no place is written twice.
#[tokio::test]
async fn a_second_start_changes_no_place() -> Result<()> {
    let world = world().await?;
    let handle = &world.gib.handle;
    world
        .asks(
            &world.south,
            "stock.add_warehouse",
            json!({ "code": "SOUTHWH", "name": "South store" }),
        )
        .await?;
    world
        .asks(
            &world.south,
            "stock.add_location",
            json!({ "code": "SOUTHSHELF", "name": "Shelf", "kind": "internal" }),
        )
        .await?;
    done(
        handle,
        "CREATE stock_location SET code = 'UNUSED', name = 'Unused', kind = 'supplier';
         CREATE stock_location SET code = 'INNER', name = 'Inner', kind = 'supplier';",
    )
    .await?;
    xlarge_module_stock::actions::move_stock(
        handle,
        &world.south.principal().user,
        "receipt",
        serde_json::from_value(json!({
            "sku": "BUFFER", "from": "INNER", "to": "SOUTHSHELF", "qty": "1"
        }))
        .expect("a move"),
        "2026-10-02",
    )
    .await?;
    let all = "SELECT * FROM stock_location ORDER BY id";
    done(
        handle,
        "UPDATE _schema_version:stock SET version = 54, fingerprint = NONE",
    )
    .await?;
    xlarge_module_stock::migrate(handle).await?;
    let given = rows(handle, all).await?;
    // Stopped before the version was written, and started again.
    done(
        handle,
        "UPDATE _schema_version:stock SET version = 54, fingerprint = NONE",
    )
    .await?;
    xlarge_module_stock::migrate(handle).await?;
    assert_eq!(
        rows(handle, all).await?,
        given,
        "a second start changes nothing"
    );
    let theirs = |who| world.asks(who, "stock.locations", json!({}));
    for (who, seen) in [(&world.south, true), (&world.first, false)] {
        let listed = theirs(who).await?.to_string();
        assert_eq!(listed.contains("INNER"), seen);
        assert_eq!(listed.contains("UNUSED"), !seen);
    }
    Ok(())
}

/// One company, with places of its own from before: the upgrade changes no
/// row of its places, and its person renames each one.
#[tokio::test]
async fn one_company_keeps_every_place_as_it_was() -> Result<()> {
    let (db, gib) = gib::ready_with_db().await?;
    let handle = &gib.handle;
    let mut registry = Registry::new();
    registry.add(xlarge_module_stock::actions::definitions())?;
    let person = member(&db, handle, &["the"]).await?;
    done(
        handle,
        "CREATE stock_location SET code = 'OLDSUP', name = 'Old supplier', kind = 'supplier'",
    )
    .await?;
    xlarge_module_stock::actions::move_stock(
        handle,
        &person.principal().user,
        "receipt",
        serde_json::from_value(json!({
            "sku": "BUFFER", "from": "OLDSUP", "to": "STOCK", "qty": "1"
        }))
        .expect("a move"),
        "2026-10-02",
    )
    .await?;
    let all = "SELECT * FROM stock_location ORDER BY id";
    // The version before's own pass over the places runs once first.
    let again = "UPDATE _schema_version:stock SET version = 54, fingerprint = NONE";
    done(handle, again).await?;
    xlarge_module_stock::migrate(handle).await?;
    let before = rows(handle, all).await?;
    done(handle, again).await?;
    xlarge_module_stock::migrate(handle).await?;
    assert_eq!(rows(handle, all).await?, before);
    for place in &before {
        let id = place["id"].as_str().expect("an id");
        let id = id
            .split(':')
            .nth(1)
            .unwrap_or(id)
            .trim_matches(['`', '⟨', '⟩']);
        registry
            .call(
                &person,
                "stock.update_location",
                json!({ "id": id, "version": place["version"], "name": "Another name" }),
            )
            .await?;
    }
    Ok(())
}
