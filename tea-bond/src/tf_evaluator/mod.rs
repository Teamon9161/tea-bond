mod evaluator;
mod impl_traits;
mod update_with_new_info;

pub use evaluator::TfEvaluator;

#[cfg(test)]
mod tests {
    use crate::*;
    use chrono::NaiveDate;
    fn assert_approx_eq(a: Option<f64>, b: f64) {
        assert!((a.unwrap() - b).abs() < 1e-10, "{} != {}", a.unwrap(), b);
    }

    fn get_evaluator() -> TfEvaluator {
        let json_str = r#"
        {
            "bond_code": "240006.IB",
            "mkt": "IB",
            "abbr": "24附息国债06",
            "par_value": 100.0,
            "cp_type": "Coupon_Bear",
            "interest_type": "Fixed",
            "cp_rate_1st": 0.0228,
            "base_rate": null,
            "rate_spread": null,
            "inst_freq": 1,
            "carry_date": "2024-03-25",
            "maturity_date": "2031-03-25",
            "day_count": "ACT/ACT"
        }
        "#;

        let bond: Bond = serde_json::from_str(json_str).unwrap();
        let future = Future::new("T2409");
        let future_price = FuturePrice {
            future: future.into(),
            price: 105.5,
        };
        let bond_ytm = BondYtm::new(bond, 2.115 * 0.01);
        TfEvaluator {
            date: NaiveDate::from_ymd_opt(2024, 8, 12).unwrap(),
            future: future_price,
            bond: bond_ytm,
            capital_rate: 1.9 / 100.,
            ..Default::default()
        }
    }

    #[test]
    fn test_calc_all() {
        let evaluator = get_evaluator().calc_all().unwrap();
        assert!(evaluator.is_deliverable().unwrap());
        assert_approx_eq(evaluator.clean_price, 101.00322640481077);
        assert_approx_eq(evaluator.dirty_price, 101.87774695275598);
        assert_approx_eq(evaluator.accrued_interest, 0.8745205479452056);
        assert_approx_eq(evaluator.duration, 6.040420842016215);
        assert_approx_eq(evaluator.cf, 0.958);
        // 期货的缴款日由于是中秋节，所以会顺延到下一个交易日，计算结果与原本有所不同
        assert_approx_eq(evaluator.deliver_accrued_interest, 1.1118904);
        assert_approx_eq(evaluator.deliver_cost, 101.87774695275598);
        assert_approx_eq(evaluator.future_dirty_price, 102.1808904);
        assert_approx_eq(evaluator.f_b_spread, 0.3031434472440253);
        assert_approx_eq(evaluator.basis_spread, -0.06577359518922776);
        assert_approx_eq(evaluator.net_basis_spread, -0.1016208902580227);
        assert_approx_eq(evaluator.carry, 0.03584729506879494);
        assert_approx_eq(evaluator.irr, 0.028581046130913425);
        assert_approx_eq(evaluator.future_ytm, 0.021016611992962765);
    }

    fn get_evaluator_without_cp_before_deliver_date() -> TfEvaluator {
        let bond_str = r#"
            {
                "bond_code": "230026.IB",
                "mkt": "IB",
                "abbr": "23附息国债26",
                "par_value": 100.0,
                "cp_type": "Coupon_Bear",
                "interest_type": "Fixed",
                "cp_rate_1st": 0.0267,
                "base_rate": null,
                "rate_spread": null,
                "inst_freq": 2,
                "carry_date": "2023-11-25",
                "maturity_date": "2033-11-25",
                "day_count": "ACT/ACT"
            }
        "#;
        let bond: Bond = serde_json::from_str(bond_str).unwrap();
        get_evaluator().calc_all().unwrap().update_with_new_info(
            NaiveDate::from_ymd_opt(2024, 2, 20).unwrap(),
            ("T2403", 105.5),
            (bond, 0.0267),
            0.019,
            None,
        )
    }

    #[test]
    fn test_without_cp_before_deliver_date_calc() {
        let evaluator = get_evaluator_without_cp_before_deliver_date()
            .calc_all()
            .unwrap();
        assert!(evaluator.is_deliverable().unwrap());
        assert_approx_eq(evaluator.accrued_interest, 0.6416850828729281);
        assert_approx_eq(evaluator.dirty_price, 100.63947554800342);
        assert_approx_eq(evaluator.clean_price, 99.99779046513049);
        assert_approx_eq(evaluator.duration, 8.488421036353376);
        assert_approx_eq(evaluator.cf, 0.9725);
        assert_approx_eq(evaluator.basis_spread, -2.600959534869517);
        assert_approx_eq(evaluator.carry, 0.040498605500624243);
        assert_approx_eq(evaluator.net_basis_spread, -2.6414581403701414);
        assert_approx_eq(evaluator.f_b_spread, 2.7514722519965886);
        assert_approx_eq(evaluator.deliver_accrued_interest, 0.7921978);
        assert_approx_eq(evaluator.deliver_cost, 100.63947554800342);
        assert_approx_eq(evaluator.future_dirty_price, 103.3909478);
        assert_approx_eq(evaluator.irr, 0.47519333670070263);
        assert_approx_eq(evaluator.future_ytm, 0.023684606758837896);
    }

    #[test]
    fn test_2_inst_freq_with_cp_before_deliver_date() {
        let evaluator = get_evaluator_without_cp_before_deliver_date()
            .calc_all()
            .unwrap();
        let bond_ytm = evaluator.bond.clone();
        let evaluator = evaluator
            .update_with_new_info(
                NaiveDate::from_ymd_opt(2024, 2, 20).unwrap(),
                ("T2406", 103.58),
                bond_ytm,
                0.019,
                None,
            )
            .calc_all()
            .unwrap();
        assert!(evaluator.is_deliverable().unwrap());
        assert_approx_eq(evaluator.accrued_interest, 0.6416850828729281);
        assert_approx_eq(evaluator.dirty_price, 100.63947554800342);
        assert_approx_eq(evaluator.clean_price, 99.99779046513049);
        assert_approx_eq(evaluator.duration, 8.488421036353376);
        assert_approx_eq(evaluator.cf, 0.9731);
        assert_approx_eq(evaluator.basis_spread, -0.7959075348694995);
        assert_approx_eq(evaluator.carry, 0.2456998535269741);
        assert_approx_eq(evaluator.net_basis_spread, -1.0416073883964736);
        assert_approx_eq(evaluator.f_b_spread, 1.6633528519965637);
        assert_approx_eq(evaluator.deliver_accrued_interest, 0.1741304);
        assert_approx_eq(evaluator.deliver_cost, 99.30447554800342);
        assert_approx_eq(evaluator.future_dirty_price, 100.96782839999999);
        assert_approx_eq(evaluator.irr, 0.050830614838650416);
        assert_approx_eq(evaluator.future_ytm, 0.025745910924314473);
    }

    #[test]
    fn test_2_inst_freq_with_2cps_before_deliver_date() {
        let evaluator = get_evaluator_without_cp_before_deliver_date()
            .calc_all()
            .unwrap();
        let bond = evaluator.bond.bond.clone();
        let evaluator = evaluator
            .update_with_new_info(
                NaiveDate::from_ymd_opt(2024, 4, 23).unwrap(),
                ("T2412", 104.745),
                (bond, 0.0226),
                0.019,
                None,
            )
            .calc_all()
            .unwrap();
        assert!(evaluator.is_deliverable().unwrap());
        assert_approx_eq(evaluator.accrued_interest, 1.0989779005524862);
        assert_approx_eq(evaluator.dirty_price, 104.61459099048156);
        assert_approx_eq(evaluator.clean_price, 103.51561308992908);
        assert_approx_eq(evaluator.duration, 8.361409491803663);
        assert_approx_eq(evaluator.cf, 0.9743);
        assert_approx_eq(evaluator.basis_spread, 1.4625595899290715);
        assert_approx_eq(evaluator.carry, 0.45305727079283553);
        assert_approx_eq(evaluator.net_basis_spread, 1.009502319136236);
        assert_approx_eq(evaluator.f_b_spread, 0.2707277095184395);
        assert_approx_eq(evaluator.deliver_accrued_interest, 0.1622652);
        assert_approx_eq(evaluator.deliver_cost, 101.94459099048156);
        assert_approx_eq(evaluator.future_dirty_price, 102.2153187);
        assert_approx_eq(evaluator.irr, 0.004017892383180317);
        assert_approx_eq(evaluator.future_ytm, 0.02413185929999263);
    }

    /// 覆盖 0/1/2 次期间付息的几种场景
    fn future_ytm_scenarios() -> Vec<TfEvaluator> {
        let base = get_evaluator_without_cp_before_deliver_date();
        let bond = base.bond.bond.clone();
        vec![
            get_evaluator(),
            base.clone(),
            base.clone().update_with_new_info(
                NaiveDate::from_ymd_opt(2024, 2, 20).unwrap(),
                ("T2406", 103.58),
                (bond.clone(), 0.0267),
                0.019,
                None,
            ),
            base.update_with_new_info(
                NaiveDate::from_ymd_opt(2024, 4, 23).unwrap(),
                ("T2412", 104.745),
                (bond, 0.0226),
                0.019,
                None,
            ),
        ]
    }

    fn with_bond_ytm(e: &TfEvaluator, ytm: f64) -> TfEvaluator {
        TfEvaluator::new(
            e.date,
            e.future.clone(),
            BondYtm::new(e.bond.bond.clone(), ytm),
            e.capital_rate,
        )
    }

    #[test]
    fn test_spot_future_ytm_independent_of_bond_ytm() {
        for e in future_ytm_scenarios() {
            let base_ytm = e.bond.ytm();
            let expect = with_bond_ytm(&e, base_ytm)
                .with_future_ytm(false)
                .unwrap()
                .future_ytm
                .unwrap();
            for shift in [-0.01, -0.001, 0.001, 0.01] {
                let got = with_bond_ytm(&e, base_ytm + shift)
                    .with_future_ytm(false)
                    .unwrap()
                    .future_ytm;
                assert_approx_eq(got, expect);
            }
        }
    }

    /// 净基差为 0 时，即期等价收益率应等于现券 ytm
    #[test]
    fn test_spot_future_ytm_equals_bond_ytm_at_zero_net_basis() {
        for e in future_ytm_scenarios() {
            let fy = e
                .clone()
                .with_future_ytm(false)
                .unwrap()
                .future_ytm
                .unwrap();
            let nb = with_bond_ytm(&e, fy)
                .with_net_basis_spread()
                .unwrap()
                .net_basis_spread
                .unwrap();
            assert!(nb.abs() < 1e-8, "net basis {nb} != 0");
        }
    }

    #[test]
    fn test_dv_neutral_metrics_match_price_sensitivity() {
        // Derive sensitivities from prices independently of the duration formula.
        let sensitivity = |e: &TfEvaluator| {
            let h = 1e-6;
            let price = |y| {
                e.bond
                    .calc_dirty_price_with_ytm(y, e.date, None, None)
                    .unwrap()
            };
            (price(e.bond.ytm() - h) - price(e.bond.ytm() + h)) / (2. * h)
        };
        for e in future_ytm_scenarios() {
            let cash_dv = sensitivity(&e);
            assert!((e.clone().dv01().unwrap() - cash_dv).abs() < 2e-5);

            let ctd = BondYtm::new(
                Bond {
                    carry_date: NaiveDate::from_ymd_opt(2020, 6, 15).unwrap(),
                    maturity_date: NaiveDate::from_ymd_opt(2033, 6, 15).unwrap(),
                    cp_rate: 0.025,
                    inst_freq: 1,
                    amortization: Some(vec![]),
                    ..Default::default()
                },
                0.023,
            );
            let ctd_e = TfEvaluator {
                bond: ctd.clone(),
                dirty_price: None,
                duration: None,
                cf: None,
                ..e.clone()
            }
            .with_cf()
            .unwrap();
            let future_dv = sensitivity(&ctd_e) / ctd_e.cf.unwrap();
            assert!((e.clone().future_dv01(Some(ctd.clone())).unwrap() - future_dv).abs() < 2e-5);

            let neutral_cf = cash_dv / future_dv;
            assert!((e.clone().neutral_cf(ctd.clone()).unwrap() - neutral_cf).abs() < 1e-8);
            let priced = e.clone().with_clean_price().unwrap().with_carry().unwrap();
            let expected = priced.clean_price.unwrap()
                - neutral_cf * priced.future.price
                - priced.carry.unwrap();
            assert!((e.neutral_net_basis_spread(ctd).unwrap() - expected).abs() < 1e-6);
        }
    }

    #[test]
    fn test_cf_with_cffex() {
        let bond_vec = vec![
            "240006", "210009", "240013", "240013", "210017", "210017", "210017", "240017",
            "240017", "240017",
        ];
        let future_vec = vec![
            "T2409", "T2409", "T2409", "T2412", "T2409", "T2412", "T2503", "T2409", "T2412",
            "T2503",
        ];
        let cf_vec = vec![
            0.958, 1.0012, 0.9469, 0.9486, 0.9929, 0.9932, 0.9934, 0.9241, 0.9258, 0.9274,
        ];
        let mut evaluator = TfEvaluator::default();
        for ((code, future), expect_cf) in bond_vec.iter().zip(future_vec.iter()).zip(cf_vec.iter())
        {
            evaluator = evaluator
                .update_with_new_info(
                    NaiveDate::from_ymd_opt(2024, 9, 4).unwrap(),
                    (*future, f64::NAN),
                    (format!("{}.IB", code), f64::NAN),
                    f64::NAN,
                    None,
                )
                .with_cf()
                .unwrap();
            assert_approx_eq(evaluator.cf, *expect_cf);
        }
    }
}
