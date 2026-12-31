//! The UBL-TR 1.2 despatch file written from a delivery (spec 178). The number
//! is taken once. A second download is the same file, plate and driver
//! included. Sending stays enterprise and is not exercised here.

use xlarge_module_edocument::despatch::{self, Ask};
use xlarge_module_edocument::rules::broken;
use xlarge_platform::error::{AppError, Result};

use crate::gib::{World, bare, company, driven, ready, shipped, whole_seller};

/// A delivery note of the same order that nothing was put on.
async fn empty_note(world: &World, like: &str) -> Result<String> {
    let id = "01ARZ3NDEKTSV4RRFFQ69G5FAW".to_string();
    world
        .handle
        .conn()
        .query(
            "LET $like = (SELECT * FROM ONLY type::record('stock_delivery', $like));
             CREATE type::record('stock_delivery', $id) SET
                 code = 'IRS-2',
                 sales_order = $like.sales_order,
                 partner_name = 'Deniz Su',
                 shipped_on = '2026-10-02',
                 by = $like.by;",
        )
        .bind(("id", id.clone()))
        .bind(("like", like.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(id)
}

#[tokio::test]
async fn a_delivery_file_is_stable_and_a_missing_note_is_refused() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let customer = company(&world, "Deniz Su", "1111111114").await?;
    let id = shipped(&world, &customer).await?;
    let screen = xlarge_catalog::SurfaceDef::parse(xlarge_module_edocument::SURFACES[2].1)
        .expect("valid screen");
    let picker = &screen
        .components
        .iter()
        .find(|c| c.id == "delivery")
        .expect("screen control")
        .properties;
    assert_eq!(picker["input"].as_str(), Some("record"));
    assert_eq!(picker["from"].as_str(), Some("stock.deliveries"));
    assert_eq!(picker["field"].as_str(), Some("id"));
    let notes =
        xlarge_module_stock::delivery::deliveries(&world.handle, Default::default()).await?;
    let note = serde_json::to_value(&notes.rows[0]).expect("delivery row");
    let number = note[picker["show"].as_str().expect("display field")]
        .as_str()
        .expect("delivery number");
    assert_eq!(number, notes.rows[0].code);
    assert!(despatch::file(&world.ctx, driven(number)).await.is_err());
    let selected = note[picker["value"].as_str().expect("stored field")]
        .as_str()
        .expect("delivery ID");
    assert_eq!(selected, id);
    let empty = empty_note(&world, &id).await?;

    let missing = despatch::file(&world.ctx, driven("missing"))
        .await
        .expect_err("no such delivery");
    assert_eq!(missing.code, "stock.no_such_delivery");

    let bare = despatch::file(&world.ctx, driven(&empty))
        .await
        .expect_err("a note with no line");
    assert_eq!(bare.code, "edocument.despatch_needs_lines");

    let long = despatch::file(
        &world.ctx,
        Ask {
            plate: Some("123456789012345678901".into()),
            ..driven(&id)
        },
    )
    .await
    .expect_err("a plate longer than the file allows");
    assert_eq!(long.code, "edocument.bad_despatch");
    assert_eq!(long.field.as_deref(), Some("plate"));

    // A digit too few in the province's number: a mistake, until the person
    // says that the vehicle is foreign.
    let typed = |foreign_plate| Ask {
        plate: Some("3 ABC 34".into()),
        foreign_plate,
        ..driven(&id)
    };
    for said in [None, Some(false)] {
        let wrong = despatch::file(&world.ctx, typed(said))
            .await
            .expect_err("a plate that is not a Turkish one");
        assert_eq!(wrong.code, "edocument.plate_not_turkish");
        assert_eq!(wrong.field.as_deref(), Some("plate"));
        assert_eq!(wrong.params["about"], "3 ABC 34");
    }

    // Nothing above took a number.
    let first = despatch::file(&world.ctx, driven(selected)).await?;
    assert_eq!(first.number, "EIR2026000000001");
    assert_eq!(first.filename, "EIR2026000000001.xml");
    let checked = despatch::check(&first.xml)?;
    assert_eq!(checked.profile, "TEMELIRSALIYE");
    assert_eq!(checked.type_code, "SEVK");
    assert_eq!(checked.number, first.number);
    // Typed as 34 ABC 34: LicensePlateIDSchemeIDCheck takes no spaces, and
    // the plate says which kind it is.
    assert_eq!(checked.plate.as_deref(), Some("34ABC34"));
    assert!(
        first
            .xml
            .contains(r#"<cbc:LicensePlateID schemeID="PLAKA">34ABC34</cbc:LicensePlateID>"#)
    );
    assert!(first.xml.contains("Deniz Su"));
    assert!(first.xml.contains(">BUFFER pH 7 buffer<"), "{}", first.xml);
    assert!(first.xml.contains(r#"unitCode="KGM""#));
    // No hour was typed: the file says when the note was written.
    assert!(first.xml.contains(":00</cbc:ActualDespatchTime>"));

    let second = despatch::file(
        &world.ctx,
        Ask {
            plate: Some("06 XYZ 06".into()),
            driver_first_name: Some("Veli".into()),
            ..driven(&id)
        },
    )
    .await?;
    assert_eq!(second.xml, first.xml);
    assert!(!second.xml.contains("06XYZ06"));
    assert!(!second.xml.contains("Veli"));
    Ok(())
}

#[tokio::test]
async fn a_foreign_plate_is_one_the_person_says_is_foreign() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let customer = company(&world, "Deniz Su", "1111111114").await?;
    let id = shipped(&world, &customer).await?;
    let file = despatch::file(
        &world.ctx,
        Ask {
            plate: Some("CB 1234 AB".into()),
            foreign_plate: Some(true),
            ..driven(&id)
        },
    )
    .await?;
    let foreign = r#"<cbc:LicensePlateID schemeID="YABANCIPLAKA">CB1234AB</cbc:LicensePlateID>"#;
    assert!(file.xml.contains(foreign), "{}", file.xml);
    // Another plate typed later changes neither the plate nor the answer.
    let again = despatch::file(&world.ctx, driven(&id)).await?;
    assert_eq!(again.xml, file.xml);

    // A row written before anybody was asked keeps the file it had.
    world
        .handle
        .conn()
        .query("UPDATE edocument_despatch SET foreign_plate = NONE, xml = NONE")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let older = despatch::file(&world.ctx, driven(&id)).await?;
    assert_eq!(older.xml, file.xml);
    Ok(())
}

/// Everything that can name a person is hidden where the write is recorded.
#[test]
fn the_carrier_is_concealed_like_the_driver() {
    let action = xlarge_module_edocument::actions::definitions()
        .into_iter()
        .find(|action| action.name == "edocument.download_despatch")
        .expect("the action");
    for field in [
        "driverFirstName",
        "driverFamilyName",
        "driverNumber",
        "carrierName",
        "carrierTaxNumber",
    ] {
        assert!(
            action.personal.contains(&field),
            "{field} is in plain sight"
        );
    }
}

/// The file is what was handed over that day, not what the cards say now.
#[tokio::test]
async fn a_despatch_keeps_its_bytes_after_the_cards_change() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let customer = company(&world, "Deniz Su", "1111111114").await?;
    let id = shipped(&world, &customer).await?;
    let first = despatch::file(&world.ctx, driven(&id)).await?;

    let change = async |sql: &str| {
        world
            .handle
            .conn()
            .query(sql.to_string())
            .bind(("customer", customer.clone()))
            .await
            .map_err(AppError::from)?
            .check()
            .map(|_| ())
            .map_err(AppError::from)
    };
    change(
        "UPDATE type::record('partner', $customer) SET
             name = 'Deniz Su ve Ortaklari', district = 'Bornova', city = 'Izmir',
             address = 'Yeni Sokak 1', zip = '35100', version += 1;
         UPDATE invoice_identity SET legal_name = 'Another Name', district = 'Besiktas',
             version += 1;",
    )
    .await?;
    let again = despatch::file(&world.ctx, driven(&id)).await?;
    assert_eq!(again.number, first.number);
    assert_eq!(again.xml, first.xml);

    // One from before the file was kept is written from the cards of the day
    // it is asked for, and from then on it is kept too.
    change("UPDATE edocument_despatch SET xml = NONE").await?;
    let older = despatch::file(&world.ctx, driven(&id)).await?;
    assert_eq!(older.number, first.number);
    assert!(older.xml.contains("Deniz Su ve Ortaklari"), "{}", older.xml);
    change("UPDATE type::record('partner', $customer) SET name = 'Third Name', version += 1;")
        .await?;
    let kept = despatch::file(&world.ctx, driven(&id)).await?;
    assert_eq!(kept.xml, older.xml);
    Ok(())
}

/// A despatch advice from before the rules has its number and what was typed
/// then, and no file kept. The goods left long ago: its file is given with
/// what there is, whatever the seller, the customer or the row lacks, and it
/// is kept from the day it lacks nothing.
#[tokio::test]
async fn one_issued_before_the_rules_is_given_whatever_it_lacks() -> Result<()> {
    let world = ready().await?;
    let customer = bare(&world, "Deniz Su").await?;
    let id = shipped(&world, &customer).await?;
    let write = async |sql: &str| {
        world
            .handle
            .conn()
            .query(sql.to_string())
            .bind(("id", id.clone()))
            .bind(("customer", customer.clone()))
            .await
            .map_err(AppError::from)?
            .check()
            .map(|_| ())
            .map_err(AppError::from)
    };
    // As the version before this one left it.
    write(
        "CREATE type::record('edocument_despatch', $id) SET
             number = 'EIR2026000000007', plate = '34 ABC 34';",
    )
    .await?;
    let asked = || Ask {
        id: id.clone(),
        ..Ask::default()
    };

    // Neither party is whole, and nobody was asked who carried the goods.
    let given = despatch::file(&world.ctx, asked()).await?;
    assert_eq!(given.number, "EIR2026000000007");
    assert!(given.xml.contains("<cbc:Name>Deniz Su</cbc:Name>"));
    assert!(given.xml.contains(">34ABC34</cbc:LicensePlateID>"));
    assert!(!broken(&given.xml)?.is_empty(), "it is not whole");
    // And it says so, with everything a new one would be refused for.
    let said = |given: &despatch::DespatchFile| -> Vec<String> {
        given.missing.iter().map(|one| one.code.clone()).collect()
    };
    assert_eq!(given.state, "incomplete");
    assert_eq!(
        said(&given),
        [
            "invoice.file_needs_own_name",
            "invoice.file_needs_own_tax_number",
            "invoice.file_needs_own_city",
            "invoice.file_needs_own_district",
            "invoice.file_needs_tax_number",
            "invoice.file_needs_city",
            "invoice.file_needs_district",
            "edocument.despatch_needs_zip",
            "edocument.despatch_needs_carrier",
        ]
    );
    assert_eq!(given.missing[4].params["partner"], "Deniz Su");

    // One thing after another is filled in, and each time it is given.
    whole_seller(&world).await?;
    for change in [
        "tax_number = '1111111114'",
        "city = 'Izmir'",
        "district = 'Konak'",
        "zip = '35250'",
    ] {
        write(&format!(
            "UPDATE type::record('partner', $customer) SET {change}, version += 1;"
        ))
        .await?;
        let given = despatch::file(&world.ctx, asked()).await?;
        assert_eq!(given.number, "EIR2026000000007", "after {change}");
    }
    let given = despatch::file(&world.ctx, asked()).await?;
    let left: Vec<_> = broken(&given.xml)?
        .iter()
        .map(|one| one.rule.name)
        .collect();
    assert_eq!(left, ["DespatchCarrierDriverCheck"], "{}", given.xml);
    assert_eq!(said(&given), ["edocument.despatch_needs_carrier"]);

    // Who drove is typed now. The file is whole, and from here on it stays.
    let whole = despatch::file(&world.ctx, driven(&id)).await?;
    assert_eq!(whole.number, "EIR2026000000007");
    assert!(broken(&whole.xml)?.is_empty(), "{}", whole.xml);
    assert_eq!((whole.state.as_str(), said(&whole).len()), ("kept", 0));
    write("UPDATE type::record('partner', $customer) SET name = 'Third Name', version += 1;")
        .await?;
    let again = despatch::file(&world.ctx, asked()).await?;
    assert_eq!(again.xml, whole.xml);
    Ok(())
}

/// The answer of the action and the screen it opens say the same: this file is
/// not kept, and what it lacks. A plate that was stored with a letter GIB does
/// not take stays, and is said to.
#[tokio::test]
async fn an_old_advice_that_is_not_whole_is_said_to_be() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let customer = company(&world, "Deniz Su", "1111111114").await?;
    let id = shipped(&world, &customer).await?;
    world
        .handle
        .conn()
        .query(
            "CREATE type::record('edocument_despatch', $id) SET
                 number = 'EIR2025000000003', plate = '34.ABC.34';",
        )
        .bind(("id", id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let action = xlarge_module_edocument::actions::definitions()
        .into_iter()
        .find(|action| action.name == "edocument.download_despatch")
        .expect("the action");
    let answer = (action.handler)(world.ctx.clone(), serde_json::json!({ "id": id })).await?;
    assert_eq!(answer["state"], "incomplete");
    let codes: Vec<_> = answer["missing"]
        .as_array()
        .expect("what it lacks")
        .iter()
        .map(|one| one["code"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        codes,
        [
            "edocument.despatch_needs_carrier",
            "edocument.despatch_plate_stays"
        ]
    );
    assert_eq!(answer["missing"][1]["params"]["about"], "34.ABC.34");

    let (_, screen) = xlarge_module_edocument::SURFACES
        .iter()
        .find(|(name, _)| *name == "edocument.despatch_file")
        .expect("the screen");
    for part in [
        r#"rows = "/file/missing""#,
        r#"params_field = "params""#,
        r#"field = "state""#,
    ] {
        assert!(screen.contains(part), "the screen has no {part}");
    }
    Ok(())
}

/// Two people write the same advice at once, each with their own carrier. Both
/// have passed every check when the first takes the number: the other is handed
/// that same file, and one number is spent.
#[tokio::test]
async fn two_who_write_it_at_once_get_one_file() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let customer = company(&world, "Deniz Su", "1111111114").await?;
    let id = shipped(&world, &customer).await?;
    let carried = Ask {
        id: id.clone(),
        carrier_name: Some("Hizli Kargo".into()),
        carrier_tax_number: Some("1111111114".into()),
        ..Ask::default()
    };
    let turn = xlarge_platform::series::hold(&world.handle).await;
    let (first, second, ()) = tokio::join!(
        despatch::file(&world.ctx, driven(&id)),
        despatch::file(&world.ctx, carried),
        async {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            drop(turn);
        }
    );
    let (first, second) = (first?, second?);
    assert_eq!(first.number, "EIR2026000000001");
    assert_eq!(second.xml, first.xml);
    assert_ne!(
        first.xml.contains("<cac:DriverPerson>"),
        first.xml.contains("<cac:CarrierParty>"),
        "one person's answers, not half of each: {}",
        first.xml
    );
    let other = shipped(&world, &customer).await?;
    let next = despatch::file(&world.ctx, driven(&other)).await?;
    assert_eq!(next.number, "EIR2026000000002");
    Ok(())
}

#[tokio::test]
async fn late_documents_resume_the_shipping_year() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let customer = company(&world, "Deniz Su", "1111111114").await?;
    let id = shipped(&world, &customer).await?;
    let first = despatch::file(&world.ctx, driven(&id)).await?;
    assert_eq!(first.number, "EIR2026000000001");
    xlarge_platform::series::advance_to_in_period(&world.handle, "edocument.despatch", "2027", 7)
        .await?;
    let other = shipped(&world, &customer).await?;
    assert_eq!(
        despatch::file(&world.ctx, driven(&other)).await?.number,
        "EIR2026000000002"
    );
    Ok(())
}
