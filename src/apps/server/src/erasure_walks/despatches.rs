//! Erasing who drove and who carried from an e-despatch, once the law no longer
//! keeps it.

use super::*;

/// A carrier may be a person: a name and an identity number of eleven digits.
/// Both go with the driver's when the document is past its ten years.
#[tokio::test]
async fn an_old_despatch_forgets_its_driver_and_its_carrier() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let manager = fixture.joins(Role::Manager).await;
    let id = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
    server(&fixture)
        .await
        .conn()
        .query(
            "CREATE type::record('edocument_despatch', $id) SET
                 number = 'EIR2010000000001', plate = '34 ABC 34',
                 driver_first_name = 'Mehmet', driver_family_name = 'Demir',
                 driver_number = '10000000146',
                 carrier_name = 'Hasan Kaya Nakliyat', carrier_tax_number = '10000000078',
                 xml = '<DespatchAdvice>Mehmet Demir</DespatchAdvice>',
                 written_at = d'2010-01-01T00:00:00Z';",
        )
        .bind(("id", id))
        .await
        .expect("a despatch")
        .check()
        .expect("kept");

    call(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    let step = waiting_step(&fixture, &manager).await;
    call(
        &fixture,
        &manager,
        "approvals.decide",
        serde_json::json!({ "step": step, "decision": "approved" }),
    )
    .await;

    let rows = everything(&fixture, "edocument_despatch").await;
    assert!(
        rows.contains("EIR2010000000001"),
        "the document stays: {rows}"
    );
    for gone in [
        "Mehmet",
        "Demir",
        "10000000146",
        "Hasan Kaya",
        "10000000078",
    ] {
        assert!(!rows.contains(gone), "{gone} is still there: {rows}");
    }
}
