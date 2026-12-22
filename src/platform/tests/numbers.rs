//! Nothing in the product holds a quantity as a float.
//!
//! A float cannot hold 0.1. A hundred lines of 0.1 come to 9.999999999999998,
//! and an invoice is a cent out for a reason nobody can point at from the
//! screen. It is not a rounding question either — no rounding recovers a digit
//! that was never stored.
//!
//! So money and quantities are `rust_decimal::Decimal`, which counts in base
//! ten, and this refuses the alternative before it is written rather than after
//! somebody notices a total. The previous system had the same rule and kept it
//! by everybody remembering; this is the same rule kept by the build.
//!
//! There is a second half. A number that has to be made shorter must say by
//! which rule — `2.5` becomes `2` or `3` depending, and which one is a decision
//! a ledger lives or dies by. So a bare `.round()` is refused too: rounding
//! goes through `Rounding`, which has no default.

use std::path::{Path, PathBuf};

/// Every Rust file of the product: the platform, the modules and the apps.
///
/// Tests are left out. A test may hold a float to prove what a float does —
/// `money.rs` has one that adds a hundred tenths — and refusing that would mean
/// the reason for this rule could not be written down anywhere.
fn product_sources() -> Vec<PathBuf> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut out = Vec::new();
    let mut stack = vec![src];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("the source tree is readable") {
            let path = entry.expect("an entry").path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.is_dir() {
                // `enterprise` is the private checkout (spec 097), not this build.
                if !matches!(
                    name,
                    "target" | "node_modules" | "tests" | "web" | "benches" | "enterprise"
                ) {
                    stack.push(path);
                }
            } else if name.ends_with(".rs")
                && !matches!(name, "modernbert.rs" | "qwen3.rs" | "meaning_bench.rs")
            {
                // Not the two model files: copies of candle's model code
                // (spec 036, task 9; spec 148, part E), whose floats are a
                // model's arithmetic and never an amount, kept as upstream
                // wrote them so that they can be compared with upstream. Nor
                // the meaning bench, whose floats are recall, MRR, percentiles
                // and milliseconds — measurements, never an amount somebody is
                // paid or issued.
                out.push(path);
            }
        }
    }
    out
}

/// Where a float is not a quantity, and so is not this rule's business.
///
/// Each is here with the reason, and the list is short on purpose. A new entry
/// is somebody saying out loud that this particular number is never added to
/// another one and never shown as an amount.
const NOT_A_QUANTITY: [(&str, &str); 8] = [
    (
        "as_a_sheet_number",
        "the one place a float is the file format's own idea and not ours: \
         every number in an .xlsx is a binary float. The product's decimal is \
         converted there and only there, the conversion is refused unless the \
         value survives the crossing unchanged, and nothing reads the float \
         back — it is written into the cell. Before this, every quantity in an \
         exported spreadsheet was a text cell and `SUM` over the column \
         answered 0 (phase-2 audit)",
    ),
    (
        "fraction.as_f64()",
        "report.rs writes a JSON fraction to a sheet. It is a float already, so nothing rounds",
    ),
    (
        ".filter_map(Value::as_f64)",
        "similar.rs reads embedding coordinates for a similarity score",
    ),
    (
        "number.as_f64().map(toml::Value::Float)",
        "pages.rs converts screen properties to TOML after trying an integer. Amounts cross as strings",
    ),
    (
        "seconds_f64",
        "how long something took, for a log line. Nobody invoices it",
    ),
    ("as_secs_f64", "the same, from a `Duration`"),
    (
        "f64::consts",
        "a mathematical constant, not an amount of anything",
    ),
    (
        "percent_from_usage",
        "how busy the processors are, as sysinfo reports it: a gauge from 0 \
         to 100 that Harbor truncates to a whole percent for the home screen \
         and for status. It is never money, never stock, and never added to \
         another number",
    ),
];

#[test]
fn nothing_in_the_product_holds_a_quantity_as_a_float() {
    let excused: Vec<&str> = NOT_A_QUANTITY.iter().map(|(what, _)| *what).collect();
    let mut floats: Vec<String> = Vec::new();

    for path in product_sources() {
        // A module's tests in a file of their own are not the product, as the
        // same tests written inside the module are not.
        if path.file_name().is_some_and(|name| name == "tests.rs") {
            continue;
        }
        let whole = std::fs::read_to_string(&path).expect("a source file");
        let text = xlarge_platform::scan::without_its_tests(&whole);
        let text = text.as_str();
        for (number, line) in text.lines().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") || trimmed.starts_with("///") || trimmed.starts_with("*") {
                continue;
            }
            if excused.iter().any(|what| line.contains(what)) {
                continue;
            }
            for shape in [
                ": f64", ": f32", "as f64", "as f32", "as_f64", "<f64>", "<f32>", "f64::", "f32::",
            ] {
                if line.contains(shape) {
                    floats.push(format!(
                        "{}:{} holds a float: {}",
                        path.display(),
                        number + 1,
                        line.trim()
                    ));
                }
            }
        }
    }

    assert!(
        floats.is_empty(),
        "an amount is never a float — a float cannot hold 0.1, and a hundred of \
         them come to 9.999999999999998:\n{}\n\n\
         Use `Money` or `Quantity`, which count in base ten. If the number is \
         genuinely not a quantity — a duration for a log line, a mathematical \
         constant — add it to NOT_A_QUANTITY in this file with the reason.",
        floats.join("\n")
    );
}

#[test]
fn a_rounding_policy_is_named_wherever_a_number_is_rounded() {
    // `2.5` becomes `2` or `3` depending on a rule, and which rule is the
    // difference between a ledger that drifts upward over a year and one that
    // does not. A bare `.round()` picks one silently, so the product does not
    // call it: `Rounding` has no default, and naming it is how the decision
    // gets made by somebody rather than by a library.
    let mut unnamed: Vec<String> = Vec::new();

    for path in product_sources() {
        let whole = std::fs::read_to_string(&path).expect("a source file");
        let text = xlarge_platform::scan::without_its_tests(&whole);
        let text = text.as_str();
        for (number, line) in text.lines().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") || trimmed.starts_with("///") {
                continue;
            }
            for bare in [".round()", ".ceil()", ".floor()", ".trunc()", ".round_dp("] {
                // `round_dp_with_strategy` names its rule, and is what
                // `Rounding::apply` calls; `round_dp` alone does not.
                if line.contains(bare) && !line.contains("round_dp_with_strategy") {
                    unnamed.push(format!(
                        "{}:{} rounds without saying how: {}",
                        path.display(),
                        number + 1,
                        line.trim()
                    ));
                }
            }
        }
    }

    assert!(
        unnamed.is_empty(),
        "a number that is made shorter must say by which rule:\n{}\n\n\
         Use `Rounding::HalfUp`, `HalfEven`, `Down` or `Up` — whichever is right \
         for what the number is for — through `Money::round`, `Quantity::round` \
         or `Rounding::apply`. Bankers' rounding for a ledger, half-up for a \
         price a person reads, down for a quantity issued to work.",
        unnamed.join("\n")
    );
}

#[test]
fn the_decimal_crate_is_used_rather_than_merely_declared() {
    // It was declared in Cargo.toml for a phase and a half and imported
    // nowhere, which is a dependency nobody is carrying for a reason. This is
    // the line that would have said so.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let manifest =
        std::fs::read_to_string(root.join("Cargo.toml")).expect("the workspace manifest");
    assert!(
        manifest.contains("rust_decimal"),
        "the workspace no longer declares rust_decimal"
    );
    let used = product_sources().iter().any(|path| {
        std::fs::read_to_string(path)
            .map(|text| text.contains("rust_decimal::"))
            .unwrap_or(false)
    });
    assert!(
        used,
        "rust_decimal is declared and nothing imports it. Either the product \
         counts in base ten or it stops saying it does: use it, or take the \
         line out of Cargo.toml."
    );
}

/// A decimal survives the database, and the database counts in base ten too.
///
/// Rust holding an exact number is only half the promise: it is stored,
/// summed and read back by SurrealDB, and a float anywhere on that path loses
/// the digit just the same. Measured rather than assumed — `TYPE decimal` and
/// `rust_decimal::Decimal` carry it both ways, and the database's own
/// `math::sum` over a hundred tenths answers exactly ten.
#[tokio::test]
async fn a_decimal_goes_into_the_database_and_comes_back_the_same() {
    use rust_decimal::Decimal;
    use xlarge_platform::db::{Db, TenantId};

    let db = Db::in_memory().await.expect("a database");
    let tenant = db
        .tenant(&TenantId::parse("acme").expect("a tenant id"))
        .await
        .expect("a workspace");
    tenant
        .conn()
        .query("DEFINE TABLE reading SCHEMAFULL; DEFINE FIELD n ON reading TYPE decimal;")
        .await
        .expect("the schema is sent")
        .check()
        .expect("the schema applies");

    // Bound from Rust, read back from the database.
    let sent = Decimal::from_str_exact("0.1").expect("a tenth");
    tenant
        .conn()
        .query("CREATE reading:one SET n = $n")
        .bind(("n", sent))
        .await
        .expect("the row is sent")
        .check()
        .expect("the row is written");
    let back: Vec<Decimal> = tenant
        .conn()
        .query("SELECT VALUE n FROM reading:one")
        .await
        .expect("the read is sent")
        .take(0)
        .expect("a number");
    assert_eq!(back.first().map(Decimal::to_string).as_deref(), Some("0.1"));

    // And the database's own arithmetic. In f64 this sum is
    // 9.999999999999998; if it were ever that here, every stock figure and
    // every invoice total would inherit it, because both are sums the database
    // does rather than sums Rust does.
    for _ in 0..100 {
        tenant
            .conn()
            .query("CREATE tenth SET n = 0.1dec")
            .await
            .expect("sent")
            .check()
            .expect("written");
    }
    let total: Vec<Decimal> = tenant
        .conn()
        .query("SELECT VALUE math::sum(n) FROM tenth GROUP ALL")
        .await
        .expect("the sum is sent")
        .take(0)
        .expect("a sum");
    assert_eq!(
        total.first().copied(),
        Some(Decimal::from(10)),
        "the database must count in base ten as well"
    );
}

/// The screen does not turn an amount into a float on the way to a person.
///
/// Rule 13 stops at the wire, and for a phase and a half that was where
/// everybody looked. `src/apps/web/src/workspace.ts` is where a value becomes
/// what somebody reads, and it did `Number(value)` on the way — which rounds a
/// long decimal and loses digits past 2^53 on a money amount. The product was
/// careful with decimals for three layers and then spent one on a float in the
/// last six inches.
///
/// Narrow on purpose: this is one file, the one that formats, not a scan of the
/// client. A conversion belongs somewhere; it does not belong between a decimal
/// and a person.
#[test]
fn the_screen_does_not_turn_an_amount_into_a_float_on_the_way_to_a_person() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("src/apps/web/src/workspace.ts");
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
    assert!(
        text.contains("Intl.NumberFormat"),
        "this is reading the wrong file, or the formatting moved: nothing here formats a number"
    );

    let mut found: Vec<(usize, String)> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        // A doc comment about the rule is not a breach of it. The first draft
        // of this check reported the paragraph explaining why the conversion
        // was removed, which is the shape of a scan that reads text rather than
        // code and does not say so.
        if trimmed.starts_with("//") || trimmed.starts_with('*') || trimmed.starts_with("/*") {
            continue;
        }
        let code = trimmed.split("//").next().unwrap_or("");
        if code.contains("Number(") || code.contains("parseFloat(") || code.contains("parseInt(") {
            found.push((n + 1, line.trim().to_string()));
        }
    }
    assert!(
        found.is_empty(),
        "a number reaches a person through {} without going through a float, and these turn one \
         back into a float on the way:\n{:#?}\n\
         `Intl.NumberFormat` takes the decimal string itself, so the whole part survives \
         however long it is. The fraction is the other test's business.",
        path.display(),
        found
    );
}

/// A formatter that shows a plain number says how many fraction digits it will
/// print.
///
/// The float was only half of it. `Intl.NumberFormat` takes a decimal string
/// and then rounds it to **three** fraction digits, because that is its
/// default and nothing here overrode it. So a unit factor of 0.000001 — legal,
/// the schema asserts only that a factor is above zero — printed as `0`, which
/// is the one value that unit's own comment says would make every quantity it
/// converts come out zero. 1.23456789 printed as 1,235. No error, no warning:
/// a rounded number looks exactly like a number.
///
/// Money is exempt and says so in its own line: `style: "currency"` takes its
/// fraction digits from the currency, which is what an amount should show. A
/// figure needing more precision than its currency has is a `decimal`.
#[test]
fn a_formatter_that_shows_a_plain_number_names_how_many_digits_it_keeps() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("src/apps/web/src/workspace.ts");
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));

    const MADE: &str = "new Intl.NumberFormat(";
    let mut silent: Vec<String> = Vec::new();
    let mut seen = 0usize;
    let mut from = 0usize;
    // Each construction read to its own closing bracket rather than to the end
    // of the line: every one of these is written across four lines, and a scan
    // that reads one line of a four-line call reports clean about code it did
    // not see.
    while let Some(at) = text[from..].find(MADE) {
        let start = from + at;
        let mut depth = 0usize;
        let mut end = start;
        for (offset, ch) in text[start..].char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = start + offset;
                        break;
                    }
                }
                _ => {}
            }
        }
        assert!(end > start, "unbalanced brackets after {MADE} in {path:?}");
        let call = &text[start..=end];
        seen += 1;
        let currency = call.contains("style: \"currency\"");
        let named = call.contains("maximumFractionDigits");
        if !currency && !named {
            let line = text[..start].lines().count();
            silent.push(format!("line {line}: {}", call.replace('\n', " ")));
        }
        from = end;
    }

    assert!(
        seen >= 3,
        "this is reading the wrong file, or the formatting moved: {seen} formatters found in {}",
        path.display()
    );
    assert!(
        silent.is_empty(),
        "a formatter in {} neither shows money nor says how many fraction digits it keeps, so it \
         keeps three and rounds the rest away silently:\n{:#?}\n\
         Name `maximumFractionDigits`, or use `style: \"currency\"` and let the currency decide.",
        path.display(),
        silent
    );
}
