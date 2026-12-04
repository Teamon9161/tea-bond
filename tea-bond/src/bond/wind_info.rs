//! Wind transport-independent field mapping, also used by WindPy.
use super::{Amortization, Bond, BondDayCount, CouponType, InterestType, Market};
use crate::SmallStr;
use anyhow::{Result, anyhow, bail};
use std::str::FromStr;
use std::sync::OnceLock;

pub const WIND_FIELDS: &str = "sec_name,carrydate,maturitydate,interesttype,couponrate,actualbenchmark,coupon,interestfrequency,latestpar,issue_issueprice,prepaymethod";
pub const WSS_CHUNK: usize = 1000;

pub fn has_prepayment_clause(fields: &serde_json::Map<String, serde_json::Value>) -> bool {
    fields
        .get("prepaymethod")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.trim().is_empty())
}

fn get_coupon_type(typ: &str) -> Result<CouponType> {
    match typ {
        "附息" => Ok(CouponType::CouponBear),
        "到期一次还本付息" => Ok(CouponType::OneTime),
        "贴现" => Ok(CouponType::ZeroCoupon),
        typ => bail!("Cannot infer coupon type from Wind: {}", typ),
    }
}

fn get_interest_type(typ: &str) -> Result<InterestType> {
    match typ {
        "固定利率" => Ok(InterestType::Fixed),
        "浮动利率" => Ok(InterestType::Floating),
        "累进利率" => Ok(InterestType::Progressive),
        "零息" => Ok(InterestType::Zero),
        typ => bail!("Cannot infer interest type from Wind: {}", typ),
    }
}

#[inline]
fn round(f: f64, precision: i32) -> f64 {
    let factor = 10f64.powi(precision);
    (f * factor).round() / factor
}

fn number(v: &serde_json::Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

pub fn parse_bond(fields: &serde_json::Map<String, serde_json::Value>, code: &str) -> Result<Bond> {
    // Wind 对查不到的代码不报错，整行返回空值
    let get = |field: &str| fields.get(field).filter(|v| !v.is_null());
    let field = |name: &'static str| {
        get(name).ok_or_else(|| anyhow!("Wind returns no {} for bond {}", name, code))
    };

    let cp_type = get_coupon_type(field("coupon")?.as_str().unwrap_or_default())?;
    // Wind 把贴现债的利率类型也标成"固定利率"，与 china_money / wind_sql 的口径对齐成零息
    let interest_type = if let CouponType::ZeroCoupon = cp_type {
        InterestType::Zero
    } else {
        get_interest_type(field("interesttype")?.as_str().unwrap_or_default())?
    };
    let (base_rate, rate_spread) = if let InterestType::Floating = interest_type {
        bail!("Get base rate & rate spread for floating bond from Wind is not implemented yet");
    } else {
        (None, None)
    };
    let inst_freq = match cp_type {
        CouponType::CouponBear => number(field("interestfrequency")?)
            .ok_or_else(|| anyhow!("Invalid interest frequency for bond {}", code))?
            as i32,
        CouponType::OneTime => 1,
        CouponType::ZeroCoupon => 0,
    };
    let day_count = get("actualbenchmark")
        .and_then(|v| v.as_str())
        .map(|s| {
            BondDayCount::from_str(s).unwrap_or_else(|_| {
                eprintln!("Unknown day count {s} for bond {code}, use default");
                BondDayCount::default()
            })
        })
        .unwrap_or_default();
    let market = code
        .split_once('.')
        .and_then(|(_, m)| m.parse::<Market>().ok())
        .unwrap_or_default();

    Ok(Bond {
        bond_code: SmallStr::new(code),
        mkt: market,
        abbr: field("sec_name")?.as_str().unwrap_or_default().into(),
        par_value: get("latestpar").and_then(number).unwrap_or(100.),
        cp_type,
        interest_type,
        // Wind 的票面利率是百分数
        cp_rate: round(
            number(field("couponrate")?)
                .ok_or_else(|| anyhow!("Invalid coupon rate for bond {}", code))?
                * 0.01,
            8,
        ),
        base_rate,
        rate_spread,
        inst_freq,
        carry_date: field("carrydate")?
            .as_str()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| anyhow!("Invalid carry date for bond {}", code))?,
        maturity_date: field("maturitydate")?
            .as_str()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| anyhow!("Invalid maturity date for bond {}", code))?,
        day_count,
        issue_price: get("issue_issueprice").and_then(number),
        // 有提前还本条款的先留空(未知)，由 wind_download_batch 再查 wset 补上
        amortization: (!has_prepayment_clause(fields)).then(Vec::new),
    })
}

/// Apply only a complete, valid plan; a single maturity repayment remains a bullet.
pub fn set_amortization(bond: &mut Bond, mut schedule: Vec<Amortization>) -> Result<()> {
    normalize_amortization(&mut schedule, Some(bond.maturity_date))?;
    let mut candidate = bond.clone();
    candidate.amortization = Some(schedule);
    candidate.validate_amortization()?;
    bond.amortization = candidate.amortization;
    Ok(())
}

pub fn normalize_amortization(
    schedule: &mut Vec<Amortization>,
    maturity: Option<chrono::NaiveDate>,
) -> Result<()> {
    schedule.retain(|a| a.principal != 0.);
    if schedule.len() == 1 && Some(schedule[0].date) == maturity {
        anyhow::ensure!(
            (schedule[0].principal - super::AMORTIZATION_TOTAL).abs() < 1e-6,
            "Wind maturity repayment must sum to 100, got {}",
            schedule[0].principal
        );
        schedule.clear();
    }
    Ok(())
}

/// Optional host transport (WindPy in Python). Native Rust consumers need not install one.
pub trait WindFallback: Send + Sync {
    fn preferred(&self) -> bool {
        false
    }
    fn download(&self, codes: &[&str]) -> Result<Vec<Result<Bond>>>;
    fn amortization(&self, codes: &[String]) -> Result<Vec<Option<Vec<Amortization>>>>;
}
static FALLBACK: OnceLock<Box<dyn WindFallback>> = OnceLock::new();
pub fn register_fallback(fallback: Box<dyn WindFallback>) {
    let _ = FALLBACK.set(fallback);
}
#[cfg(feature = "download")]
pub(crate) fn fallback() -> Option<&'static dyn WindFallback> {
    FALLBACK.get().map(Box::as_ref)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fields() -> serde_json::Map<String, serde_json::Value> {
        json!({"sec_name": "测试债", "carrydate": "2024-06-15", "maturitydate": "2030-06-15",
            "interesttype": "固定利率", "couponrate": 2.3456789, "actualbenchmark": "A/365F",
            "coupon": "附息", "interestfrequency": 2, "latestpar": 40., "issue_issueprice": 99.8,
            "prepaymethod": null})
        .as_object()
        .unwrap()
        .clone()
    }

    #[test]
    fn shared_wind_mapping_keeps_legacy_numeric_operations() {
        let mut f = fields();
        let b = parse_bond(&f, "TEST.IB").unwrap();
        assert_eq!(b.abbr, "测试债");
        assert_eq!(b.cp_rate.to_bits(), round(2.3456789 * 0.01, 8).to_bits());
        assert_eq!(b.par_value, 40.);
        assert_eq!(b.inst_freq, 2);
        assert_eq!(b.day_count, BondDayCount::Act365F);
        assert_eq!(b.issue_price, Some(99.8));
        assert_eq!(b.amortization, Some(vec![]));
        f.insert("prepaymethod".into(), json!("减面额"));
        assert!(parse_bond(&f, "TEST.IB").unwrap().amortization.is_none());
        f.insert("couponrate".into(), json!("2.3456789"));
        assert_eq!(
            parse_bond(&f, "TEST.IB").unwrap().cp_rate.to_bits(),
            b.cp_rate.to_bits()
        );
        f.insert("coupon".into(), json!("贴现"));
        let b = parse_bond(&f, "TEST.SH").unwrap();
        assert_eq!(b.interest_type, InterestType::Zero);
        assert_eq!(b.inst_freq, 0);
        f.insert("coupon".into(), json!("到期一次还本付息"));
        assert_eq!(parse_bond(&f, "TEST.IB").unwrap().inst_freq, 1);
        f.insert("interesttype".into(), json!("浮动利率"));
        assert!(parse_bond(&f, "TEST.IB").is_err());
        f.remove("carrydate");
        assert!(parse_bond(&f, "TEST.IB").is_err());
    }

    #[test]
    fn shared_plan_validation_is_atomic_and_preserves_unknown() {
        let mut f = fields();
        f.insert("prepaymethod".into(), json!("减面额"));
        let mut b = parse_bond(&f, "TEST.IB").unwrap();
        let at = |date: &str, p| Amortization::new(date.parse().unwrap(), p);
        assert!(set_amortization(&mut b, vec![at("2030-06-15", 40.)]).is_err());
        assert!(b.amortization.is_none());
        set_amortization(&mut b, vec![at("2030-06-15", 100.)]).unwrap();
        assert_eq!(b.amortization, Some(vec![]));
        set_amortization(&mut b, vec![at("2028-06-15", 50.), at("2030-06-15", 50.)]).unwrap();
        assert!(b.is_amortizing());
        let before = b.amortization.clone();
        assert!(set_amortization(&mut b, vec![at("2023-06-15", 100.)]).is_err());
        assert_eq!(b.amortization, before);
    }
}
