//! The working of one person's month (spec 130), pure: given the rates in
//! force each day and the person's pay, every figure of the payslip, each
//! rounded half up to the cent by name. No rate is written here: every one
//! comes from the workspace's accepted rows (`rates.rs`).
//!
//! - The month is cut wherever a rate changes inside it, and each piece is
//!   weighed by its days: its share of the pay, the base of social security
//!   between that piece's floor and ceiling, and each share of it at that
//!   piece's rate. Pay under the floor is raised to it for the base, and the
//!   employer pays both shares on the difference.
//! - The income tax is the year's tariff, in force on the month's last day,
//!   on the cumulative base: what the year's closed months already taxed,
//!   and this one. The minimum wage's own tax, worked out on the minimum
//!   wage's own cumulative base the same way, is exempt, never more than the
//!   tax itself. The stamp tax on the minimum wage is exempt the same way.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Serialize;
use xlarge_platform::money::Rounding;

/// The rates of one day: each key and its value.
pub type Rates = BTreeMap<String, Decimal>;

/// The income tax brackets there may be: four with an upper end and the last
/// without one.
pub const BRACKETS: usize = 5;

fn cents(value: Decimal) -> Decimal {
    Rounding::HalfUp.apply(value, 2)
}

/// What a working needs that is missing: a rate's key, and the day it was
/// asked for. The sentence names both (`payroll.rates_missing`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    pub key: String,
    pub day: NaiveDate,
}

fn rate(rates: &Rates, key: &str, day: NaiveDate) -> Result<Decimal, Missing> {
    rates.get(key).copied().ok_or_else(|| Missing {
        key: key.to_string(),
        day,
    })
}

fn optional(rates: &Rates, key: &str) -> Decimal {
    rates.get(key).copied().unwrap_or_default()
}

/// The income tax of a year's base by the tariff in `rates`: each bracket's
/// rate on the part of the base inside it.
pub fn tariff(base: Decimal, rates: &Rates, day: NaiveDate) -> Result<Decimal, Missing> {
    let mut tax = Decimal::ZERO;
    let mut below = Decimal::ZERO;
    for n in 1..=BRACKETS {
        let rate = rate(rates, &format!("tax_bracket_{n}_rate"), day)?;
        let upto = if n == BRACKETS {
            None
        } else {
            Some(rate_of_upto(rates, n, day)?)
        };
        let top = upto.map_or(base, |upto| base.min(upto));
        if top > below {
            tax += (top - below) * rate;
        }
        match upto {
            Some(upto) if base > upto => below = upto,
            _ => break,
        }
    }
    Ok(tax)
}

fn rate_of_upto(rates: &Rates, n: usize, day: NaiveDate) -> Result<Decimal, Missing> {
    rate(rates, &format!("tax_bracket_{n}_upto"), day)
}

/// The part of the minimum wage the income tax exempts in a month: the gross
/// minimum wage less the employee's social security and unemployment on it.
pub fn exempt_base(rates: &Rates, day: NaiveDate) -> Result<Decimal, Missing> {
    let wage = rate(rates, "min_wage_monthly", day)?;
    let sgk = cents(wage * rate(rates, "sgk_employee_rate", day)?);
    let unemployment = cents(wage * rate(rates, "unemployment_employee_rate", day)?);
    Ok(wage - sgk - unemployment)
}

/// The minimum wage's own tax in a month, exempt, never more than the tax
/// worked out: the tariff on its base of the months counted before
/// (`min_wage_before`) and this one.
pub fn exemption(
    min_wage_before: Decimal,
    income_tax_worked: Decimal,
    rates: &Rates,
    day: NaiveDate,
) -> Result<Decimal, Missing> {
    let exempt = exempt_base(rates, day)?;
    let min_wage_tax =
        cents(tariff(min_wage_before + exempt, rates, day)? - tariff(min_wage_before, rates, day)?);
    Ok(min_wage_tax.min(income_tax_worked))
}

/// One piece of a month in which no rate changes: its days, and the rates of
/// those days.
#[derive(Debug, Clone)]
pub struct Piece {
    pub from: NaiveDate,
    pub until: NaiveDate,
    pub rates: Rates,
}

impl Piece {
    pub fn days(&self) -> i64 {
        (self.until - self.from).num_days() + 1
    }
}

/// What one person is paid in a month, as the run gives it.
#[derive(Debug, Clone, Default)]
pub struct Pay {
    /// The month's gross wage, already for the days of the month the card
    /// covers.
    pub gross: Decimal,
    /// What was typed beside it: overtime, a bonus; part of the gross.
    pub extra: Decimal,
    /// The days counted for social security: 30 for a whole month.
    pub days: i64,
    /// Meal and travel paid in cash, each a day, and the days they were.
    pub meal_daily: Decimal,
    pub travel_daily: Decimal,
    pub meal_days: i64,
    /// 0, or the degree of a disability, 1 to 3.
    pub disability: i64,
    /// Whether the workspace takes the treasury's discount, and at the
    /// manufacturing rate.
    pub discount: bool,
    pub manufacturing: bool,
}

/// Every figure of a payslip.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Worked {
    pub days: i64,
    pub gross: Decimal,
    pub meal_cash: Decimal,
    pub travel_cash: Decimal,
    /// The gross, the extra and the cash allowances.
    pub total_pay: Decimal,
    pub sgk_base: Decimal,
    pub employee_sgk: Decimal,
    pub employee_unemployment: Decimal,
    pub employer_sgk: Decimal,
    pub employer_unemployment: Decimal,
    pub treasury_discount: Decimal,
    pub tax_exempt_allowances: Decimal,
    pub disability_deduction: Decimal,
    pub tax_base: Decimal,
    pub cumulative_before: Decimal,
    pub income_tax_worked: Decimal,
    pub min_wage_tax_exemption: Decimal,
    pub income_tax: Decimal,
    pub stamp_tax_worked: Decimal,
    pub stamp_tax_exemption: Decimal,
    pub stamp_tax: Decimal,
    pub net: Decimal,
    pub employer_cost: Decimal,
}

impl Worked {
    /// Each figure a line keeps, by its field's name.
    pub fn figures(&self) -> [(&'static str, Decimal); 22] {
        [
            ("gross", self.gross),
            ("meal_cash", self.meal_cash),
            ("travel_cash", self.travel_cash),
            ("total_pay", self.total_pay),
            ("sgk_base", self.sgk_base),
            ("employee_sgk", self.employee_sgk),
            ("employee_unemployment", self.employee_unemployment),
            ("employer_sgk", self.employer_sgk),
            ("employer_unemployment", self.employer_unemployment),
            ("treasury_discount", self.treasury_discount),
            ("tax_exempt_allowances", self.tax_exempt_allowances),
            ("disability_deduction", self.disability_deduction),
            ("tax_base", self.tax_base),
            ("cumulative_before", self.cumulative_before),
            ("income_tax_worked", self.income_tax_worked),
            ("min_wage_tax_exemption", self.min_wage_tax_exemption),
            ("income_tax", self.income_tax),
            ("stamp_tax_worked", self.stamp_tax_worked),
            ("stamp_tax_exemption", self.stamp_tax_exemption),
            ("stamp_tax", self.stamp_tax),
            ("net", self.net),
            ("employer_cost", self.employer_cost),
        ]
    }
}

/// The working of one month.
///
/// `pieces` cover the month in order, each with its rates; the tariff, the
/// stamp tax and the minimum wage's exemption are the last piece's (the
/// month's last day). `cumulative_before` is the income tax base of the
/// year's closed months before this one; `min_wage_before` the minimum
/// wage's own exempt base for the months the person was in this job before it
/// this year (`exemption.rs`), each by its own rates.
pub fn work(
    pay: &Pay,
    pieces: &[Piece],
    cumulative_before: Decimal,
    min_wage_before: Decimal,
) -> Result<Worked, Missing> {
    // An empty span covers no day. The key is the one every piece starts
    // from, and the day is only a placeholder the caller does not show:
    // `work_out` refuses an empty span with the month's own last day.
    let last = pieces.last().ok_or_else(|| Missing {
        key: "min_wage_monthly".into(),
        day: NaiveDate::from_ymd_opt(1970, 1, 1).expect("a day"),
    })?;
    let all_days: i64 = pieces.iter().map(Piece::days).sum();
    let meal_cash = pay.meal_daily * Decimal::from(pay.meal_days);
    let travel_cash = pay.travel_daily * Decimal::from(pay.meal_days);
    let gross = pay.gross + pay.extra;
    let total_pay = cents(gross + meal_cash + travel_cash);

    // Social security, piece by piece.
    let mut base = Decimal::ZERO;
    let mut employee_sgk = Decimal::ZERO;
    let mut employee_unemployment = Decimal::ZERO;
    let mut employer_sgk = Decimal::ZERO;
    let mut employer_unemployment = Decimal::ZERO;
    let mut discount = Decimal::ZERO;
    // The worker's shares on the difference up to the floor, which the
    // employer pays (law 5510 art. 82; unemployment insurance by law 4447
    // art. 49, which applies the same article).
    let mut floor_sgk = Decimal::ZERO;
    let mut floor_unemployment = Decimal::ZERO;
    let days_share = Decimal::from(pay.days) / Decimal::from(30);
    for piece in pieces {
        let weight = Decimal::from(piece.days()) / Decimal::from(all_days);
        let rates = &piece.rates;
        let wage = rate(rates, "min_wage_monthly", piece.from)?;
        let sgk_meal_free = optional(rates, "meal_sgk_exempt_daily").min(pay.meal_daily);
        let piece_pay = (gross + travel_cash) * weight
            + (pay.meal_daily - sgk_meal_free) * Decimal::from(pay.meal_days) * weight;
        let ceiling =
            wage * rate(rates, "base_ceiling_multiple", piece.from)? * days_share * weight;
        let floor = wage * days_share * weight;
        let piece_base = piece_pay.max(floor).min(ceiling);
        // What the worker earned, and what is missing up to the floor.
        let earned = piece_pay.min(piece_base);
        let difference = piece_base - earned;
        base += piece_base;
        let sgk = rate(rates, "sgk_employee_rate", piece.from)?;
        employee_sgk += earned * sgk;
        floor_sgk += difference * sgk;
        let unemployment = rate(rates, "unemployment_employee_rate", piece.from)?;
        employee_unemployment += earned * unemployment;
        floor_unemployment += difference * unemployment;
        employer_sgk += piece_base * rate(rates, "sgk_employer_rate", piece.from)?;
        employer_unemployment +=
            piece_base * rate(rates, "unemployment_employer_rate", piece.from)?;
        if pay.discount {
            let key = if pay.manufacturing {
                "treasury_discount_manufacturing_rate"
            } else {
                "treasury_discount_rate"
            };
            discount += piece_base * rate(rates, key, piece.from)?;
        }
    }
    let sgk_base = cents(base);
    let employee_sgk = cents(employee_sgk);
    let employee_unemployment = cents(employee_unemployment);
    let treasury_discount = cents(discount);
    // A discount larger than the share, or deductions past the pay, stay at
    // zero. A rate that would do the first is refused when it is written.
    // The discount is taken from the employer's own share alone.
    let employer_sgk =
        (cents(employer_sgk) - treasury_discount).max(Decimal::ZERO) + cents(floor_sgk);
    let employer_unemployment = cents(employer_unemployment) + cents(floor_unemployment);

    // The income tax, by the tariff of the month's last day.
    let rates = &last.rates;
    let meal_free = optional(rates, "meal_tax_exempt_daily").min(pay.meal_daily);
    let travel_free = optional(rates, "travel_tax_exempt_daily").min(pay.travel_daily);
    let tax_exempt_allowances = cents((meal_free + travel_free) * Decimal::from(pay.meal_days));
    let disability_deduction = match pay.disability {
        1..=3 => rate(
            rates,
            &format!("disability_{}_monthly", pay.disability),
            last.until,
        )?,
        _ => Decimal::ZERO,
    };
    let tax_base = (total_pay
        - employee_sgk
        - employee_unemployment
        - tax_exempt_allowances
        - disability_deduction)
        .max(Decimal::ZERO);
    let income_tax_worked = cents(
        tariff(cumulative_before + tax_base, rates, last.until)?
            - tariff(cumulative_before, rates, last.until)?,
    );
    let min_wage_tax_exemption = exemption(min_wage_before, income_tax_worked, rates, last.until)?;
    let income_tax = income_tax_worked - min_wage_tax_exemption;

    // The stamp tax on the gross, the minimum wage's exempt.
    let stamp = rate(rates, "stamp_tax_rate", last.until)?;
    let stamp_tax_worked = cents(total_pay * stamp);
    let stamp_tax_exemption =
        cents(rate(rates, "min_wage_monthly", last.until)? * stamp).min(stamp_tax_worked);
    let stamp_tax = stamp_tax_worked - stamp_tax_exemption;

    let net = (total_pay - employee_sgk - employee_unemployment - income_tax - stamp_tax)
        .max(Decimal::ZERO);
    let employer_cost = total_pay + employer_sgk + employer_unemployment;
    Ok(Worked {
        days: pay.days,
        gross: cents(gross),
        meal_cash: cents(meal_cash),
        travel_cash: cents(travel_cash),
        total_pay,
        sgk_base,
        employee_sgk,
        employee_unemployment,
        employer_sgk,
        employer_unemployment,
        treasury_discount,
        tax_exempt_allowances,
        disability_deduction,
        tax_base,
        cumulative_before,
        income_tax_worked,
        min_wage_tax_exemption,
        income_tax,
        stamp_tax_worked,
        stamp_tax_exemption,
        stamp_tax,
        net,
        employer_cost,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("a decimal")
    }

    /// A test's own rates, round and not the law's.
    fn rates() -> Rates {
        [
            ("min_wage_monthly", "20000"),
            ("sgk_employee_rate", "0.14"),
            ("unemployment_employee_rate", "0.01"),
            ("sgk_employer_rate", "0.20"),
            ("unemployment_employer_rate", "0.02"),
            ("treasury_discount_rate", "0.02"),
            ("base_ceiling_multiple", "5"),
            ("tax_bracket_1_upto", "100000"),
            ("tax_bracket_1_rate", "0.10"),
            ("tax_bracket_2_upto", "200000"),
            ("tax_bracket_2_rate", "0.20"),
            ("tax_bracket_3_upto", "500000"),
            ("tax_bracket_3_rate", "0.30"),
            ("tax_bracket_4_upto", "1000000"),
            ("tax_bracket_4_rate", "0.35"),
            ("tax_bracket_5_rate", "0.40"),
            ("stamp_tax_rate", "0.01"),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_string(), d(value)))
        .collect()
    }

    fn month(from: &str, until: &str, rates: Rates) -> Piece {
        Piece {
            from: NaiveDate::parse_from_str(from, "%Y-%m-%d").expect("a day"),
            until: NaiveDate::parse_from_str(until, "%Y-%m-%d").expect("a day"),
            rates,
        }
    }

    fn pay(gross: &str) -> Pay {
        Pay {
            gross: d(gross),
            days: 30,
            ..Pay::default()
        }
    }

    #[test]
    fn the_tariff_takes_each_bracket_s_rate_on_its_part() {
        let rates = rates();
        let day = NaiveDate::from_ymd_opt(2026, 1, 31).expect("a day");
        assert_eq!(tariff(d("50000"), &rates, day).unwrap(), d("5000"));
        assert_eq!(tariff(d("150000"), &rates, day).unwrap(), d("20000"));
        assert_eq!(tariff(d("1200000"), &rates, day).unwrap(), d("375000"));
    }

    #[test]
    fn a_month_works_out_to_the_cent() {
        let worked = work(
            &pay("30000"),
            &[month("2026-01-01", "2026-01-31", rates())],
            d("0"),
            d("0"),
        )
        .unwrap();
        assert_eq!(worked.sgk_base, d("30000"));
        assert_eq!(worked.employee_sgk, d("4200.00"));
        assert_eq!(worked.employee_unemployment, d("300.00"));
        assert_eq!(worked.tax_base, d("25500.00"));
        assert_eq!(worked.income_tax_worked, d("2550.00"));
        // The minimum wage's own: 20000 less 15% is 17000, taxed 1700.
        assert_eq!(worked.min_wage_tax_exemption, d("1700.00"));
        assert_eq!(worked.income_tax, d("850.00"));
        assert_eq!(worked.stamp_tax, d("100.00"));
        assert_eq!(worked.net, d("24550.00"));
        assert_eq!(worked.employer_sgk, d("6000.00"));
        assert_eq!(worked.employer_cost, d("36600.00"));
        // Every deduction and the net make the gross.
        assert_eq!(
            worked.net
                + worked.employee_sgk
                + worked.employee_unemployment
                + worked.income_tax
                + worked.stamp_tax,
            worked.total_pay
        );
    }

    #[test]
    fn a_rate_changing_inside_the_month_counts_each_day_by_its_own() {
        let mut later = rates();
        later.insert("sgk_employee_rate".into(), d("0.15"));
        // Thirty days, fifteen at 14% and fifteen at 15%, on a base of 30000.
        let pieces = [
            month("2026-04-01", "2026-04-15", rates()),
            month("2026-04-16", "2026-04-30", later),
        ];
        let worked = work(&pay("30000"), &pieces, d("0"), d("0")).unwrap();
        assert_eq!(worked.employee_sgk, d("4350.00"));
        assert_eq!(worked.sgk_base, d("30000.00"));
    }

    #[test]
    fn the_base_is_capped_at_the_ceiling() {
        let worked = work(
            &pay("150000"),
            &[month("2026-01-01", "2026-01-31", rates())],
            d("0"),
            d("0"),
        )
        .unwrap();
        assert_eq!(worked.sgk_base, d("100000.00"));
        assert_eq!(worked.employee_sgk, d("14000.00"));
    }

    #[test]
    fn the_cumulative_base_crosses_a_bracket() {
        // 25500 a month taxed: the fourth month crosses 100000.
        let worked = work(
            &pay("30000"),
            &[month("2026-04-01", "2026-04-30", rates())],
            d("76500"),
            d("51000"),
        )
        .unwrap();
        // 23500 at 10% and 2000 at 20%.
        assert_eq!(worked.income_tax_worked, d("2750.00"));
        // The minimum wage's own fourth month: 17000 at 10%, still under.
        assert_eq!(worked.min_wage_tax_exemption, d("1700.00"));
        assert_eq!(worked.income_tax, d("1050.00"));
    }

    #[test]
    fn a_minimum_wage_pays_no_income_or_stamp_tax() {
        let worked = work(
            &pay("20000"),
            &[month("2026-01-01", "2026-01-31", rates())],
            d("0"),
            d("0"),
        )
        .unwrap();
        assert_eq!(worked.income_tax, d("0"));
        assert_eq!(worked.stamp_tax, d("0"));
        assert_eq!(worked.net, d("17000.00"));
    }

    #[test]
    fn the_employer_share_and_the_net_stop_at_zero() {
        let mut rates = rates();
        rates.insert("sgk_employer_rate".into(), d("0.05"));
        rates.insert("treasury_discount_rate".into(), d("0.20"));
        rates.insert("sgk_employee_rate".into(), d("0.90"));
        rates.insert("stamp_tax_rate".into(), d("0.50"));
        let mut paying = pay("30000");
        paying.discount = true;
        let worked = work(
            &paying,
            &[month("2026-01-01", "2026-01-31", rates)],
            d("0"),
            d("0"),
        )
        .unwrap();
        assert_eq!(worked.employer_sgk, d("0"));
        assert_eq!(worked.net, d("0"));
        assert!(worked.treasury_discount > Decimal::ZERO);
    }

    #[test]
    fn a_missing_rate_is_named() {
        let mut rates = rates();
        rates.remove("stamp_tax_rate");
        let missing = work(
            &pay("30000"),
            &[month("2026-01-01", "2026-01-31", rates)],
            d("0"),
            d("0"),
        )
        .unwrap_err();
        assert_eq!(
            missing,
            Missing {
                key: "stamp_tax_rate".into(),
                day: NaiveDate::from_ymd_opt(2026, 1, 31).expect("a day"),
            }
        );
    }
}
