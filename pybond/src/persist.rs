use std::borrow::Cow;

use chrono::NaiveDate;
use itertools::izip;
use pyo3::{exceptions::PyValueError, prelude::*};
use pyo3_polars::PyDataFrame;
use tea_bond::{Amortization, Bond, WindSqlRow};
use tevec::export::polars::prelude::*;

macro_rules! auto_cast {
    // for one expression
    ($arm: ident ($se: expr)) => {
        if let DataType::$arm = $se.dtype() {
            $se
        } else {
            &$se.cast(&DataType::$arm).unwrap()
        }
    };
    // for multiple expressions
    ($arm: ident ($($se: expr),*)) => {
        ($(
            if let DataType::$arm = $se.dtype() {
                $se
            } else {
                &$se.cast(&DataType::$arm).unwrap()
            }
        ),*)
    };
}

/// 解析日期字符串，支持三种格式：
/// - `"20330911"`     (Wind SQL YYYYMMDD)
/// - `"2033-09-11"`   (Polars Date → String)
/// - `"2033-09-11 00:00:00"` (Polars Datetime → String)
fn parse_date_flexible(d: &str, field: &str) -> Option<NaiveDate> {
    if d.is_empty() {
        return None;
    }
    // YYYYMMDD
    if let Ok(date) = NaiveDate::parse_from_str(d, "%Y%m%d") {
        return Some(date);
    }
    // YYYY-MM-DD 或 YYYY-MM-DD HH:MM:SS（取前10位）
    let prefix = if d.len() >= 10 { &d[..10] } else { d };
    if let Ok(date) = NaiveDate::parse_from_str(prefix, "%Y-%m-%d") {
        return Some(date);
    }
    panic!("Can not parse {field}: {d:?}");
}

#[pyfunction]
pub fn update_info_from_wind_sql_df(df: PyDataFrame) -> PyResult<()> {
    // use tevec::export::polars::prelude::Series;
    let df = df.0;
    let height = df.height();

    let col = |name: &str| -> &Column {
        if let Ok(c) = df.column(name) {
            c
        } else if let Ok(c) = df.column(&name.to_uppercase()) {
            c
        } else {
            panic!("column {} not found in update info", name)
        }
    };

    // 自动类型对齐
    let s_windcode = auto_cast!(String(col("s_info_windcode")));
    let s_name = auto_cast!(String(col("s_info_name")));
    let b_par = auto_cast!(Float64(col("b_info_par")));
    // 当前面值是可选列，老的 wind_sql 表可能没有
    let b_curpar: Vec<Option<f64>> = df
        .column("b_info_curpar")
        .or_else(|_| df.column("B_INFO_CURPAR"))
        .ok()
        .and_then(|c| c.cast(&DataType::Float64).ok())
        .map(|c| c.f64().unwrap().into_iter().collect())
        .unwrap_or_else(|| vec![None; height]);
    // 还本计划是可选列: json 字符串 `[{"date": "2037-09-08", "principal": 10.0}, ...]`,
    // `[]` 为子弹券, 空值为未知(读取时自动从 Wind 补全; 已缓存的计划不会被覆盖)。
    // Python 侧 update_info 会把 List[Struct] 列转成这种字符串
    let amortization: Vec<Option<String>> = df
        .column("amortization")
        .or_else(|_| df.column("AMORTIZATION"))
        .ok()
        .map(|c| {
            c.cast(&DataType::String)
                .map(|c| c.str().unwrap().into_iter().map(|s| s.map(str::to_owned)).collect())
        })
        .transpose()
        .map_err(|e| PyValueError::new_err(format!("amortization column: {e}")))?
        .unwrap_or_else(|| vec![None; height]);
    let b_coupon = auto_cast!(Int32(col("b_info_coupon")));
    let b_interesttype = auto_cast!(Int32(col("b_info_interesttype")));
    let b_couponrate = auto_cast!(Float64(col("b_info_couponrate")));
    let b_spread = auto_cast!(Float64(col("b_info_spread")));
    let b_interestfrequency = auto_cast!(String(col("b_info_interestfrequency")));
    let b_carrydate = auto_cast!(String(col("b_info_carrydate")));
    let b_maturitydate = auto_cast!(String(col("b_info_maturitydate")));
    let b_referyield = auto_cast!(Float64(col("b_tendrst_referyield")));
    let b_issueprice = auto_cast!(Float64(col("b_info_issueprice")));
    let iter = izip!(
        s_windcode.str().unwrap(),
        s_name.str().unwrap(),
        b_par.f64().unwrap(),
        b_coupon.i32().unwrap(),
        b_interesttype.i32().unwrap(),
        b_couponrate.f64().unwrap(),
        b_spread.f64().unwrap(),
        b_interestfrequency.str().unwrap(),
        b_carrydate.str().unwrap(),
        b_maturitydate.str().unwrap(),
        b_referyield.f64().unwrap(),
        b_issueprice.f64().unwrap(),
        b_curpar.iter().copied(),
        amortization.iter(),
    );

    for (
        idx,
        (
            windcode,
            name,
            par,
            coupon,
            interest_type,
            coupon_rate,
            spread,
            interest_freq,
            carry_date,
            maturity_date,
            refer_yield,
            issue_price,
            cur_par,
            amortization,
        ),
    ) in iter.enumerate()
    {
        let windcode = windcode
            .map(Cow::Borrowed)
            .ok_or_else(|| PyValueError::new_err("s_info_windcode is required"))?;
        let name = name
            .map(Cow::Borrowed)
            .ok_or_else(|| PyValueError::new_err("s_info_name is required"))?;
        let par = par.ok_or_else(|| PyValueError::new_err("b_info_par is required"))?;
        let coupon = coupon.unwrap_or(505001000);

        let carry_date = carry_date
            .map(|d| parse_date_flexible(d, "carry date"))
            .flatten()
            .unwrap_or_default();
        let maturity_date = maturity_date
            .map(|d| parse_date_flexible(d, "maturity date"))
            .flatten()
            .unwrap_or_default();

        let row = WindSqlRow {
            s_info_windcode: windcode.into_owned().into(),
            s_info_name: name.into_owned().into(),
            b_info_par: par,
            b_info_curpar: cur_par,
            b_info_coupon: coupon,
            b_info_interesttype: interest_type,
            b_info_couponrate: coupon_rate,
            b_info_spread: spread,
            b_info_interestfrequency: interest_freq.map(|s| s.to_string().into()),
            b_info_carrydate: carry_date,
            b_info_maturitydate: maturity_date,
            b_tendrst_referyield: refer_yield,
            b_info_issueprice: issue_price,
        };

        let mut bond: Bond = row
            .try_into()
            .map_err(|e: anyhow::Error| PyValueError::new_err(e.to_string()))?;
        if let Some(json) = amortization.as_deref().filter(|s| !s.trim().is_empty()) {
            let schedule: Vec<Amortization> = tea_bond::export::serde_json::from_str(json)
                .map_err(|e| {
                    PyValueError::new_err(format!("Bond {}: invalid amortization json: {e}", bond.bond_code()))
                })?;
            // 空列表 = 确认是子弹券; 空值(None) = 未知, 读取时自动从 Wind 补全
            bond.amortization = Some(schedule);
            bond.validate_amortization()
                .map_err(|e| PyValueError::new_err(e.to_string()))?;
        }
        // 最后一行 flush_all=true
        bond.save_disk(idx + 1 == height)
            .map_err(|e: anyhow::Error| PyValueError::new_err(e.to_string()))?;
    }

    Ok(())
}
