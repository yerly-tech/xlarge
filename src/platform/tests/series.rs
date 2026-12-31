//! Numbers with no gaps, taken by a hundred callers at once.

use std::collections::BTreeSet;

use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::identity;
use xlarge_platform::series::{self, NewSeries, Reset};

async fn ready() -> Result<Handle> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    Ok(handle)
}

fn invoices() -> NewSeries {
    NewSeries {
        key: "invoice".into(),
        prefix: "INV-".into(),
        padding: 6,
        reset: Reset::Yearly,
        show_period: true,
    }
}

// On several threads. The runtime a plain `#[tokio::test]` gets has one, so
// the hundred took turns and never met: this passed while a server, which has
// a thread per core, answered two creates in five `db.conflict` — two hundred
// partners made at once, one hundred and twenty refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_hundred_callers_at_once_receive_a_hundred_different_numbers() -> Result<()> {
    let handle = ready().await?;
    series::ensure(&handle, invoices()).await?;

    // All hundred are launched before any of them finishes, which is the only
    // way this test says anything at all. One instant for all of them, so a
    // run across New Year still draws from one period.
    let now = series::at(2026, 10, 14, 9);
    let mut work = Vec::new();
    for _ in 0..100 {
        let handle = handle.clone();
        work.push(tokio::spawn(async move {
            series::next_at(&handle, "invoice", "Europe/Istanbul", now).await
        }));
    }

    let mut numbers = Vec::new();
    for task in work {
        numbers.push(task.await.expect("the task ran")?);
    }

    let unique: BTreeSet<&String> = numbers.iter().collect();
    assert_eq!(unique.len(), 100, "no number was handed out twice");

    // And no gaps: the hundred are exactly one to a hundred.
    let mut counts: Vec<i64> = numbers
        .iter()
        .map(|number| {
            number
                .rsplit('-')
                .next()
                .expect("a count")
                .parse()
                .expect("a number")
        })
        .collect();
    counts.sort_unstable();
    assert_eq!(
        counts,
        (1..=100).collect::<Vec<i64>>(),
        "a gap is a question somebody has to answer"
    );
    Ok(())
}

/// A series nobody has declared yet, declared and drawn from by fifty callers
/// at once: the first fifty partners of a workspace, made together. Each finds
/// no series and makes one; the database lets one of them, and the others are
/// answered with it rather than refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn fifty_callers_declaring_one_series_at_once_share_it() -> Result<()> {
    let handle = ready().await?;
    let mut work = Vec::new();
    for _ in 0..50 {
        let handle = handle.clone();
        work.push(tokio::spawn(async move {
            series::ensure(&handle, invoices()).await?;
            series::next(&handle, "invoice", "Europe/Istanbul").await
        }));
    }
    let mut numbers = BTreeSet::new();
    for task in work {
        numbers.insert(task.await.expect("the task ran")?);
    }
    assert_eq!(numbers.len(), 50, "fifty callers, fifty numbers");
    assert_eq!(series::list(&handle).await?.len(), 1, "one series");
    Ok(())
}

#[tokio::test]
async fn looking_at_the_next_number_does_not_take_it() -> Result<()> {
    let handle = ready().await?;
    series::ensure(&handle, invoices()).await?;

    let shown = series::preview(&handle, "invoice", "Europe/Istanbul").await?;
    let shown_again = series::preview(&handle, "invoice", "Europe/Istanbul").await?;
    assert_eq!(
        shown, shown_again,
        "a form drawn twice shows the same number"
    );

    let taken = series::next(&handle, "invoice", "Europe/Istanbul").await?;
    assert_eq!(taken, shown, "and the number shown is the number given");

    let after = series::preview(&handle, "invoice", "Europe/Istanbul").await?;
    assert_ne!(after, taken);
    Ok(())
}

#[tokio::test]
async fn a_series_keeps_its_count_when_it_is_declared_again() -> Result<()> {
    let handle = ready().await?;
    let now = series::at(2026, 10, 14, 9);
    series::ensure(&handle, invoices()).await?;
    series::next_at(&handle, "invoice", "Europe/Istanbul", now).await?;
    series::next_at(&handle, "invoice", "Europe/Istanbul", now).await?;

    // A module declaring its series at every boot must not restart anybody's
    // invoice numbers, and must not quietly change their shape either.
    let again = series::ensure(
        &handle,
        NewSeries {
            prefix: "DIFFERENT-".into(),
            padding: 3,
            ..invoices()
        },
    )
    .await?;
    assert_eq!(again.next, 2, "the count stands");
    assert_eq!(
        again.prefix, "INV-",
        "and so does the shape a customer chose"
    );

    let third = series::next_at(&handle, "invoice", "Europe/Istanbul", now).await?;
    assert!(third.ends_with("000003"), "{third}");
    Ok(())
}

#[tokio::test]
async fn a_number_series_is_the_tenants_own() -> Result<()> {
    let db = Db::in_memory().await?;
    let acme = db.tenant(&TenantId::parse("acme")?).await?;
    let globex = db.tenant(&TenantId::parse("globex")?).await?;
    identity::migrate(&acme).await?;
    identity::migrate(&globex).await?;
    series::ensure(&acme, invoices()).await?;
    series::ensure(&globex, invoices()).await?;

    for _ in 0..3 {
        series::next(&acme, "invoice", "Europe/Istanbul").await?;
    }
    let theirs = series::next(&globex, "invoice", "Europe/Istanbul").await?;
    assert!(
        theirs.ends_with("000001"),
        "{theirs}: one tenant's count is not another's"
    );
    Ok(())
}

#[tokio::test]
async fn a_series_nobody_declared_says_so() -> Result<()> {
    let handle = ready().await?;
    let err = series::next(&handle, "nothing", "UTC")
        .await
        .expect_err("there is no such series");
    assert_eq!(err.code, "series.unknown");
    assert_eq!(err.status, 404);
    Ok(())
}

#[tokio::test]
async fn the_count_starts_again_when_the_period_does() -> Result<()> {
    let handle = ready().await?;
    let before = series::at(2025, 12, 31, 20);
    let january = series::at(2026, 1, 2, 9);
    series::ensure(&handle, invoices()).await?;
    series::next_at(&handle, "invoice", "Europe/Istanbul", before).await?;
    series::next_at(&handle, "invoice", "Europe/Istanbul", before).await?;

    // The turn of a year: the two numbers above were December's, and the next
    // is January's first, whatever day the suite runs on.
    let first_of_the_year = series::next_at(&handle, "invoice", "Europe/Istanbul", january).await?;
    assert!(
        first_of_the_year.ends_with("000001"),
        "{first_of_the_year}: a new year starts at one"
    );
    let this_year = series::period_at(Reset::Yearly, january, "Europe/Istanbul");
    assert!(
        first_of_the_year.contains(&this_year),
        "{first_of_the_year}"
    );
    Ok(())
}

#[tokio::test]
async fn a_caller_still_in_last_year_does_not_send_the_series_back_to_it() -> Result<()> {
    let handle = ready().await?;
    series::ensure(&handle, invoices()).await?;
    let december = series::at(2026, 12, 31, 20);
    let january = series::at(2027, 1, 1, 0);
    series::next_at(&handle, "invoice", "UTC", december).await?;

    // One caller has started the new year.
    let first = series::next_at(&handle, "invoice", "UTC", january).await?;
    assert_eq!(first, "INV-2027-000001");

    // Another decided its period a moment before midnight and lands after.
    // It used to take number one of last year again, which was already printed
    // on an invoice, and leave the series in last year, so the next caller
    // started this year a second time.
    let straggler = series::next_at(&handle, "invoice", "UTC", december).await?;
    assert_eq!(
        straggler, "INV-2027-000002",
        "the next number in the year in force"
    );
    let after = series::next_at(&handle, "invoice", "UTC", january).await?;
    assert_eq!(after, "INV-2027-000003");
    Ok(())
}

/// A number taken inside a write that is then refused goes back with it: the
/// next one taken is the one the refused write would have had, so the series
/// has no hole. And `taking` writes nothing into a query that is not a key or
/// a period.
#[tokio::test]
async fn a_number_taken_in_a_refused_write_goes_back_with_it() -> Result<()> {
    let handle = ready().await?;
    series::ensure(&handle, invoices()).await?;
    let now = series::at(2026, 10, 14, 9);
    let period = series::period_at(Reset::Yearly, now, "UTC");
    let first = series::next_at(&handle, "invoice", "UTC", now).await?;

    let take = series::taking("invoice", &period, "code")?;
    let refused = handle
        .guarded(format!(
            "{take}
             THROW '{{\"code\":\"test.refused\"}}';"
        ))
        .run()
        .await
        .err()
        .expect("the write was refused");
    assert_eq!(refused.code, "test.refused");

    let next = series::next_at(&handle, "invoice", "UTC", now).await?;
    let number = |code: &str| {
        code.rsplit('-')
            .next()
            .and_then(|n| n.parse::<i64>().ok())
            .expect("a number")
    };
    assert_eq!(number(&next), number(&first) + 1, "{first} then {next}");

    for (key, period) in [
        ("invoice'; USE DB other; --", "2026"),
        ("invoice", "2026' OR true"),
    ] {
        let err = series::taking(key, period, "code").expect_err("odd text was written");
        assert_eq!(err.code, "series.bad_key");
    }
    Ok(())
}

fn change(
    prefix: Option<&str>,
    padding: Option<i64>,
    next: Option<i64>,
    version: i64,
) -> series::Changing {
    series::Changing {
        id: "invoice".into(),
        prefix: prefix.map(str::to_string),
        padding,
        next_count: next,
        version,
    }
}

/// The owner changes a series' prefix (spec 133): the next number is the one
/// after the last, in the new shape, and nothing printed is taken again.
#[tokio::test]
async fn a_changed_prefix_takes_the_number_after_the_last() -> Result<()> {
    let handle = ready().await?;
    series::ensure(&handle, invoices()).await?;
    for _ in 0..3 {
        series::next(&handle, "invoice", "UTC").await?;
    }
    let seen = series::shown_one(&handle, "invoice", "UTC")
        .await?
        .expect("the series");
    assert_eq!(seen.next_count, 4);
    let changed = series::change(
        &handle,
        "UTC",
        change(Some("FTR-"), Some(4), None, seen.version),
    )
    .await?;
    assert_eq!(changed.version, seen.version + 1);
    assert_eq!(changed.next_count, 4, "the count stays where it was");
    let taken = series::next(&handle, "invoice", "UTC").await?;
    assert!(
        taken.starts_with("FTR-") && taken.ends_with("-0004"),
        "{taken}"
    );
    Ok(())
}

/// A count never goes back: a lower one is refused and leaves the series as
/// it was; a higher one is where the next number starts.
#[tokio::test]
async fn a_count_is_raised_and_never_lowered() -> Result<()> {
    let handle = ready().await?;
    series::ensure(&handle, invoices()).await?;
    for _ in 0..5 {
        series::next(&handle, "invoice", "UTC").await?;
    }
    let seen = series::shown_one(&handle, "invoice", "UTC")
        .await?
        .expect("the series");
    let refused = series::change(&handle, "UTC", change(None, None, Some(3), seen.version))
        .await
        .expect_err("lower than the next");
    assert_eq!(refused.code, "series.never_back");
    assert_eq!(refused.field.as_deref(), Some("nextCount"));

    let raised =
        series::change(&handle, "UTC", change(None, None, Some(1250), seen.version)).await?;
    assert_eq!(raised.next_count, 1250);
    let taken = series::next(&handle, "invoice", "UTC").await?;
    assert!(taken.ends_with("-001250"), "{taken}");
    Ok(())
}

/// A change made at a version somebody else moved is refused, and says so.
#[tokio::test]
async fn a_change_at_an_old_version_is_refused() -> Result<()> {
    let handle = ready().await?;
    series::ensure(&handle, invoices()).await?;
    let seen = series::shown_one(&handle, "invoice", "UTC")
        .await?
        .expect("the series");
    series::change(&handle, "UTC", change(Some("A-"), None, None, seen.version)).await?;
    let stale = series::change(&handle, "UTC", change(Some("B-"), None, None, seen.version))
        .await
        .expect_err("the version moved");
    assert_eq!(stale.code, "series.stale");
    let now = series::shown_one(&handle, "invoice", "UTC")
        .await?
        .expect("the series");
    assert_eq!(now.prefix, "A-");
    Ok(())
}

/// A series whose shape a law sets keeps its prefix and padding; its count
/// is raised, to follow the last number issued somewhere else.
#[tokio::test]
async fn a_series_the_law_shapes_keeps_its_shape() -> Result<()> {
    let handle = ready().await?;
    series::ensure_fixed(&handle, invoices()).await?;
    let seen = series::shown_one(&handle, "invoice", "UTC")
        .await?
        .expect("the series");
    assert!(seen.fixed);
    let refused = series::change(&handle, "UTC", change(None, Some(4), None, seen.version))
        .await
        .expect_err("the law's padding");
    assert_eq!(refused.code, "series.shape_is_the_law");
    let raised = series::change(
        &handle,
        "UTC",
        change(None, Some(6), Some(42), seen.version),
    )
    .await?;
    assert_eq!(raised.next_count, 42);
    assert_eq!(raised.padding, 6);
    Ok(())
}

/// Eight owners' changes and eight numbers taken at once: every change that
/// was told it was saved was, the count never went back, and no number was
/// taken twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn changes_and_numbers_taken_at_once_never_meet() -> Result<()> {
    let handle = ready().await?;
    series::ensure(&handle, invoices()).await?;
    let seen = series::shown_one(&handle, "invoice", "UTC")
        .await?
        .expect("the series");
    let mut work = Vec::new();
    for round in 0..8_i64 {
        let changing = handle.clone();
        work.push(tokio::spawn(async move {
            series::change(
                &changing,
                "UTC",
                change(None, None, Some(100 + round), seen.version),
            )
            .await
            .map(|_| None)
        }));
        let taking = handle.clone();
        work.push(tokio::spawn(async move {
            series::next(&taking, "invoice", "UTC").await.map(Some)
        }));
    }
    let mut saved = 0;
    let mut numbers = Vec::new();
    for task in work {
        match task.await.expect("the task ran") {
            Ok(Some(number)) => numbers.push(number),
            Ok(None) => saved += 1,
            Err(refused) => assert!(
                ["series.stale", "series.never_back"].contains(&refused.code.as_str()),
                "{refused:?}"
            ),
        }
    }
    assert_eq!(
        saved, 1,
        "one change at the version read, the others told it moved"
    );
    assert_eq!(numbers.len(), 8);
    let unique: BTreeSet<&String> = numbers.iter().collect();
    assert_eq!(unique.len(), 8, "no number taken twice");
    let after = series::shown_one(&handle, "invoice", "UTC")
        .await?
        .expect("the series");
    assert_eq!(after.version, seen.version + 1);
    assert!(
        after.next_count >= 101,
        "the raise held: {}",
        after.next_count
    );
    Ok(())
}

/// One draw from a sequence. It is taken outside any transaction and never
/// rolled back, so a statement that has not committed can be heard by one.
async fn draw(handle: &Handle, sequence: &str) -> Result<i64> {
    let drawn: Option<i64> = handle
        .conn()
        .query("RETURN sequence::nextval($sequence)")
        .bind(("sequence", sequence.to_string()))
        .await?
        .take(0)?;
    Ok(drawn.expect("a number"))
}

/// A declaration that collides with another writer is run again instead of
/// answering `db.conflict`. The colliding transaction here writes and removes
/// the row it made, so a fallback read after the refusal finds nothing; only
/// the retried declaration can make the series.
///
/// The order is held, not timed. The declaration's own event draws from
/// `reached` once its transaction has written the row, then stays inside that
/// transaction until somebody else draws from `go`: it sees a gap between two
/// draws of its own. The test hears `reached` the same way, commits the
/// colliding transaction, and only then draws from `go`. So the other writer
/// commits after the declaration read and before it commits, on any machine.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_series_declaration_that_collides_is_made_again() -> Result<()> {
    let handle = ready().await?;
    handle
        .conn()
        .query(
            "DEFINE SEQUENCE reached; DEFINE SEQUENCE go;
             DEFINE EVENT held_create ON TABLE number_series
             WHEN $event = \"CREATE\" AND $after.prefix = 'ORD-' THEN {
                 sequence::nextval('reached');
                 FOR $turn IN 0..60000 {
                     LET $one = sequence::nextval('go');
                     SLEEP 5ms;
                     LET $next = sequence::nextval('go');
                     IF $next != $one + 1 { BREAK };
                 };
             };",
        )
        .await?
        .check()?;
    let pause = std::time::Duration::from_millis(5);
    let declaring = {
        let handle = handle.clone();
        tokio::spawn(async move {
            series::ensure(
                &handle,
                NewSeries {
                    key: "order".into(),
                    prefix: "ORD-".into(),
                    padding: 6,
                    reset: Reset::Never,
                    show_period: false,
                },
            )
            .await
        })
    };
    let held = async {
        // Every draw this test makes from `reached`; one that is not the next
        // number means that the declaration drew one.
        let mut mine = 0;
        while draw(&handle, "reached").await? == mine {
            mine += 1;
            tokio::time::sleep(pause).await;
        }
        mine += 1;
        let other = handle.own_session().await?;
        other
            .conn()
            .query(
                "BEGIN;
                 CREATE type::record('number_series', 'order') SET
                     key = 'order', prefix = 'RAW-', padding = 6,
                     reset = 'never', show_period = false, period = '', next = 0;
                 DELETE type::record('number_series', 'order');
                 COMMIT;",
            )
            .await?
            .check()?;
        while !declaring.is_finished() {
            draw(&handle, "go").await?;
            tokio::time::sleep(pause).await;
        }
        // What the declaration drew: once for each time it ran.
        Ok::<i64, xlarge_platform::error::AppError>(draw(&handle, "reached").await? - mine)
    };
    let runs = tokio::time::timeout(xlarge_platform::db::TEST_BUDGET, held)
        .await
        .expect("the two writers met")?;
    let made = declaring.await.expect("the declaration finished")?;
    assert!(runs >= 2, "it collided and ran again: {runs}");
    assert_eq!(made.key, "order");
    assert_eq!(made.prefix, "ORD-");
    assert_eq!(
        series::get(&handle, "order").await?.map(|row| row.key),
        Some("order".into())
    );
    Ok(())
}

#[tokio::test]
async fn late_documents_keep_each_months_count() -> Result<()> {
    let handle = ready().await?;
    series::ensure(
        &handle,
        NewSeries {
            reset: Reset::Monthly,
            ..invoices()
        },
    )
    .await?;
    for (period, expected) in [
        ("2026-12", "INV-2026-12-000001"),
        ("2027-01", "INV-2027-01-000001"),
        ("2026-12", "INV-2026-12-000002"),
        ("2027-01", "INV-2027-01-000002"),
        ("2026-11", "INV-2026-11-000009"),
    ] {
        series::advance_to_in_period(&handle, "invoice", "2026-11", 8).await?;
        let take = series::taking("invoice", period, "code")?;
        let mut done = handle
            .guarded(format!("{take} RETURN $code;"))
            .run()
            .await?;
        let number = done.answer::<Option<String>>()?.expect("number");
        assert_eq!(number, expected);
    }
    assert_eq!(series::list(&handle).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn late_documents_share_the_workspace_clock_with_the_preview() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(xlarge_platform::clock::Clock::fixed("2031-12-31T21:01:00Z").expect("instant"));
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    series::ensure(&handle, invoices()).await?;
    let zone = "Europe/Istanbul";
    assert_eq!(series::period_now(&handle, "invoice", zone).await?, "2032");
    assert_eq!(
        series::preview(&handle, "invoice", zone).await?,
        "INV-2032-000001"
    );
    assert_eq!(
        series::next(&handle, "invoice", zone).await?,
        "INV-2032-000001"
    );
    Ok(())
}

#[tokio::test]
async fn late_documents_preview_and_raise_the_workspace_period() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(xlarge_platform::clock::Clock::fixed("2026-12-31T20:55:00Z").expect("instant"));
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    series::ensure(&handle, invoices()).await?;
    series::advance_to_in_period(&handle, "invoice", "2026", 4).await?;
    series::advance_to_in_period(&handle, "invoice", "2027", 9).await?;
    let zone = "Europe/Istanbul";
    assert_eq!(
        series::preview(&handle, "invoice", zone).await?,
        "INV-2026-000005"
    );
    let raised = series::change(&handle, zone, change(None, None, Some(7), 1)).await?;
    assert_eq!(raised.next_number, "INV-2026-000007");
    db.set_clock(xlarge_platform::clock::Clock::fixed("2026-12-31T21:00:00Z").expect("midnight"));
    assert_eq!(
        series::preview(&handle, "invoice", zone).await?,
        "INV-2027-000010"
    );
    Ok(())
}
