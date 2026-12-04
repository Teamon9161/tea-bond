//! Single-flow CNBD fixtures (last coupon period, zero-coupon, one-time interest) and independent
//! checks of price sensitivity / date boundaries.
use super::*;
use crate::bond::Amortization;
use tea_calendar::{Calendar, china::IB};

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
    assert_eq!(IB.find_workday(bond.maturity_date, 0), d(2027, 1, 11));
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
    // 2005063.IB, CNBD 2025-01-06. The final coupon year includes 2024-02-29, but the remaining
    // period does not: CNBD still divides by 365, not by the 366-day interest year.
    let bond = Bond {
        cp_rate: 0.029,
        carry_date: d(2020, 2, 24),
        ..bond(d(2025, 2, 24))
    };
    let date = d(2025, 1, 6);
    let ytm = 0.009838;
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
fn cnbd_remaining_period_skips_leap_day() {
    // 140215.IB, CNBD 2024-02-01: 132 actual days to 2024-06-12 include 2024-02-29 -> t = 131/365.
    let bond = Bond {
        cp_rate: 0.049,
        carry_date: d(2014, 6, 12),
        ..bond(d(2024, 6, 12))
    };
    let date = d(2024, 2, 1);
    let ytm = 0.020005;
    let dirty = bond
        .calc_dirty_price_with_ytm(ytm, date, None, None)
        .unwrap();
    assert!((dirty - 104.1522).abs() < 0.00005, "{dirty}");
    assert_eq!(
        bond.calc_macaulay_duration(ytm, date, None, None).unwrap(),
        131. / 365.
    );
}

#[test]
fn cnbd_interbank_accrued_interest_skips_leap_day() {
    // 140215.IB coupon period 2023-06-12 .. 2024-06-12 contains 2024-02-29: CNBD accrues
    // C · t/365 with Feb 29 excluded from both t and the period length (not t/366),
    // so 02-29 and 03-01 carry the same accrued interest.
    let bond = Bond {
        cp_rate: 0.049,
        carry_date: d(2014, 6, 12),
        ..bond(d(2024, 6, 12))
    };
    for (date, cnbd) in [
        (d(2024, 2, 1), 3.1414),
        (d(2024, 2, 29), 3.5173),
        (d(2024, 3, 1), 3.5173),
        (d(2024, 3, 5), 3.5709),
    ] {
        let ai = bond.calc_accrued_interest(date, None).unwrap();
        // CNBD AI = dirty − clean, each rounded to 4 decimals
        assert!((ai - cnbd).abs() <= 0.0001, "{date}: {ai}");
    }
}

#[test]
fn cnbd_zero_coupon_uses_interest_year_days() {
    // 239977.IB (贴现, carry 2023-12-04): its interest year contains 2024-02-29, so CNBD
    // discounts 32 actual days by 366 (unlike coupon bonds, which drop Feb 29 and use 365).
    let bond = Bond {
        cp_type: CouponType::ZeroCoupon,
        cp_rate: 0.,
        inst_freq: 0,
        carry_date: d(2023, 12, 4),
        issue_price: Some(99.421),
        ..bond(d(2024, 3, 4))
    };
    let date = d(2024, 2, 1);
    let ytm = 0.016838;
    let dirty = bond
        .calc_dirty_price_with_ytm(ytm, date, None, None)
        .unwrap();
    assert!((dirty - 99.8530).abs() < 0.00005, "{dirty}");
    let clean = bond
        .calc_clean_price_with_ytm(ytm, date, None, None)
        .unwrap();
    assert!((clean - 99.4776).abs() <= 0.0001, "{clean}");
    assert_eq!(
        bond.calc_macaulay_duration(ytm, date, None, None).unwrap(),
        32. / 366.
    );
}

#[test]
fn one_time_accrued_interest_skips_leap_day() {
    // Interest year 2023-06-01 .. 2024-06-01 contains 2024-02-29: CNBD accrues
    // C · t/TY with Feb 29 dropped from both (data: every 2024 one-time IB bond).
    let bond = Bond {
        cp_type: CouponType::OneTime,
        carry_date: d(2023, 6, 1),
        ..bond(d(2024, 6, 1))
    };
    let ai = |date| bond.calc_accrued_interest(date, None).unwrap();
    assert!((ai(d(2024, 3, 5)) - 3. * 277. / 365.).abs() < 1e-12);
    assert_eq!(ai(d(2024, 2, 29)), ai(d(2024, 3, 1)));
}

#[test]
fn cnbd_payment_on_ib_working_weekend_is_not_rolled() {
    // 2005965.IB, CNBD 2025-09-01: maturity 2025-09-28 is a Sunday but an interbank working day.
    let bond = Bond {
        cp_rate: 0.032,
        carry_date: d(2020, 9, 28),
        ..bond(d(2025, 9, 28))
    };
    let date = d(2025, 9, 1);
    let ytm = 0.012185;
    let dirty = bond
        .calc_dirty_price_with_ytm(ytm, date, None, None)
        .unwrap();
    assert!((dirty - 103.1071).abs() < 0.00005, "{dirty}");
    assert_eq!(
        bond.calc_macaulay_duration(ytm, date, None, None).unwrap(),
        27. / 365.
    );
}

#[test]
fn every_market_uses_the_interbank_payment_calendar() {
    let maturity = d(2027, 5, 8); // Saturday, interbank working day
    assert_eq!(IB.find_workday(maturity, 0), maturity);
    let date = d(2027, 5, 6);
    for mkt in [Market::IB, Market::SSE, Market::SH, Market::SZE, Market::SZ] {
        for inst_freq in [1, 2] {
            let bond = Bond {
                mkt,
                inst_freq,
                ..bond(maturity)
            };
            let cash = 100. + 3. / inst_freq as f64;
            let t = 2. / 365.;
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
fn cnbd_one_time_interest_bond() {
    // 260401.IB / 26农发01, 利随本清: carry 2026-01-06, maturity 2027-01-19 (1 year + 13 days).
    // CNBD 2026-12-03: ytm 1.2515%, dirty 101.3900, clean 100.0298.
    let bond = Bond {
        cp_type: CouponType::OneTime,
        cp_rate: 0.015,
        inst_freq: 1,
        carry_date: d(2026, 1, 6),
        maturity_date: d(2027, 1, 19),
        ..Default::default()
    };
    let date = d(2026, 12, 3);
    let ytm = 0.012515;
    let dirty = bond
        .calc_dirty_price_with_ytm(ytm, date, None, None)
        .unwrap();
    let ai = bond.calc_accrued_interest(date, None).unwrap();
    assert!((dirty - 101.39).abs() < 0.00005, "{dirty}");
    assert!((dirty - ai - 100.0298).abs() < 0.00005, "{}", dirty - ai);
    // Accrual is continuous across the first anniversary and reaches the paid interest at maturity.
    let interest = 1.5 * (1. + 13. / 365.);
    assert_eq!(bond.cash_flows(date).unwrap()[0].coupon, interest);
    assert!((bond.calc_accrued_interest(d(2027, 1, 19), None).unwrap() - interest).abs() < 1e-12);
    let before = bond.calc_accrued_interest(d(2027, 1, 5), None).unwrap();
    let after = bond.calc_accrued_interest(d(2027, 1, 6), None).unwrap();
    assert!((after - before - 1.5 / 365.).abs() < 1e-12);
}

#[test]
fn multi_year_one_time_interest_accrues_from_carry_date() {
    let bond = Bond {
        cp_type: CouponType::OneTime,
        cp_rate: 0.03,
        inst_freq: 1,
        carry_date: d(2026, 1, 6),
        maturity_date: d(2029, 1, 6),
        ..Default::default()
    };
    let ai = |date| bond.calc_accrued_interest(date, None).unwrap();
    assert!((ai(d(2026, 12, 4)) - 3. * 332. / 365.).abs() < 1e-12);
    // interest year 2028-01-06 .. 2029-01-06 contains 2028-02-29: 59 of 365 days
    assert!((ai(d(2028, 3, 6)) - (6. + 3. * 59. / 365.)).abs() < 1e-12);
    // More than one year to maturity: annual compounding, duration t/(1+y).
    let date = d(2026, 12, 4);
    let t = bond.payment_years(date, bond.maturity_date);
    assert!(t > 1.);
    let p = bond
        .calc_dirty_price_with_ytm(0.02, date, None, None)
        .unwrap();
    assert_eq!(p, 109. / 1.02f64.powf(t));
    assert!((bond.calc_ytm_with_price(p, date, None, None).unwrap() - 0.02).abs() < 1e-12);
    assert_eq!(
        bond.calc_duration(0.02, date, None, None).unwrap(),
        t / 1.02
    );
}

#[test]
fn cnbd_zero_coupon_bond() {
    // 259960.IB / 25贴现国债60, issue price 99.69. CNBD 2025-12-17: ytm 1.125%, dirty 99.9753, clean 99.6926.
    let bond = Bond {
        cp_type: CouponType::ZeroCoupon,
        cp_rate: 0.,
        inst_freq: 0,
        carry_date: d(2025, 9, 25),
        maturity_date: d(2025, 12, 25),
        issue_price: Some(99.69),
        ..Default::default()
    };
    let date = d(2025, 12, 17);
    let ytm = 0.01125;
    let dirty = bond
        .calc_dirty_price_with_ytm(ytm, date, None, None)
        .unwrap();
    let clean = bond
        .calc_clean_price_with_ytm(ytm, date, None, None)
        .unwrap();
    assert!((dirty - 99.9753).abs() < 0.00005, "{dirty}");
    assert!((clean - 99.6926).abs() < 0.00005, "{clean}");
    let t = 8. / 365.;
    assert_eq!(
        bond.calc_duration(ytm, date, None, None).unwrap(),
        t / (1. + ytm * t)
    );
    // A zero-coupon bond without an issue price has no accrued interest: report it instead of 0.
    let unknown = Bond {
        issue_price: None,
        ..bond.clone()
    };
    assert!(unknown.calc_accrued_interest(date, None).is_err());
    assert_eq!(
        unknown
            .calc_dirty_price_with_ytm(ytm, date, None, None)
            .unwrap(),
        dirty
    );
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
        d(2027, 5, 8), // interbank working weekend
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
                let payment = IB.find_workday(maturity, 0);
                let leap = d(2024, 2, 29);
                let leap_days = i64::from(date <= leap && leap < payment);
                let t = ((payment - date).num_days() - leap_days) as f64 / 365.;
                if t == 0. {
                    // valued on 02-29 with payment on 03-01: the only remaining day is not counted
                    assert!(
                        bond.calc_ytm_with_price(103., date, None, None)
                            .unwrap()
                            .is_nan()
                    );
                    continue;
                }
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
fn multi_period_prices_keep_the_periodic_formulas() {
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
        let mac = sch.flows.macaulay_duration(y, f, days / ty);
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
}

#[test]
fn on_and_after_payment_date_the_final_flow_has_zero_time() {
    // Maturity on a Sunday rolls to Monday: on the nominal date the flow is still one day away,
    // on/after the payment date it is worth its face amount with zero duration.
    let bullet = bond(d(2027, 5, 9));
    assert_eq!(IB.find_workday(bullet.maturity_date, 0), d(2027, 5, 10));
    let p = bullet
        .calc_dirty_price_with_ytm(0.02, d(2027, 5, 9), None, None)
        .unwrap();
    assert_eq!(p, 103. / (1. + 0.02 / 365.));
    for date in [d(2027, 5, 10), d(2027, 5, 11)] {
        assert_eq!(
            bullet
                .calc_dirty_price_with_ytm(0.02, date, None, None)
                .unwrap(),
            103.
        );
        assert_eq!(bullet.calc_duration(0.02, date, None, None).unwrap(), 0.);
        assert!(
            bullet
                .calc_ytm_with_price(103., date, None, None)
                .unwrap()
                .is_nan()
        );
    }
}
