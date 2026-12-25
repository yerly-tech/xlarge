//! The minimum wage's exemption counts from the month a person started in
//! the job (Income Tax General Communique 319, Official Gazette 27.01.2022
//! no. 31732, article 6): its examples 7 and 8 on the rates of 2022, to the
//! kurus; a break in the year, two cards in one month and a person here since
//! January; and a month closed too low before, said and never changed.

use rust_decimal::Decimal;
use xlarge_module_employees::model::{Leaving, NewEmployee, Rehiring};
use xlarge_module_payroll::working::{self, Pay, Piece, Rates};
use xlarge_module_payroll::{rates, runs};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::rules::{
    World, a_card, a_rate, a_run, at_version, closed, d, line, refused_with, worked, world,
};

/// The rates in force in 2022, as the communique's examples use them.
const OF_2022: [(&str, &str); 16] = [
    ("min_wage_monthly", "5004"),
    ("sgk_employee_rate", "0.14"),
    ("unemployment_employee_rate", "0.01"),
    ("sgk_employer_rate", "0.205"),
    ("unemployment_employer_rate", "0.02"),
    ("base_ceiling_multiple", "7.5"),
    ("tax_bracket_1_upto", "32000"),
    ("tax_bracket_1_rate", "0.15"),
    ("tax_bracket_2_upto", "70000"),
    ("tax_bracket_2_rate", "0.20"),
    ("tax_bracket_3_upto", "250000"),
    ("tax_bracket_3_rate", "0.27"),
    ("tax_bracket_4_upto", "880000"),
    ("tax_bracket_4_rate", "0.35"),
    ("tax_bracket_5_rate", "0.40"),
    ("stamp_tax_rate", "0.00759"),
];

/// A workspace whose owner accepted the rates of 2022.
async fn in_2022() -> Result<World> {
    let world = world().await?;
    for (key, value) in OF_2022 {
        a_rate(&world.owner, key, value, "2022-01-01", Some("2022-12-31")).await?;
    }
    rates::accept(
        &world.owner,
        xlarge_module_payroll::model::Accepting {
            from: "2022-01-01".into(),
            until: "2022-12-31".into(),
        },
    )
    .await?;
    Ok(world)
}

async fn hired(handle: &Handle, name: &str, on: Option<&str>) -> Result<String> {
    Ok(xlarge_module_employees::actions::create(
        handle,
        "system",
        NewEmployee {
            name: name.into(),
            phone: None,
            position: None,
            department: None,
            manager: None,
            hired_at: on.map(str::to_string),
        },
    )
    .await?
    .id)
}

/// Example 7: hired on 16 September 2022 at 10,000 a month. Every figure of
/// the communique's table.
#[tokio::test]
async fn example_7_a_person_hired_in_september_is_exempt_from_september() -> Result<()> {
    let world = in_2022().await?;
    let person = hired(&world.handle, "Bay L", Some("2022-09-16")).await?;
    a_card(&world.owner, &person, "2022-09-16", "10000").await?;
    for (month, base, before, tax_worked, exempt, tax, stamp, net) in [
        ("2022-09", "4250", "0", "637.50", "637.50", "0", "0", "4250"),
        (
            "2022-10", "8500", "4250", "1275", "638.01", "636.99", "37.92", "7825.09",
        ),
        (
            "2022-11", "8500", "12750", "1275", "638.01", "636.99", "37.92", "7825.09",
        ),
        (
            "2022-12", "8500", "21250", "1275", "638.01", "636.99", "37.92", "7825.09",
        ),
    ] {
        let run = closed(&world.owner, month).await?;
        let paid = line(&run, "Bay L");
        assert_eq!(paid.tax_base, d(base), "{month}");
        assert_eq!(paid.cumulative_before, d(before), "{month}");
        assert_eq!(paid.income_tax_worked, d(tax_worked), "{month}");
        assert_eq!(paid.min_wage_tax_exemption, d(exempt), "{month}");
        assert_eq!(paid.income_tax, d(tax), "{month}");
        assert_eq!(paid.stamp_tax, d(stamp), "{month}");
        assert_eq!(paid.net, d(net), "{month}");
    }
    Ok(())
}

/// Example 7 again, in a company that has run its payroll since January, and
/// on a staff card with no hiring day: the pay card's first day says it.
#[tokio::test]
async fn a_person_hired_into_a_running_payroll_is_exempt_from_their_own_month() -> Result<()> {
    let world = in_2022().await?;
    a_card(&world.owner, &world.ben, "2021-01-01", "5004").await?;
    let person = hired(&world.handle, "Bay L", None).await?;
    a_card(&world.owner, &person, "2022-09-16", "10000").await?;
    for month in 1..=9 {
        closed(&world.owner, &format!("2022-{month:02}")).await?;
    }
    let october = worked(&world.owner, &a_run(&world.owner, "2022-10").await?).await?;
    assert_eq!(line(&october, "Bay L").net, d("7825.09"));
    // The minimum wage, here all year, pays neither tax in any month.
    let ben = line(&october, "Ben");
    assert_eq!((ben.income_tax, ben.stamp_tax), (d("0"), d("0")));
    assert_eq!(ben.net, d("4253.40"));
    Ok(())
}

/// Example 8: here since before January at 12,000 a month, leaving on 10
/// August 2022. January to July are runs; August, whose ten days a run does
/// not know, is the working itself.
#[tokio::test]
async fn example_8_a_person_who_leaves_in_august_is_exempt_from_january() -> Result<()> {
    let world = in_2022().await?;
    let person = hired(&world.handle, "Bayan O", Some("2020-03-01")).await?;
    a_card(&world.owner, &person, "2020-03-01", "12000").await?;
    for (month, tax_worked, tax, net) in [
        ("2022-01", "1530", "891.99", "9254.91"),
        ("2022-02", "1530", "891.99", "9254.91"),
        ("2022-03", "1530", "891.99", "9254.91"),
        ("2022-04", "1970", "1331.99", "8814.91"),
        ("2022-05", "2040", "1401.99", "8744.91"),
        ("2022-06", "2040", "1401.99", "8744.91"),
        ("2022-07", "2138", "1499.99", "8646.91"),
    ] {
        let run = closed(&world.owner, month).await?;
        let paid = line(&run, "Bayan O");
        assert_eq!(paid.income_tax_worked, d(tax_worked), "{month}");
        assert_eq!(paid.min_wage_tax_exemption, d("638.01"), "{month}");
        assert_eq!(paid.income_tax, d(tax), "{month}");
        assert_eq!(paid.stamp_tax, d("53.10"), "{month}");
        assert_eq!(paid.net, d(net), "{month}");
    }
    let rates: Rates = OF_2022
        .into_iter()
        .map(|(key, value)| (key.to_string(), d(value)))
        .collect();
    let day = |text: &str| rates::a_day(text, "day");
    let august = working::work(
        &Pay {
            gross: d("4000"),
            days: 10,
            ..Pay::default()
        },
        &[Piece {
            from: day("2022-08-01")?,
            until: day("2022-08-10")?,
            rates,
        }],
        d("71400"),
        d("4253.40") * Decimal::from(7),
    )
    .expect("every rate");
    assert_eq!(august.tax_base, d("3400"));
    assert_eq!(august.income_tax_worked, d("918"));
    // The minimum wage's own eighth month crosses its first bracket.
    assert_eq!(august.min_wage_tax_exemption, d("739.37"));
    assert_eq!(august.income_tax, d("178.63"));
    assert_eq!(august.stamp_tax, d("0"));
    assert_eq!(august.net, d("3221.37"));
    Ok(())
}

/// A break in the year: here January to March, away April to August, back in
/// September. The five months away are nobody's wage: neither the year's base
/// nor the exemption counts them, and the three worked count in both.
#[tokio::test]
async fn a_break_in_the_year_counts_the_months_worked_and_no_other() -> Result<()> {
    let world = in_2022().await?;
    // Somebody stays, so the company runs every month.
    a_card(&world.owner, &world.ben, "2021-01-01", "5004").await?;
    let person = hired(&world.handle, "Bayan B", Some("2020-03-01")).await?;
    a_card(&world.owner, &person, "2020-03-01", "10000").await?;
    for month in ["2022-01", "2022-02", "2022-03"] {
        closed(&world.owner, month).await?;
    }
    let card = xlarge_module_employees::actions::get(&world.handle, &person).await?;
    let gone = xlarge_module_employees::actions::leave(
        &world.handle,
        Leaving {
            id: person.clone(),
            version: card.version,
            left_at: "2022-03-31".into(),
            leaving_reason: None,
        },
    )
    .await?;
    for month in 4..=8 {
        let run = closed(&world.owner, &format!("2022-{month:02}")).await?;
        assert_eq!(run.people, 1, "{month}: only the one who stayed");
    }
    xlarge_module_employees::actions::rehire(
        &world.handle,
        Rehiring {
            id: person.clone(),
            version: gone.version,
            hired_at: "2022-09-01".into(),
        },
    )
    .await?;
    let september = worked(&world.owner, &a_run(&world.owner, "2022-09").await?).await?;
    let back = line(&september, "Bayan B");
    assert_eq!(back.cumulative_before, d("25500"));
    // 6500 at 15% and 2000 at 20%.
    assert_eq!(back.income_tax_worked, d("1375"));
    // The fourth month's exemption, all in the first bracket: counted from
    // January over the months away it would be the ninth's, 850.68.
    assert_eq!(back.min_wage_tax_exemption, d("638.01"));
    assert_eq!(back.income_tax, d("736.99"));
    assert_eq!(back.net, d("7725.09"));
    Ok(())
}

/// Two cards in the month a person is hired are one month of the exemption.
#[tokio::test]
async fn two_cards_in_one_month_are_one_month_of_the_exemption() -> Result<()> {
    let world = in_2022().await?;
    let person = hired(&world.handle, "Bay C", Some("2022-07-01")).await?;
    a_card(&world.owner, &person, "2022-07-01", "10000").await?;
    a_card(&world.owner, &person, "2022-07-16", "12000").await?;
    let july = closed(&world.owner, "2022-07").await?;
    let first = line(&july, "Bay C");
    // Fourteen days at 10,000 and the sixteen from the 16th at 12,000.
    assert_eq!((first.days, first.gross), (30, d("11066.67")));
    assert_eq!(first.min_wage_tax_exemption, d("638.01"));
    // The eighth exempt month is the first to cross 32,000. Hired in July,
    // seven months pass before that: December is only the sixth.
    for month in ["2022-08", "2022-09", "2022-10", "2022-11", "2022-12"] {
        let run = closed(&world.owner, month).await?;
        assert_eq!(
            line(&run, "Bay C").min_wage_tax_exemption,
            d("638.01"),
            "{month}"
        );
    }
    Ok(())
}

/// Here since January, hired on its first day or years before: the exemption
/// is January's, and its eighth month crosses the first bracket. A company
/// whose first run here is August counts the same for somebody hired years
/// ago.
#[tokio::test]
async fn a_person_here_since_january_is_exempt_from_january() -> Result<()> {
    let world = in_2022().await?;
    for (name, on) in [("Bay Ocak", "2022-01-01"), ("Bay Eski", "2015-05-04")] {
        let person = hired(&world.handle, name, Some(on)).await?;
        a_card(&world.owner, &person, on, "20000").await?;
    }
    let august = worked(&world.owner, &a_run(&world.owner, "2022-08").await?).await?;
    for name in ["Bay Ocak", "Bay Eski"] {
        assert_eq!(
            line(&august, name).min_wage_tax_exemption,
            d("739.37"),
            "{name}"
        );
    }
    Ok(())
}

/// A line of a draft as it was worked out while the exemption counted from
/// January for everybody: October's 850.68, not 638.01.
async fn as_it_was_worked_out_before(world: &World, line: &str) -> Result<()> {
    world
        .handle
        .conn()
        .query(
            "UPDATE type::record('payroll_line', $line) SET min_wage_tax_exemption = 850.68dec,
                 income_tax = 424.32dec, net = 8037.76dec",
        )
        .bind(("line", line.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// A month closed too low before is said on the next month's working, with
/// its month and its amount, and stays as it was closed.
#[tokio::test]
async fn a_month_closed_too_low_is_said_on_the_next_and_never_changed() -> Result<()> {
    let world = in_2022().await?;
    let person = hired(&world.handle, "Bay L", Some("2022-09-16")).await?;
    a_card(&world.owner, &person, "2022-09-16", "10000").await?;
    let september = closed(&world.owner, "2022-09").await?;
    assert!(!september.has_tax_short);
    let october = worked(&world.owner, &a_run(&world.owner, "2022-10").await?).await?;
    as_it_was_worked_out_before(&world, &line(&october, "Bay L").id).await?;
    let october = runs::review(&world.owner, at_version(&october)).await?;
    let october = runs::close(&world.owner, at_version(&october)).await?;
    assert_eq!(line(&october, "Bay L").net, d("8037.76"));

    let november = closed(&world.owner, "2022-11").await?;
    let slip = line(&november, "Bay L");
    // November itself is right, and nothing of October's is put into it.
    assert_eq!(
        (slip.income_tax, slip.net),
        (d("636.99"), d("7825.09")),
        "said, not taken from the wage"
    );
    assert!(slip.has_tax_short);
    assert_eq!(slip.tax_short, d("212.67"));
    assert_eq!(slip.tax_short_months.len(), 1);
    assert_eq!(slip.tax_short_months[0].month, "2022-10");
    assert_eq!(slip.tax_short_months[0].amount, d("212.67"));
    assert!(november.has_tax_short);
    assert_eq!(november.tax_short, d("212.67"));
    assert_eq!(november.short.len(), 1);
    assert_eq!(november.short[0].employee_name, "Bay L");
    assert_eq!(
        (november.short[0].month.as_str(), november.short[0].amount),
        ("2022-10", d("212.67"))
    );
    // October is as it was closed.
    let after = runs::get(&world.owner, &october.row.id).await?;
    let (was, is) = (line(&october, "Bay L"), line(&after, "Bay L"));
    assert_eq!(is.net, d("8037.76"));
    assert_eq!(
        (is.income_tax, is.min_wage_tax_exemption, is.tax_short),
        (was.income_tax, was.min_wage_tax_exemption, was.tax_short)
    );
    assert_eq!(after.row.version, october.row.version);

    // The year after begins with nothing counted, and still says October's.
    for (key, value) in OF_2022 {
        a_rate(&world.owner, key, value, "2023-01-01", Some("2023-12-31")).await?;
    }
    rates::accept(
        &world.owner,
        xlarge_module_payroll::model::Accepting {
            from: "2023-01-01".into(),
            until: "2023-12-31".into(),
        },
    )
    .await?;
    let january = worked(&world.owner, &a_run(&world.owner, "2023-01").await?).await?;
    let slip = line(&january, "Bay L");
    assert_eq!(slip.cumulative_before, d("0"));
    assert_eq!(slip.min_wage_tax_exemption, d("638.01"));
    assert_eq!(slip.tax_short, d("212.67"));
    Ok(())
}

/// A run is not closed on closed months it did not know. April closes, with
/// Ben alone in it, after May was worked out with Ayse alone: no base of hers
/// moved, but the months her exemption counts did, so May is worked out again.
#[tokio::test]
async fn a_month_closed_since_the_working_sends_it_back() -> Result<()> {
    let world = in_2022().await?;
    a_card(&world.owner, &world.ben, "2021-01-01", "5004").await?;
    a_card(&world.owner, &world.ayse, "2022-05-01", "10000").await?;
    let card = xlarge_module_employees::actions::get(&world.handle, &world.ben).await?;
    let gone = xlarge_module_employees::actions::leave(
        &world.handle,
        Leaving {
            id: world.ben.clone(),
            version: card.version,
            left_at: "2022-03-31".into(),
            leaving_reason: None,
        },
    )
    .await?;
    let may = worked(&world.owner, &a_run(&world.owner, "2022-05").await?).await?;
    assert_eq!(may.people, 1);
    let may = runs::review(&world.owner, at_version(&may)).await?;
    xlarge_module_employees::actions::rehire(
        &world.handle,
        Rehiring {
            id: world.ben.clone(),
            version: gone.version,
            hired_at: "2022-04-01".into(),
        },
    )
    .await?;
    let april = closed(&world.owner, "2022-04").await?;
    assert_eq!(april.people, 1);
    refused_with(
        runs::close(&world.owner, at_version(&may)).await,
        "payroll.prior_changed",
    );
    let may = runs::reopen(&world.owner, at_version(&may)).await?;
    let may = worked(&world.owner, &may).await?;
    let may = runs::review(&world.owner, at_version(&may)).await?;
    let may = runs::close(&world.owner, at_version(&may)).await?;
    assert_eq!(may.row.state, "closed");
    Ok(())
}
