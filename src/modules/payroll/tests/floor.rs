//! A person whose daily earning is under the social security floor (law 5510,
//! article 82): the premiums are worked out on the floor, and the employer
//! pays all of them on the difference, the worker's share too; unemployment
//! insurance follows the same article (law 4447, article 49).

use xlarge_module_payroll::model::SettingsChange;
use xlarge_module_payroll::rates;
use xlarge_platform::error::Result;

use crate::rules::{a_card, a_run, accept_the_year, d, line, the_year, worked, world};

#[tokio::test]
async fn under_the_floor_the_employer_pays_the_difference_s_premiums() -> Result<()> {
    let world = world().await?;
    the_year(&world.owner, &[]).await?;
    accept_the_year(&world.owner).await?;
    // Half the minimum wage, and the minimum wage itself.
    a_card(&world.owner, &world.ayse, "2025-06-01", "10000").await?;
    a_card(&world.owner, &world.ben, "2025-06-01", "20000").await?;
    let run = a_run(&world.owner, "2026-01").await?;
    let january = worked(&world.owner, &run).await?;
    let ayse = line(&january, "Ayse");
    // The base is the floor's, the worker's own premiums are their wage's.
    assert_eq!(ayse.sgk_base, d("20000"));
    assert_eq!(ayse.employee_sgk, d("1400"));
    assert_eq!(ayse.employee_unemployment, d("100"));
    // The employer's: 4000 and 400 on the floor, and the worker's 1400 and
    // 100 on the difference.
    assert_eq!(ayse.employer_sgk, d("5400"));
    assert_eq!(ayse.employer_unemployment, d("500"));
    assert_eq!(ayse.tax_base, d("8500"));
    assert_eq!((ayse.income_tax, ayse.stamp_tax), (d("0"), d("0")));
    assert_eq!(ayse.net, d("8500"));
    assert_eq!(ayse.employer_cost, d("15900"));
    // The institution is owed what the floor owes it, whoever pays.
    assert_eq!(
        ayse.employee_sgk
            + ayse.employee_unemployment
            + ayse.employer_sgk
            + ayse.employer_unemployment,
        ayse.sgk_base * d("0.37")
    );
    // At the floor nothing moves.
    let ben = line(&january, "Ben");
    assert_eq!((ben.employee_sgk, ben.employer_sgk), (d("2800"), d("4000")));
    assert_eq!(ben.net, d("17000"));

    // The treasury's discount is taken from the employer's own share, never
    // from the worker's share the employer pays.
    rates::set_settings(
        &world.owner,
        SettingsChange {
            treasury_discount: Some(true),
            manufacturing: None,
            version: 0,
        },
    )
    .await?;
    let january = worked(&world.owner, &january).await?;
    let ayse = line(&january, "Ayse");
    assert_eq!(ayse.treasury_discount, d("400"));
    assert_eq!(ayse.employer_sgk, d("5000"));
    assert_eq!(ayse.net, d("8500"));
    Ok(())
}
