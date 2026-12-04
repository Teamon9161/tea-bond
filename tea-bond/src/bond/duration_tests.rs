use super::*;

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

#[test]
fn compound_duration_matches_price_sensitivity_for_unequal_periods() {
    for (carry, maturity, date) in [
        (d(2020, 6, 15), d(2030, 6, 15), d(2023, 7, 3)), // leap coupon year
        (d(2020, 6, 15), d(2030, 6, 15), d(2026, 12, 3)), // 182/183-day half years
        (d(2020, 2, 29), d(2032, 2, 29), d(2024, 3, 1)), // leap-day anchor
        (d(2019, 5, 31), d(2029, 5, 31), d(2026, 12, 3)), // month-end clamping
    ] {
        for inst_freq in [1, 2, 4] {
            for amortizing in [false, true] {
                let amortization = if amortizing {
                    Some(vec![
                        Amortization::new(maturity - Months::new(24), 25.),
                        Amortization::new(maturity - Months::new(12), 25.),
                        Amortization::new(maturity, 50.),
                    ])
                } else {
                    Some(vec![])
                };
                let bond = Bond {
                    carry_date: carry,
                    maturity_date: maturity,
                    inst_freq,
                    cp_rate: 0.03,
                    amortization,
                    ..Default::default()
                };
                assert!(bond.pricing_schedule(date, None, None).unwrap().flows.len() > 1);
                for y in [-0.01, 0., 0.025, 0.08] {
                    let h = 1e-6;
                    let price = bond.calc_dirty_price_with_ytm(y, date, None, None).unwrap();
                    let up = bond
                        .calc_dirty_price_with_ytm(y + h, date, None, None)
                        .unwrap();
                    let down = bond
                        .calc_dirty_price_with_ytm(y - h, date, None, None)
                        .unwrap();
                    let numeric = (down - up) / (2. * h * price);
                    let duration = bond.calc_duration(y, date, None, None).unwrap();
                    assert!(
                        (duration - numeric).abs() < 1e-8,
                        "{carry} {date} f={inst_freq}, amortizing={amortizing}, y={y}: {duration} vs {numeric}"
                    );
                    let macaulay = bond.calc_macaulay_duration(y, date, None, None).unwrap();
                    assert_eq!(
                        duration.to_bits(),
                        (macaulay / (1. + y / inst_freq as f64)).to_bits()
                    );
                }
            }
        }
    }
}

#[test]
fn compound_duration_matches_cnbd_amortizing_fixture() {
    // 104854.IB: full principal schedule, CNBD 2026-12-03.
    let bond = Bond {
        carry_date: d(2020, 8, 14),
        maturity_date: d(2035, 8, 14),
        cp_rate: 0.037,
        par_value: 90.,
        inst_freq: 2,
        amortization: Some(
            (2026..=2035)
                .map(|y| Amortization::new(d(y, 8, 14), 10.))
                .collect(),
        ),
        ..Default::default()
    };
    let date = d(2026, 12, 3);
    let duration = bond.calc_duration(0.014297, date, None, None).unwrap();
    assert!((duration - 4.3246).abs() < 0.00005, "{duration}");
}
