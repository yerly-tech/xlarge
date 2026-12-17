use super::*;

fn may(_: &str) -> Result<()> {
    Ok(())
}

#[test]
fn a_reference_is_a_whole_value_of_this_run_and_stands_for_one_record() {
    let mut references = References::for_a_run();
    let one = references.keep("book.get", &serde_json::json!({ "id": "partner:one" }));
    let only = references.keep(
        "book.find",
        &serde_json::json!({ "items": [{ "id": "product:only" }], "next": null }),
    );
    let two = references.keep(
        "book.find",
        &serde_json::json!({ "items": [{ "id": "a" }, { "id": "b" }] }),
    );
    assert_eq!(reference(&one), Some((references.run.as_str(), 1)));
    for not in [
        "@",
        "@1",
        "@abc.1",
        "@ABCDEF.1",
        "a@abcdef.1",
        "@abcdef.1 ",
        "@abcdef.12345",
        "@abcdef.x",
        "info@acme.example",
    ] {
        assert_eq!(reference(not), None, "{not}");
    }
    let input = serde_json::json!({
        "partner": one,
        "lines": [{ "product": only, "note": format!("call {one} back") }],
    });
    assert_eq!(
        references.put_in(input, &may).expect("resolved"),
        serde_json::json!({
            "partner": "partner:one",
            "lines": [{ "product": "product:only", "note": format!("call {one} back") }],
        })
    );
    let run = references.run.clone();
    for (unclear, code) in [
        (two.clone(), "agent.unclear_reference"),
        (format!("@{run}.4"), "agent.unclear_reference"),
        (format!("@{run}.0"), "agent.unclear_reference"),
        ("@zzzzzz.1".to_string(), "agent.not_this_run"),
    ] {
        let err = references
            .put_in(serde_json::json!({ "id": unclear }), &may)
            .expect_err(&unclear);
        assert_eq!(err.code, code, "{unclear}");
    }
    // Resolved with the person's authority at every use.
    let err = references
        .put_in(serde_json::json!({ "id": one }), &|_| {
            Err(AppError::forbidden("action.not_allowed"))
        })
        .expect_err("no longer the person's");
    assert_eq!(err.code, "action.not_allowed");
}

#[test]
fn two_runs_draw_two_tags() {
    let first = References::for_a_run();
    let second = References::for_a_run();
    assert_eq!(first.run.len(), TAG);
    assert_ne!(first.run, second.run);
}

/// A run's tag cannot read as a Turkish plate. One drawn as `66hry5`
/// made `@66hry5.1`, and the guard refused the product's own reference
/// before a byte was sent (spec 148, 7a): the first character is a
/// letter, and a plate's two leading digits are never there.
#[test]
fn a_run_tag_is_never_a_plate() {
    for _ in 0..2_000 {
        let mut references = References::for_a_run();
        let told = references.keep("records.list", &serde_json::json!({ "id": "record:one" }));
        assert!(
            guard::patterns(&told, true).is_empty(),
            "{told} reads as a pattern"
        );
    }
}

/// Part C's references (`@n1`, `@p1`) are whole values of this run too: a
/// tool given one is given the record or the value the person's words
/// stood for, and a made-up one is refused.
#[test]
fn a_name_or_a_value_reference_is_resolved_only_in_its_own_run() {
    let mut references = References::for_a_run();
    let name = references.keep_name("partner:one", "Kafe Ada");
    let value = references.keep_value("ada@example.com");
    assert_eq!(name, "@n1");
    assert_eq!(value, "@p1");
    assert_eq!(references.keep_name("partner:one", "Kafe Ada"), "@n1");
    assert_eq!(references.keep_value("ada@example.com"), "@p1");
    assert_eq!(
        references
            .put_in(
                serde_json::json!({
                    "partner": name,
                    "filter": value,
                    "note": format!("{name} and {value}"),
                }),
                &may,
            )
            .expect("resolved"),
        serde_json::json!({
            "partner": "partner:one",
            "filter": "ada@example.com",
            "note": "@n1 and @p1",
        })
    );
    for unclear in ["@n2", "@p2", "@n0", "@p0", "@n9999"] {
        let err = references
            .put_in(serde_json::json!({ "id": unclear }), &may)
            .expect_err(unclear);
        assert_eq!(err.code, "agent.unclear_reference", "{unclear}");
    }
}

/// A report's result set is one reference of its own (`@r1`), and a tool
/// that takes a set is handed its rows only in this run.
#[test]
fn a_result_set_reference_stands_for_its_rows_in_its_own_run() {
    let mut references = References::for_a_run();
    let set = references.keep_set(
        &[
            serde_json::json!({ "id": "partner:one" }),
            serde_json::json!({ "id": "partner:two" }),
        ],
        "report.title.partners",
    );
    assert_eq!(set, "@r1");
    assert_eq!(
        references
            .put_in(serde_json::json!({ "ids": set }), &may)
            .expect("resolved"),
        serde_json::json!({
            "ids": [
                { "id": "partner:one" },
                { "id": "partner:two" },
            ],
        })
    );
    let err = references
        .put_in(serde_json::json!({ "ids": "@r2" }), &may)
        .expect_err("another run's set");
    assert_eq!(err.code, "agent.unclear_reference");
}

/// The screen draws a reference in the model's words as a label: a set's
/// title and count, a record's display name, a pattern's value, or an
/// answer's action and count. Nothing here goes back to a model.
#[test]
fn every_kind_of_reference_is_labelled_for_the_person() {
    let mut references = References::for_a_run();
    let record = references.keep(
        "partners.get",
        &serde_json::json!({ "id": "partner:one", "name": "Kafe Ada" }),
    );
    let list = references.keep(
        "partners.list",
        &serde_json::json!({ "rows": [{ "id": "partner:one" }, { "id": "partner:two" }] }),
    );
    let name = references.keep_name("partner:one", "Kafe Ada");
    let value = references.keep_value("ada@example.com");
    let set = references.keep_set(
        &[serde_json::json!({ "id": "partner:one" })],
        "report.title.partners",
    );
    let labels = references.labels();

    assert_eq!(
        labels.get(&record),
        Some(&ReferenceLabel::Record {
            name: "Kafe Ada".into()
        })
    );
    assert_eq!(
        labels.get(&list),
        Some(&ReferenceLabel::Answer {
            action: "partners.list".into(),
            count: 2,
        })
    );
    assert_eq!(
        labels.get(&name),
        Some(&ReferenceLabel::Record {
            name: "Kafe Ada".into()
        })
    );
    assert_eq!(
        labels.get(&value),
        Some(&ReferenceLabel::Value {
            value: "ada@example.com".into()
        })
    );
    assert_eq!(
        labels.get(&set),
        Some(&ReferenceLabel::ResultSet {
            title: "report.title.partners".into(),
            count: 1,
        })
    );
    // The wire's shape, which the screen reads.
    let json = serde_json::to_value(labels.get(&set).expect("the set")).expect("json");
    assert_eq!(json["kind"], "resultSet");
    assert_eq!(json["title"], "report.title.partners");
    assert_eq!(json["count"], 1);
}

#[test]
fn a_masked_field_is_masked_however_it_is_spelled_and_nothing_stays_nothing() {
    let answer = serde_json::json!({
        "items": [{ "name": "Mira", "tax_number": "123", "phone": null, "code": "C-1" }],
    });
    let shown = masked(answer, &["taxNumber".into(), "name".into(), "phone".into()]);
    assert_eq!(
        shown,
        serde_json::json!({
            "items": [{ "name": MASKED, "tax_number": MASKED, "phone": null, "code": "C-1" }],
        })
    );
}
