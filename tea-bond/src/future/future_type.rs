use anyhow::bail;
use chrono::{Datelike, NaiveDate};
use std::str::FromStr;

#[derive(Debug, Copy, Clone)]
pub enum FutureType {
    TS, // 2年期国债期货
    TF, // 5年期国债期货
    T,  // 10年期国债期货
    TL, // 30年期国债期货
}

impl FromStr for FutureType {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "T" => Ok(FutureType::T),
            "TF" => Ok(FutureType::TF),
            "TS" => Ok(FutureType::TS),
            "TL" => Ok(FutureType::TL),
            _ => bail!("Invalid future type: {}", s),
        }
    }
}

/// 合约到期月份首日的剩余期限(年) = 实际天数 / 365
///
/// 与中金所可交割券名单一致; 按"整年 + 月/12 + 日/365"计算在边界上会判错
/// (TF1806 的 160020.IB: 按月为 5.25 年, 实际天数为 5.2548 年, 不在名单中)。
#[inline]
fn remain_year(delivery_date: NaiveDate, maturity_date: NaiveDate) -> f64 {
    let month_first = delivery_date.with_day(1).unwrap();
    (maturity_date - month_first).num_days() as f64 / 365.0
}

impl FutureType {
    #[inline]
    pub(crate) const fn prefix(&self) -> &'static str {
        match self {
            FutureType::TS => "TS",
            FutureType::TF => "TF",
            FutureType::T => "T",
            FutureType::TL => "TL",
        }
    }

    #[inline]
    pub(crate) const fn listing_start_date(&self) -> NaiveDate {
        match self {
            // 2年
            FutureType::TS => NaiveDate::from_ymd_opt(2018, 8, 17).unwrap(),
            // 5年
            FutureType::TF => NaiveDate::from_ymd_opt(2013, 9, 6).unwrap(),
            // 10年
            FutureType::T => NaiveDate::from_ymd_opt(2015, 3, 20).unwrap(),
            // 30年
            FutureType::TL => NaiveDate::from_ymd_opt(2023, 4, 21).unwrap(),
        }
    }

    #[inline]
    pub(crate) const fn first_contracts(&self) -> [&'static str; 3] {
        match self {
            // 2年期首批：2018/12、2019/3、2019/6
            FutureType::TS => ["TS1812", "TS1903", "TS1906"],
            // 5年期首批：2013/12、2014/3、2014/6
            FutureType::TF => ["TF1312", "TF1403", "TF1406"],
            // 10年期首批：2015/9、2015/12、2016/3
            FutureType::T => ["T1509", "T1512", "T1603"],
            // 30年期首批：2023/6、2023/9、2023/12
            FutureType::TL => ["TL2306", "TL2309", "TL2312"],
        }
    }

    /// 可交割券的期限条件(发行期限、合约到期月份首日剩余期限), `yymm` 为合约到期年月(如 1809)
    ///
    /// 历史规则由中金所可交割券名单反推(见 doc/decisions.md):
    /// - TF1312–TF1509: 剩余期限 4–7 年, 不限发行期限
    /// - TF1512–TF1809: 剩余期限 4–5.25 年, 不限发行期限
    /// - T1509–T1809: 剩余期限 6.5–10.25 年, 不限发行期限
    pub(crate) fn term_eligible(
        &self,
        yymm: u32,
        delivery_date: NaiveDate,
        carry_date: NaiveDate,
        maturity_date: NaiveDate,
    ) -> bool {
        let issue_year = maturity_date.year() - carry_date.year();
        let remain_year = remain_year(delivery_date, maturity_date);
        match self {
            // 2年期国债期货
            // 发行期限不高于5年，合约到期月份首日剩余期限为1.5-2.25年的记账式附息国债
            FutureType::TS => issue_year <= 5 && (1.5..=2.25).contains(&remain_year),
            // 5年期国债期货
            FutureType::TF if yymm <= 1509 => (4.0..=7.0).contains(&remain_year),
            FutureType::TF if yymm <= 1809 => (4.0..=5.25).contains(&remain_year),
            // 发行期限不高于7年、合约到期月份首日剩余期限为4-5.25年的记账式附息国债
            FutureType::TF => issue_year <= 7 && (4.0..=5.25).contains(&remain_year),
            // 10年期国债期货
            FutureType::T if yymm <= 1809 => (6.5..=10.25).contains(&remain_year),
            // 发行期限不高于10年、合约到期月份首日剩余期限不低于6.5年的记账式附息国债
            FutureType::T => issue_year <= 10 && remain_year >= 6.5,
            // 30年期国债期货
            // 发行期限不高于30年，合约到期月份首日剩余期限不低于25年的记账式附息国债
            FutureType::TL => issue_year <= 30 && remain_year >= 25.0,
        }
    }
}
