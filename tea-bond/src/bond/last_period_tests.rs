//! Last-period CNBD fixtures and independent checks of price sensitivity / date boundaries.
use super::*;
use crate::bond::Amortization;
use tea_calendar::china::IB;

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

fn bond(maturity: NaiveDate) -> Bond {
    Bond {
        carry_date: maturity - Months::new(60),
        maturity_date: maturity,
        cp_rate: 0.03,
        amortization: Some(vec![]),
        ..Default::default()
    }
}

#[test]
fn cnbd_2005030_discounts_to_monday() {
    let bond = Bond {
        cp_rate: 0.0332,
        carry_date: d(2020, 1, 10),
        ..bond(d(2027, 1, 10))
    };
    let date = d(2026, 12, 3);
    let ytm = 0.009262;
    assert_eq!(SSE.find_workday(bond.maturity_date, 0), d(2027, 1, 11));
    let clean = bond
        .calc_clean_price_with_ytm(ytm, date, None, None)
        .unwrap();
    let duration = bond.calc_duration(ytm, date, None, None).unwrap();
    // CNBD 2026-12-03, published to four decimal places.
    assert!((clean - 100.2435).abs() < 0.00005, "{clean}");
    assert!((duration - 0.1067).abs() < 0.00005, "{duration}");
    assert_eq!(
        bond.calc_macaulay_duration(ytm, date, None, None).unwrap(),
        39. / 365.
    );
}

#[test]
fn cnbd_leap_coupon_year_still_discounts_on_365() {
    // 2005063.IB, CNBD 2025-01-06. The final coupon year includes 2024-02-29.
    // Historical observation only: the June 2026 methodology specifies actual interest-year TY.
    let bond = Bond {
        cp_rate: 0.029,
        carry_date: d(2020, 2, 24),
        ..bond(d(2025, 2, 24))
    };
    let date = d(2025, 1, 6);
    let ytm = 0.009838;
    assert_eq!(bond.get_last_cp_year_days().unwrap(), 366);
    let dirty = bond
        .calc_dirty_price_with_ytm(ytm, date, None, None)
        .unwrap();
    assert!((dirty - 102.7643).abs() < 0.00005, "{dirty}");
    assert!((bond.calc_duration(ytm, date, None, None).unwrap() - 0.1341).abs() < 0.00005);
    let using_366 = 102.9 / (1. + ytm * 49. / 366.);
    assert!((using_366 - 102.7643).abs() > 0.0003);
    assert!((bond.calc_ytm_with_price(dirty, date, None, None).unwrap() - ytm).abs() < 1e-12);
}

#[test]
fn last_payment_uses_sse_even_on_ib_working_weekends() {
    let maturity = d(2027, 5, 8);
    assert_eq!(IB.find_workday(maturity, 0), maturity);
    assert_eq!(SSE.find_workday(maturity, 0), d(2027, 5, 10));
    let date = d(2027, 5, 7);
    for mkt in [Market::IB, Market::SSE, Market::SH, Market::SZE, Market::SZ] {
        for inst_freq in [1, 2] {
            let bond = Bond {
                mkt,
                inst_freq,
                ..bond(maturity)
            };
            let cash = 100. + 3. / inst_freq as f64;
            let t = 3. / 365.;
            let price = bond
                .calc_dirty_price_with_ytm(0.02, date, None, None)
                .unwrap();
            assert_eq!(price, cash / (1. + 0.02 * t));
            assert_eq!(
                bond.calc_duration(0.02, date, None, None).unwrap(),
                t / (1. + 0.02 * t)
            );
        }
    }
}

#[test]
fn prices_yields_and_sensitivities_agree_across_calendar_boundaries() {
    for maturity in [
        d(2024, 2, 29), // leap day, including an anchored 02-28 coupon schedule
        d(2024, 3, 1),
        d(2024, 6, 15),  // weekend
        d(2025, 12, 31), // year boundary
        d(2026, 10, 1),  // long holiday
        d(2027, 1, 10),
        d(2027, 5, 8), // working weekend for IB, closed for SSE
    ] {
        for inst_freq in [1, 2] {
            let bond = Bond {
                inst_freq,
                carry_date: maturity - Months::new(48),
                ..bond(maturity)
            };
            for days in [1, 20, 90] {
                let date = maturity - chrono::Days::new(days);
                let cp_dates = bond.get_nearest_cp_date(date).unwrap();
                assert_eq!(bond.remain_cp_num(date, Some(cp_dates.1)).unwrap(), 1);
                let payment = SSE.find_workday(maturity, 0);
                let t = (payment - date).num_days() as f64 / 365.;
                for y in [-0.01, 0., 0.01, 0.08] {
                    let p = bond.calc_dirty_price_with_ytm(y, date, None, None).unwrap();
                    let supplied = bond
                        .calc_dirty_price_with_ytm(y, date, Some(cp_dates), Some(1))
                        .unwrap();
                    assert_eq!(p.to_bits(), supplied.to_bits());
                    assert_eq!(bond.calc_macaulay_duration(y, date, None, None).unwrap(), t);
                    let back = bond.calc_ytm_with_price(p, date, None, None).unwrap();
                    assert!((back - y).abs() < 2e-11, "{maturity} {date} {y} {back}");
                    let h = 1e-5;
                    let up = bond
                        .calc_dirty_price_with_ytm(y + h, date, None, None)
                        .unwrap();
                    let dn = bond
                        .calc_dirty_price_with_ytm(y - h, date, None, None)
                        .unwrap();
                    let numeric = (dn - up) / (2. * h * p);
                    let analytic = bond.calc_duration(y, date, None, None).unwrap();
                    assert!(
                        (numeric - analytic).abs() < 1e-8,
                        "{maturity} {date} {numeric} {analytic}"
                    );
                }
            }
        }
    }
}

#[test]
fn cnbd_last_amortizing_payment_uses_original_face_and_adjusted_date() {
    // 104880.IB / 20深圳债70, full Wind principal schedule, CNBD 2026-12-03.
    let bond = Bond {
        cp_rate: 0.0331,
        carry_date: d(2020, 8, 28),
        par_value: 25.,
        amortization: Some(
            (2024..=2027)
                .map(|y| Amortization::new(d(y, 8, 28), 25.))
                .collect(),
        ),
        ..bond(d(2027, 8, 28))
    };
    let date = d(2026, 12, 3);
    assert_eq!(bond.cash_flows(date).unwrap().len(), 1);
    let ytm = 0.0111;
    let clean = bond
        .calc_clean_price_with_ytm(ytm, date, None, None)
        .unwrap();
    let duration = bond.calc_duration(ytm, date, None, None).unwrap();
    assert!((clean - 25.3972).abs() < 0.00005, "{clean}");
    assert!((duration - 0.7337).abs() < 0.00005, "{duration}");
    let other_par = Bond {
        par_value: 100.,
        ..bond.clone()
    };
    assert_eq!(
        clean.to_bits(),
        other_par
            .calc_clean_price_with_ytm(ytm, date, None, None)
            .unwrap()
            .to_bits()
    );
}

#[test]
fn early_full_repayment_uses_cash_flow_date_before_contract_maturity() {
    let bond = Bond {
        carry_date: d(2020, 6, 15),
        amortization: Some(vec![
            Amortization::new(d(2026, 6, 15), 50.),
            Amortization::new(d(2027, 6, 15), 50.),
        ]),
        ..bond(d(2030, 6, 15))
    };
    let date = d(2026, 12, 3);
    let flows = bond.cash_flows(date).unwrap();
    assert_eq!(flows.len(), 1);
    assert_eq!(flows[0].date, d(2027, 6, 15));
    let t = 194. / 365.;
    let p = bond
        .calc_dirty_price_with_ytm(0.02, date, None, None)
        .unwrap();
    assert_eq!(p, 51.5 / (1. + 0.02 * t));
    assert_eq!(
        bond.calc_duration(0.02, date, None, None).unwrap(),
        t / (1. + 0.02 * t)
    );
    for date in [d(2027, 6, 15), d(2027, 6, 16)] {
        assert_eq!(bond.remain_principal(date).unwrap(), 0.);
        assert!(
            bond.calc_dirty_price_with_ytm(0.02, date, None, None)
                .is_err()
        );
    }
}

#[test]
fn multi_period_prices_and_zero_count_keep_the_existing_formulas() {
    let bullet = bond(d(2027, 5, 8));
    let amortizing = Bond {
        amortization: Some(vec![
            Amortization::new(d(2026, 5, 8), 50.),
            Amortization::new(d(2027, 5, 8), 50.),
        ]),
        ..bullet.clone()
    };
    for bond in [bullet.clone(), amortizing] {
        let date = d(2025, 12, 3);
        let sch = bond.pricing_schedule(date, None, None).unwrap();
        assert!(sch.flows.len() > 1);
        let days = (sch.next_cp_date - date).num_days() as f64;
        let ty = (sch.next_cp_date - sch.pre_cp_date).num_days() as f64;
        let y = 0.02;
        let f = bond.inst_freq as f64;
        let expected = sch.flows.pv_compound(y, f, days / ty);
        assert_eq!(
            bond.calc_dirty_price_with_ytm(y, date, None, None)
                .unwrap()
                .to_bits(),
            expected.to_bits()
        );
        let mac = sch.flows.macaulay_duration(y, f, days, ty);
        assert_eq!(
            bond.calc_macaulay_duration(y, date, None, None)
                .unwrap()
                .to_bits(),
            mac.to_bits()
        );
        assert_eq!(
            bond.calc_duration(y, date, None, None).unwrap().to_bits(),
            (mac / (1. + y / f)).to_bits()
        );
    }
    // Keep the legacy pricing n=0 convention, including the gap before the
    // holiday-adjusted payment. Public-flow boundary tests live in cash_flow.rs.
    for date in [d(2027, 5, 8), d(2027, 5, 9), d(2027, 5, 10)] {
        let sch = bullet.pricing_schedule(date, None, None).unwrap();
        assert_eq!(sch.flows.len(), 0);
        let days = (sch.next_cp_date - date).num_days() as f64;
        let expected = 103. / (1. + 0.02 * days / 365.);
        assert_eq!(
            bullet
                .calc_dirty_price_with_ytm(0.02, date, None, None)
                .unwrap()
                .to_bits(),
            expected.to_bits()
        );
        assert_eq!(
            bullet
                .calc_duration(0.02, date, None, None)
                .unwrap()
                .to_bits(),
            (sch.flows.macaulay_duration(
                0.02,
                1.,
                days,
                (sch.next_cp_date - sch.pre_cp_date).num_days() as f64
            ) / 1.02)
                .to_bits()
        );
    }
}
