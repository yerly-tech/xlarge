use super::a_sum;

#[test]
fn a_sum_of_an_unexpected_kind_names_the_kind_never_the_amount() {
    let err = a_sum(&serde_json::json!(12345.67)).expect_err("a number is not the sum's text");
    assert_eq!(err.code, "action.bad_output");
    assert!(!format!("{err}").contains("12345"), "{err}");
    assert!(
        err.params.values().all(|value| !value.contains("12345")),
        "{:?}",
        err.params
    );
    assert_eq!(err.params.get("kind").map(String::as_str), Some("number"));
}
