use super::*;

fn at(year: i32, month: u32, day: u32, hour: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, 0, 0)
        .single()
        .expect("a moment")
}

#[test]
fn every_day_at_eight_in_istanbul_is_five_in_utc() {
    // 14 October 2026, a Wednesday, ten in the morning in Istanbul.
    let now = at(2026, 10, 14, 7);
    let next = next_after("day", 8, None, None, now, "Europe/Istanbul").expect("a time");
    assert_eq!(next, at(2026, 10, 15, 5));
    let next = next_after("day", 11, None, None, now, "Europe/Istanbul").expect("a time");
    assert_eq!(next, at(2026, 10, 14, 8));
}

#[test]
fn a_week_s_day_and_a_month_s_day_are_found() {
    let now = at(2026, 10, 14, 7);
    // Monday the 19th, at eight there.
    let next = next_after("week", 8, Some(1), None, now, "Europe/Istanbul").expect("a time");
    assert_eq!(next, at(2026, 10, 19, 5));
    // The first of November.
    let next = next_after("month", 8, None, Some(1), now, "Europe/Istanbul").expect("a time");
    assert_eq!(next, at(2026, 11, 1, 5));
}

#[test]
fn addresses_are_read_as_typed_and_held_to_ten() {
    let found = addresses_of("Ali@Example.com, veli@example.com;ali@example.com\nx@y.co")
        .expect("addresses");
    assert_eq!(found, ["ali@example.com", "veli@example.com", "x@y.co"]);
    assert_eq!(
        addresses_of("not an address").expect_err("refused").code,
        "field.not_an_email"
    );
    let many: Vec<String> = (0..11).map(|n| format!("p{n}@example.com")).collect();
    assert_eq!(
        addresses_of(&many.join(",")).expect_err("refused").code,
        "reports.too_many_addresses"
    );
}
