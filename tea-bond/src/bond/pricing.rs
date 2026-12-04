//! 估值：应计利息、全价 / 净价、收益率与久期（口径对齐中债估值）
//!
//! 所有定价指标先把估值日剩余的现金流归为一种折现方式 [`Discount`]，再由它统一给出
//! 价格、收益率和久期，保证三者用同一个时间口径、久期等于 `-dP/dy / P`：
//! - [`Discount::Single`]：只剩一笔现金流——处于最后付息周期的附息券、贴现券、利随本清券；
//! - [`Discount::Periodic`]：多笔现金流按付息周期复利。

use super::cash_flow::PricingFlows;
use super::{Bond, CouponType, Market};
use crate::day_counter::{ACTUAL, DayCountRule};
use crate::utils::bisection_find_ytm;
use anyhow::{Result, anyhow};
use chrono::{Datelike, NaiveDate};
use tea_calendar::{Calendar, china::IB};

/// 估值日剩余现金流的折现方式
#[derive(Debug, Clone)]
pub(crate) enum Discount {
    /// 只剩一笔现金流 `amount`，距实际兑付日 `years` 年（见 [`Bond::payment_years`]）。
    /// 单利 `amount / (1 + y·t)`；待偿期一年以上的贴现券、利随本清券按年复利 `amount / (1 + y)^t`。
    Single {
        amount: f64,
        years: f64,
        compound: bool,
    },
    /// 多笔现金流按付息周期复利 `CF_i / (1 + y/f)^(w+i)`，w = 距下一付息日天数 / 当期天数（均不计 2 月 29 日）
    Periodic {
        flows: PricingFlows,
        freq: f64,
        w: f64,
    },
}

impl Discount {
    /// 全价
    pub fn price(&self, ytm: f64) -> f64 {
        match self {
            Self::Single {
                amount,
                years,
                compound: false,
            } => amount / (1. + ytm * years),
            Self::Single {
                amount,
                years,
                compound: true,
            } => amount / (1. + ytm).powf(*years),
            Self::Periodic { flows, freq, w } => flows.pv_compound(ytm, *freq, *w),
        }
    }

    /// 由全价反算收益率；已到兑付日（t = 0）时没有收益率，返回 NaN
    pub fn ytm(&self, dirty_price: f64) -> f64 {
        match self {
            Self::Single { years, .. } if *years <= 0. => f64::NAN,
            Self::Single {
                amount,
                years,
                compound: false,
            } => (amount - dirty_price) / dirty_price / years,
            Self::Single {
                amount,
                years,
                compound: true,
            } => (amount / dirty_price).powf(1. / years) - 1.,
            Self::Periodic { .. } => {
                bisection_find_ytm(|y| self.price(y) - dirty_price, 1e-4, 0.3, Some(12))
            }
        }
    }

    /// 麦考利久期（年）
    pub fn macaulay_duration(&self, ytm: f64) -> f64 {
        match self {
            Self::Single { years, .. } => *years,
            Self::Periodic { flows, freq, w } => flows.macaulay_duration(ytm, *freq, *w),
        }
    }

    /// 修正久期 `-dP/dy / P`
    pub fn modified_duration(&self, ytm: f64) -> f64 {
        match self {
            Self::Single {
                years,
                compound: false,
                ..
            } => years / (1. + ytm * years),
            Self::Single {
                years,
                compound: true,
                ..
            } => years / (1. + ytm),
            Self::Periodic { freq, .. } => self.macaulay_duration(ytm) / (1. + ytm / freq),
        }
    }
}

/// `[from, to)` 之间（算头不算尾）2 月 29 日的个数
fn leap_days_between(from: NaiveDate, to: NaiveDate) -> i64 {
    (from.year()..=to.year())
        .filter(|&y| y % 4 == 0 && (y % 100 != 0 || y % 400 == 0))
        .filter(|&y| {
            let feb29 = NaiveDate::from_ymd_opt(y, 2, 29).unwrap();
            from <= feb29 && feb29 < to
        })
        .count() as i64
}

/// `[from, to)` 的实际天数，不计 2 月 29 日（中债：附息券末期折现时间、多期 w、银行间应计利息）
pub(super) fn days_excluding_leap(from: NaiveDate, to: NaiveDate) -> i64 {
    ACTUAL.count_days(from, to) - leap_days_between(from, to)
}

impl Bond {
    /// 估值日到名义兑付日 `nominal` 对应实际兑付日的年数（中债口径）
    ///
    /// 兑付日按**银行间日历**顺延（调休上班的周末算工作日），所有市场统一；天数算头不算尾。
    /// - 贴现券：实际天数 / 估值日所在计息年度（起息日周年）的实际天数；
    /// - 附息券末期、利随本清券：实际天数扣除其中的 2 月 29 日后除以 365。
    ///
    /// 两种口径都是中债 2024–2026 年估值实测的结果（见 `doc/valuation.md`），已到兑付日返回 0。
    pub(crate) fn payment_years(&self, date: NaiveDate, nominal: NaiveDate) -> f64 {
        let payment = IB.find_workday(nominal, 0);
        if payment <= date {
            return 0.;
        }
        if self.cp_type == CouponType::ZeroCoupon {
            let (pre, next) = self.carry_year(date);
            ACTUAL.count_days(date, payment) as f64 / ACTUAL.count_days(pre, next) as f64
        } else {
            days_excluding_leap(date, payment) as f64 / 365.
        }
    }

    /// 估值日剩余现金流的折现方式
    ///
    /// `cp_dates` / `remain_cp_num` 只对附息券有用，已算好时传入可避免重复计算。
    pub(crate) fn discount(
        &self,
        date: NaiveDate,
        cp_dates: Option<(NaiveDate, NaiveDate)>,
        remain_cp_num: Option<i32>,
    ) -> Result<Discount> {
        if self.cp_type != CouponType::CouponBear {
            // 贴现券、利随本清券：到期一笔支付本金（加全部利息）
            let interest = if self.is_one_time() {
                self.cp_rate * self.par_value * self.interest_years(self.maturity_date)?
            } else {
                0.
            };
            let years = self.payment_years(date, self.maturity_date);
            return Ok(Discount::Single {
                amount: self.par_value + interest,
                years,
                compound: years > 1.,
            });
        }
        let sch = self.pricing_schedule(date, cp_dates, remain_cp_num)?;
        if sch.flows.len() > 1 {
            // 与银行间应计利息同口径：天数都不计 2 月 29 日
            let remain_days = days_excluding_leap(date, sch.next_cp_date) as f64;
            let period_days = days_excluding_leap(sch.pre_cp_date, sch.next_cp_date) as f64;
            return Ok(Discount::Periodic {
                w: remain_days / period_days,
                freq: self.inst_freq as f64,
                flows: sch.flows,
            });
        }
        // 最后付息周期：分期还本券提前还清时按最后一笔现金流的日期，而不是合同到期日
        let nominal = match &sch.flows {
            PricingFlows::Bullet { .. } => self.maturity_date,
            PricingFlows::Amortizing(flows) => flows[0].date,
        };
        Ok(Discount::Single {
            amount: sch.flows.first_amount(),
            years: self.payment_years(date, nominal),
            compound: false,
        })
    }

    /// 计算应计利息（每 100 元原始面值）
    ///
    /// - 贴现券：(面值 − 发行价) × 起息日至今天数 / 起息日至到期日天数；
    /// - 利随本清券：票面利率 × 面值 × 起息日至今的计息年数（按计息基准，Act/Act 为整年数 K + t/TY）；
    /// - 附息券：银行间算头不算尾，按当期实际天数分配；交易所算头又算尾，除以 365。
    pub fn calc_accrued_interest(
        &self,
        calculating_date: NaiveDate,
        cp_dates: Option<(NaiveDate, NaiveDate)>, // 前后付息日，如果已经计算完成可以直接传入避免重复计算
    ) -> Result<f64> {
        match self.cp_type {
            CouponType::ZeroCoupon => {
                let issue_price = self.issue_price.ok_or_else(|| {
                    anyhow!(
                        "Zero coupon bond {} has no issue price, re-download its info to get accrued interest",
                        self.bond_code()
                    )
                })?;
                Ok((self.par_value - issue_price)
                    * ACTUAL.count_days(self.carry_date, calculating_date) as f64
                    / ACTUAL.count_days(self.carry_date, self.maturity_date) as f64)
            }
            CouponType::OneTime => {
                Ok(self.cp_rate * self.par_value * self.interest_years(calculating_date)?)
            }
            CouponType::CouponBear => {
                let (pre_cp_date, next_cp_date) = match cp_dates {
                    Some(cp_dates) => cp_dates,
                    None => self.get_nearest_cp_date(calculating_date)?,
                };
                // 当期期初剩余本金, 子弹券即 par_value
                let principal = self.period_principal(pre_cp_date, next_cp_date)?;
                match self.mkt {
                    Market::IB => {
                        // C/f · t/TS，t 与 TS 都不计 2 月 29 日
                        let accrued_days = days_excluding_leap(pre_cp_date, calculating_date);
                        let coupon = self.cp_rate * principal / self.inst_freq as f64;
                        let period_days = days_excluding_leap(pre_cp_date, next_cp_date);
                        Ok(coupon * accrued_days as f64 / period_days as f64)
                    }
                    Market::SH | Market::SSE | Market::SZE | Market::SZ => {
                        let accrued_days = 1 + ACTUAL.count_days(pre_cp_date, calculating_date);
                        Ok(self.cp_rate * principal * accrued_days as f64 / 365.0)
                    }
                }
            }
        }
    }

    /// 通过ytm计算债券全价(每 100 元原始面值)
    pub fn calc_dirty_price_with_ytm(
        &self,
        ytm: f64,
        date: NaiveDate,
        cp_dates: Option<(NaiveDate, NaiveDate)>,
        remain_cp_num: Option<i32>,
    ) -> Result<f64> {
        let ytm = self.check_ytm(ytm);
        Ok(self.discount(date, cp_dates, remain_cp_num)?.price(ytm))
    }

    /// 通过ytm计算债券净价(每 100 元原始面值)
    pub fn calc_clean_price_with_ytm(
        &self,
        ytm: f64,
        date: NaiveDate,
        cp_dates: Option<(NaiveDate, NaiveDate)>,
        remain_cp_num: Option<i32>,
    ) -> Result<f64> {
        let cp_dates = cp_dates.or_else(|| self.get_nearest_cp_date(date).ok());
        let remain_cp_num = remain_cp_num.or_else(|| self.remain_cp_num(date, None).ok());
        let dirty_price = self.calc_dirty_price_with_ytm(ytm, date, cp_dates, remain_cp_num)?;
        let accrued_interest = self.calc_accrued_interest(date, cp_dates)?;
        Ok(dirty_price - accrued_interest)
    }

    /// 通过债券全价(每 100 元原始面值)计算ytm
    pub fn calc_ytm_with_price(
        &self,
        dirty_price: f64,
        date: NaiveDate,
        cp_dates: Option<(NaiveDate, NaiveDate)>,
        remain_cp_num: Option<i32>,
    ) -> Result<f64> {
        Ok(self
            .discount(date, cp_dates, remain_cp_num)?
            .ytm(dirty_price))
    }

    /// 麦考利久期
    pub fn calc_macaulay_duration(
        &self,
        ytm: f64,
        date: NaiveDate,
        cp_dates: Option<(NaiveDate, NaiveDate)>,
        remain_cp_num: Option<i32>,
    ) -> Result<f64> {
        let ytm = self.check_ytm(ytm);
        Ok(self
            .discount(date, cp_dates, remain_cp_num)?
            .macaulay_duration(ytm))
    }

    /// 修正久期
    pub fn calc_duration(
        &self,
        ytm: f64,
        date: NaiveDate,
        cp_dates: Option<(NaiveDate, NaiveDate)>,
        remain_cp_num: Option<i32>,
    ) -> Result<f64> {
        let ytm = self.check_ytm(ytm);
        Ok(self
            .discount(date, cp_dates, remain_cp_num)?
            .modified_duration(ytm))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn cnbd_multi_period_fraction_skips_leap_day() {
        // 140217.IB, annual, period 2023-07-04 .. 2024-07-04 contains 2024-02-29:
        // CNBD 2024-02-01 matches w = 153/365, not 154/366 (that misses by 0.0045).
        let bond = Bond {
            cp_rate: 0.0524,
            carry_date: d(2014, 7, 4),
            maturity_date: d(2029, 7, 4),
            amortization: Some(vec![]),
            ..Default::default()
        };
        let date = d(2024, 2, 1);
        let dirty = bond
            .calc_dirty_price_with_ytm(0.0244, date, None, None)
            .unwrap();
        assert!((dirty - 117.0817).abs() < 0.00005, "{dirty}");
        let clean = bond
            .calc_clean_price_with_ytm(0.0244, date, None, None)
            .unwrap();
        assert!((clean - 114.0382).abs() <= 0.0001, "{clean}");
    }

    #[test]
    fn payment_years_skip_leap_day_and_follow_ib_calendar() {
        let bond = Bond::default();
        // 跨 2024-02-29：扣掉闰日
        assert_eq!(bond.payment_years(d(2024, 2, 1), d(2024, 3, 1)), 28. / 365.);
        assert_eq!(bond.payment_years(d(2024, 2, 29), d(2024, 3, 1)), 0.);
        assert_eq!(
            bond.payment_years(d(2024, 2, 28), d(2024, 2, 29)),
            1. / 365.
        );
        assert_eq!(bond.payment_years(d(2023, 3, 1), d(2024, 3, 1)), 1.);
        // 2024-04-07（周日）是银行间调休工作日，不顺延到周一
        assert_eq!(bond.payment_years(d(2024, 4, 1), d(2024, 4, 4)), 6. / 365.);
        // 普通周末顺延到周一；已过兑付日为 0
        assert_eq!(
            bond.payment_years(d(2025, 6, 20), d(2025, 6, 22)),
            3. / 365.
        );
        assert_eq!(bond.payment_years(d(2025, 6, 23), d(2025, 6, 22)), 0.);
    }

    #[test]
    fn leap_days_count_half_open_interval() {
        assert_eq!(leap_days_between(d(2023, 1, 1), d(2028, 3, 1)), 2);
        assert_eq!(leap_days_between(d(2024, 2, 29), d(2028, 2, 29)), 1);
        assert_eq!(leap_days_between(d(2024, 2, 28), d(2024, 2, 29)), 0);
    }
}
