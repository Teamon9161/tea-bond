mod bond_ytm;
mod cached_bond;
mod cash_flow;
#[cfg(feature = "download")]
mod download;
mod enums;
mod resolve;
mod impl_convert;
mod impl_traits;
mod io;
#[doc(hidden)]
pub mod wind_info;

pub use bond_ytm::BondYtm;
pub use cached_bond::CachedBond;
pub use cash_flow::{AMORTIZATION_TOTAL, Amortization, CashFlow};
pub use enums::{BondDayCount, CouponType, InterestType, Market};
pub use io::{WindSqlRow, free_bond_map};

use crate::SmallStr;
use crate::day_counter::{ACTUAL, DayCountRule};
use anyhow::{Result, bail, ensure};
use cash_flow::{PricingSchedule, year_frac};
use chrono::{Datelike, Months, NaiveDate};
use impl_traits::{deserialize_date, serialize_date};
use serde::{Deserialize, Serialize};
use tea_calendar::{Calendar, china::SSE};

#[cfg(test)]
mod last_period_tests;
#[cfg(test)]
mod duration_tests;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Bond {
    #[serde(default)]
    pub bond_code: SmallStr, // 债券代码
    #[serde(default)]
    pub mkt: Market, // 市场
    #[serde(default)]
    pub abbr: SmallStr, // 债券简称
    #[serde(default = "default_par_value")]
    pub par_value: f64, // 债券面值
    #[serde(default)]
    pub cp_type: CouponType, // 息票品种
    #[serde(default)]
    pub interest_type: InterestType, // 息票利率类型
    #[serde(default = "default_cp_rate", alias = "cp_rate_1st")]
    pub cp_rate: f64, // 票面利率, 浮动付息债券仅表示发行时票面利率
    #[serde(default)]
    pub base_rate: Option<f64>, // 基准利率, 浮动付息债券适用
    #[serde(default)]
    pub rate_spread: Option<f64>, // 固定利差, 浮动付息债券适用
    #[serde(default = "default_inst_freq")]
    pub inst_freq: i32, // 年付息次数
    #[serde(
        default,
        deserialize_with = "deserialize_date",
        serialize_with = "serialize_date"
    )]
    pub carry_date: NaiveDate, // 起息日
    #[serde(
        default,
        deserialize_with = "deserialize_date",
        serialize_with = "serialize_date"
    )]
    pub maturity_date: NaiveDate, // 到期日
    #[serde(default)]
    pub day_count: BondDayCount, // 计息基准, 如A/365F
    #[serde(default)]
    pub issue_price: Option<f64>, // 发行价
    /// 还本计划(分期还本券), `None` 为子弹券
    ///
    /// `principal` 为每 100 元原始面值偿还的本金, 计划需完整(含已偿还部分), 合计 100。
    /// 有还本计划时剩余本金由计划推出, `par_value` 不参与定价。
    #[serde(default)]
    pub amortization: Option<Vec<Amortization>>,
}

const fn default_par_value() -> f64 {
    100.0
}

const fn default_inst_freq() -> i32 {
    1
}

const fn default_cp_rate() -> f64 {
    0.03
}

impl Bond {
    pub(crate) fn check_ytm(&self, ytm: f64) -> f64 {
        if ytm > 1.0 {
            if !self.code().is_empty() {
                eprintln!(
                    "Warning: Bond: {}, YTM: {} exceeds 100%, dividing by 100 by default.",
                    self.bond_code(),
                    ytm
                );
                ytm * 0.01
            } else {
                ytm
            }
        } else {
            ytm
        }
    }

    #[inline]
    /// 债券代码，不包含交易所后缀
    pub fn code(&self) -> &str {
        if let Some(code) = self.bond_code.split_once('.') {
            code.0
        } else {
            &self.bond_code
        }
    }

    #[inline]
    /// 债券代码，包含交易所后缀
    pub fn bond_code(&self) -> &str {
        &self.bond_code
    }

    #[inline]
    /// 是否为零息债券(贴现)
    pub fn is_zero_coupon(&self) -> bool {
        self.cp_type == CouponType::ZeroCoupon
    }

    #[inline]
    /// 是否为到期一次还本付息债券
    pub fn is_one_time(&self) -> bool {
        self.cp_type == CouponType::OneTime
    }

    #[inline]
    /// 剩余期限(年), 按最终到期日计; 分期还本券的加权平均剩余期限见 [`Bond::wal`]
    pub fn remain_year(&self, date: NaiveDate) -> f64 {
        year_frac(date, self.maturity_date)
    }

    #[inline]
    pub fn issue_year(&self) -> i32 {
        self.maturity_date.year() - self.carry_date.year()
    }

    #[inline]
    /// 获取区间付息（单个付息周期的利息金额）
    ///
    /// 区间付息 = 票面利率 * 面值 / 年付息次数
    ///
    /// 只适用于子弹券(期货可交割券、PnL 均按此口径); 分期还本券各期利息不同, 用 [`Bond::cash_flows`]。
    pub fn get_coupon(&self) -> f64 {
        self.cp_rate * self.par_value / self.inst_freq as f64
    }

    /// 获得付息间隔
    #[inline]
    pub fn get_cp_offset(&self) -> Result<Months> {
        match self.inst_freq {
            0 => Ok(Months::new(0)),
            1 => Ok(Months::new(12)),
            2 => Ok(Months::new(6)),
            4 => Ok(Months::new(3)),
            _ => bail!("Invalid inst_freq: {}", self.inst_freq),
        }
    }

    /// 付息周期的月数（年付 12、半年付 6、季付 3；不付息为 0）
    #[inline]
    fn cp_months(&self) -> Result<u32> {
        Ok(self.get_cp_offset()?.as_u32())
    }

    /// 起息日之后第 `k` 个付息日 = 起息日 + k 个付息周期
    ///
    /// 必须从起息日一次性加 `k × 周期` 个月，不能在上一个付息日上逐期累加：
    /// chrono 加月份遇到小月会截到月底（05-31 + 6 个月 = 11-30），逐期累加时截断会一直带下去
    /// （11-30 + 6 个月 = 05-30），月末起息的券付息日就整体漂移了一天，和中债对不上。
    #[inline]
    fn nth_cp_date(&self, k: u32, months: u32) -> NaiveDate {
        self.carry_date + Months::new(k * months)
    }

    /// 付息日 `cp_date` 在付息日序列中的序号（起息日为 0）
    #[inline]
    fn cp_index(&self, cp_date: NaiveDate, months: u32) -> u32 {
        let month_diff = (cp_date.year() - self.carry_date.year()) * 12 + cp_date.month() as i32
            - self.carry_date.month() as i32;
        (month_diff.max(0) as u32) / months
    }

    /// 从付息日 `from` 开始（含 `from`）依次给出之后的付息日
    pub(crate) fn cp_dates_from(&self, from: NaiveDate) -> Result<impl Iterator<Item = NaiveDate> + '_> {
        let months = self.cp_months()?;
        ensure!(months > 0, "Bond {} has no coupon schedule", self.bond_code());
        let k0 = self.cp_index(from, months);
        Ok(std::iter::once(from).chain((k0 + 1..).map(move |k| self.nth_cp_date(k, months))))
    }

    /// 最后一个计息年度的天数
    pub fn get_last_cp_year_days(&self) -> Result<i64> {
        let months = self.cp_months()?;
        ensure!(months > 0, "Bond {} has no coupon schedule", self.bond_code());
        // 从到期日一次性往前减 k 个周期（同样避免月末日期逐期截断漂移）
        let before_maturity = |k: u32| self.maturity_date - Months::new(k * months);
        let mut k = 1;
        let mut cp_date = before_maturity(k);
        while cp_date.year() == self.maturity_date.year() {
            k += 1;
            cp_date = before_maturity(k);
        }
        let mut day_counts = ACTUAL.count_days(cp_date, self.maturity_date);
        while day_counts < 360 {
            // 小于360天说明是一年多次付息的情况,排除该付息日继续向前找
            k += 1;
            cp_date = before_maturity(k);
            day_counts = ACTUAL.count_days(cp_date, self.maturity_date);
        }
        ensure!(
            day_counts < 380,
            "Last coupon year days is too long: {}",
            day_counts
        );
        Ok(day_counts)
    }

    #[inline]
    /// 确保日期在有效范围内
    fn ensure_date_valid(&self, date: NaiveDate) -> Result<NaiveDate> {
        if date < self.carry_date {
            eprintln!(
                "Calculating date {} is before the bond {} 's carry date {}, adjust date to carry date",
                date,
                self.code(),
                self.carry_date
            );
            return Ok(self.carry_date);
        } else if date > self.maturity_date {
            eprintln!(
                "Calculating date {} is after the bond {} 's maturity date {}, the result may be incorrect",
                date,
                self.code(),
                self.maturity_date
            );
            return Ok(self.maturity_date);
        }
        Ok(date)
    }

    /// 获取上一付息日和下一付息日
    pub fn get_nearest_cp_date(&self, date: NaiveDate) -> Result<(NaiveDate, NaiveDate)> {
        if self.is_zero_coupon() {
            bail!("Zero Coupon bond does not have coupon dates");
        }
        let date = self.ensure_date_valid(date)?;
        let months = self.cp_months()?;
        if months == 0 {
            bail!("Failed to find nearest coupon date");
        }
        // 按月份差直接估出序号, 再前后微调(付息日从起息日一次性推算, 见 nth_cp_date)
        let mut k = self.cp_index(date, months);
        while k > 0 && self.nth_cp_date(k, months) > date {
            k -= 1;
        }
        while self.nth_cp_date(k + 1, months) <= date {
            k += 1;
        }
        Ok((self.nth_cp_date(k, months), self.nth_cp_date(k + 1, months)))
    }

    /// 剩余的付息次数
    pub fn remain_cp_num(&self, date: NaiveDate, next_cp_date: Option<NaiveDate>) -> Result<i32> {
        if self.is_zero_coupon() {
            return Ok(0);
        } else if self.is_one_time() {
            return Ok(1);
        }
        use tea_calendar::Calendar;
        let next_cp_date =
            next_cp_date.unwrap_or_else(|| self.get_nearest_cp_date(date).unwrap().1);
        let maturity_date = self.mkt.find_workday(self.maturity_date, 0);
        Ok(self
            .cp_dates_from(next_cp_date)?
            .take_while(|&d| d <= maturity_date)
            .count() as i32)
    }

    /// 剩余的付息次数
    pub fn remain_cp_num_until(
        &self,
        date: NaiveDate,
        until_date: NaiveDate,
        next_cp_date: Option<NaiveDate>,
    ) -> Result<i32> {
        if self.is_zero_coupon() {
            return Ok(0);
        }
        let next_cp_date =
            next_cp_date.unwrap_or_else(|| self.get_nearest_cp_date(date).unwrap().1);
        if next_cp_date > until_date {
            // 对于正好相等的情况，由于应计利息会被重置为0，因此剩余付息次数不应该返回0
            // 否则计算的持有期收益将会不连续
            // 此处与原python代码处理不同，当期货缴款日正好是付息日时，按1处理
            return Ok(0);
        }
        Ok(self
            .cp_dates_from(next_cp_date)?
            .take_while(|&d| d <= until_date)
            .count() as i32)
    }

    /// 获得剩余的付息日期列表
    pub fn remain_cp_dates_until(
        &self,
        date: NaiveDate,
        until_date: NaiveDate,
        next_cp_date: Option<NaiveDate>,
    ) -> Result<Vec<NaiveDate>> {
        if self.is_zero_coupon() {
            return Ok(vec![]);
        }
        let next_cp_date =
            next_cp_date.unwrap_or_else(|| self.get_nearest_cp_date(date).unwrap().1);
        if next_cp_date > until_date {
            return Ok(vec![]);
        }
        Ok(self
            .cp_dates_from(next_cp_date)?
            .take_while(|&d| d <= until_date)
            .collect())
    }
    /// 计算应计利息
    ///
    /// 银行间和交易所的计算规则不同,银行间是算头不算尾,而交易所是算头又算尾
    pub fn calc_accrued_interest(
        &self,
        calculating_date: NaiveDate,
        cp_dates: Option<(NaiveDate, NaiveDate)>, // 前后付息日，如果已经计算完成可以直接传入避免重复计算
    ) -> Result<f64> {
        match self.cp_type {
            CouponType::ZeroCoupon => {
                // 贴现债券
                if let Some(issue_price) = self.issue_price {
                    // TODO: 交易所债券的计算规则有所不同, 可参考Wind计算说明进行实现
                    Ok((self.par_value - issue_price)
                        * ACTUAL.count_days(self.carry_date, calculating_date) as f64
                        / ACTUAL.count_days(self.carry_date, self.maturity_date) as f64)
                } else {
                    // 近似算法
                    let days = ACTUAL.count_days(self.carry_date, calculating_date);
                    Ok(self.cp_rate * self.par_value * days as f64 / 365.)
                }
            }
            CouponType::OneTime => {
                let year = ((calculating_date - self.carry_date).num_days() as f64 / 365.)
                    .floor()
                    .max(0.);
                let ty = ACTUAL
                    .count_days(calculating_date - chrono::Months::new(12), calculating_date)
                    as f64;
                let last_cp_date =
                    (self.maturity_date - chrono::Months::new(12)).max(self.carry_date);
                let t = ACTUAL.count_days(last_cp_date, calculating_date) as f64;
                let c = self.get_coupon();
                Ok(year * c + c / ty * t)
            }
            CouponType::CouponBear => {
                let (pre_cp_date, next_cp_date) = if let Some(cp_dates) = cp_dates {
                    cp_dates
                } else {
                    self.get_nearest_cp_date(calculating_date)?
                };
                // 当期期初剩余本金, 子弹券即 par_value
                let principal = self.period_principal(pre_cp_date, next_cp_date)?;
                match self.mkt {
                    Market::IB => {
                        // 银行间是算头不算尾，计算实际天数（自然日）
                        let inst_accrued_days = ACTUAL.count_days(pre_cp_date, calculating_date);
                        let coupon = self.cp_rate * principal / self.inst_freq as f64;
                        // 当前付息周期实际天数
                        let present_cp_period_days = ACTUAL.count_days(pre_cp_date, next_cp_date);
                        Ok(coupon * inst_accrued_days as f64 / present_cp_period_days as f64)
                    }
                    Market::SH | Market::SSE | Market::SZE | Market::SZ => {
                        // 交易所是算头又算尾
                        let inst_accrued_days =
                            1 + ACTUAL.count_days(pre_cp_date, calculating_date);
                        Ok(self.cp_rate * principal * inst_accrued_days as f64 / 365.0)
                    }
                }
            }
        }
    }

    /// 末期单利的实际剩余年数。中国债券兑付日暂统一按 SSE 日历顺延，使用 Actual/365。
    /// SSE 与固定 365 是已验证样本采用的支付 / 折现约定，不是中债所有券的通用规则。
    /// 中债 2026-06 版方法正文第 2–3 页规定分母为当前计息年度实际天数 TY；
    /// 与历史 2025 闰年样本的固定 365 结果仍需按版本 / 日计数基准核实，见 .memory/inbox.md。
    /// 提前还清的券以最后一笔现金流日期为准，而不是合同到期日。
    /// 名义支付日当天及之后保留历史定价边界（特别是 Bullet.n = 0）。
    fn last_payment_years(&self, date: NaiveDate, sch: &PricingSchedule) -> Option<f64> {
        if sch.flows.len() != 1 {
            return None;
        }
        let nominal = match &sch.flows {
            cash_flow::PricingFlows::Bullet { .. } => self.maturity_date,
            cash_flow::PricingFlows::Amortizing(flows) => flows[0].date,
        };
        if date >= nominal {
            return None;
        }
        Some(ACTUAL.count_days(date, SSE.find_workday(nominal, 0)) as f64 / 365.)
    }

    /// 由未来现金流计算全价
    ///
    /// 银行间惯例: 只剩最后一期现金流时按单利折现, 否则按付息周期复利。
    /// 分期还本券"是否只剩最后一期"看的是剩余现金流的期数。
    fn dirty_price_from_flows(&self, ytm: f64, date: NaiveDate, sch: &PricingSchedule) -> Result<f64> {
        if let Some(t) = self.last_payment_years(date, sch) {
            return Ok(sch.flows.first_amount() / (1. + ytm * t));
        }
        let inst_freq = self.inst_freq as f64;
        let remain_days = ACTUAL.count_days(date, sch.next_cp_date) as f64;
        // TODO: take day_count into account
        if sch.flows.len() <= 1 {
            let ty = self.get_last_cp_year_days()? as f64;
            let forward_value = sch.flows.first_amount();
            let discount_factor = 1.0 + ytm * remain_days / ty;
            Ok(forward_value / discount_factor)
        } else {
            let ty = ACTUAL.count_days(sch.pre_cp_date, sch.next_cp_date) as f64;
            Ok(sch.flows.pv_compound(ytm, inst_freq, remain_days / ty))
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
        if self.is_zero_coupon() {
            // TODO: 旧零息路径的时间口径与反算 YTM / 修正久期尚未统一；见 .memory/inbox.md。
            let remain_year = self.remain_year(date);
            assert!(remain_year < 1.);
            return Ok(self.par_value / (1.0 + ytm * remain_year));
        }
        let ytm = self.check_ytm(ytm);
        let sch = self.pricing_schedule(date, cp_dates, remain_cp_num)?;
        self.dirty_price_from_flows(ytm, date, &sch)
    }

    /// 通过ytm计算债券净价(每 100 元原始面值)
    pub fn calc_clean_price_with_ytm(
        &self,
        ytm: f64,
        date: NaiveDate,
        cp_dates: Option<(NaiveDate, NaiveDate)>,
        remain_cp_num: Option<i32>,
    ) -> Result<f64> {
        let cp_dates = if let Some(cd) = cp_dates {
            Some(cd)
        } else {
            self.get_nearest_cp_date(date).ok()
        };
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
        if self.is_zero_coupon() {
            let ty = ACTUAL.count_days(self.carry_date, self.carry_date + chrono::Months::new(12))
                as f64;
            return Ok((self.par_value / dirty_price - 1.) * ty
                / ACTUAL.count_days(date, self.maturity_date) as f64);
        }
        let inst_freq = self.inst_freq as f64;
        let sch = self.pricing_schedule(date, cp_dates, remain_cp_num)?;
        if let Some(t) = self.last_payment_years(date, &sch) {
            return Ok((sch.flows.first_amount() - dirty_price) / dirty_price / t);
        }
        let remain_days = ACTUAL.count_days(date, sch.next_cp_date) as f64;

        if sch.flows.len() > 1 {
            let ty = ACTUAL.count_days(sch.pre_cp_date, sch.next_cp_date) as f64;
            // 不在最后一个付息周期内
            use crate::utils::bisection_find_ytm;
            let w = remain_days / ty;
            let f = |ytm: f64| sch.flows.pv_compound(ytm, inst_freq, w) - dirty_price;
            Ok(bisection_find_ytm(f, 1e-4, 0.3, Some(12)))
        } else {
            let ty = self.get_last_cp_year_days()? as f64;
            // 只剩最后一次付息
            let forward_value = sch.flows.first_amount();
            Ok((forward_value - dirty_price) / dirty_price / (remain_days / ty))
        }
    }

    fn duration_from_flows(
        &self,
        ytm: f64,
        date: NaiveDate,
        sch: &PricingSchedule,
        modified: bool,
    ) -> f64 {
        if let Some(t) = self.last_payment_years(date, sch) {
            return if modified { t / (1. + ytm * t) } else { t };
        }
        let inst_freq = self.inst_freq as f64;
        let remain_days = ACTUAL.count_days(date, sch.next_cp_date) as f64;
        let ty = ACTUAL.count_days(sch.pre_cp_date, sch.next_cp_date) as f64;
        let duration = sch.flows.macaulay_duration(ytm, inst_freq, remain_days, ty);
        if modified { duration / (1. + ytm / inst_freq) } else { duration }
    }

    /// 麦考利久期
    pub fn calc_macaulay_duration(
        &self,
        ytm: f64,
        date: NaiveDate,
        cp_dates: Option<(NaiveDate, NaiveDate)>,
        remain_cp_num: Option<i32>,
    ) -> Result<f64> {
        if self.is_zero_coupon() {
            // 只有到期一笔现金流, 久期就是剩余期限(与 calc_duration 的零息口径一致)
            return Ok(self.remain_year(date));
        }
        let ytm = self.check_ytm(ytm);
        let sch = self.pricing_schedule(date, cp_dates, remain_cp_num)?;
        Ok(self.duration_from_flows(ytm, date, &sch, false))
    }

    #[inline]
    /// 修正久期
    pub fn calc_duration(
        &self,
        ytm: f64,
        date: NaiveDate,
        cp_dates: Option<(NaiveDate, NaiveDate)>,
        remain_cp_num: Option<i32>,
    ) -> Result<f64> {
        if self.is_zero_coupon() {
            // TODO: 保留旧值；单利价格的修正久期应为 t/(1+y*t)，不是直接返回 t。
            return Ok(self.remain_year(date));
        }
        let ytm = self.check_ytm(ytm);
        let sch = self.pricing_schedule(date, cp_dates, remain_cp_num)?;
        Ok(self.duration_from_flows(ytm, date, &sch, true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bond_attributes() {
        let json_str = r#"
        {
            "bond_code": "240012.IB",
            "mkt": "IB",
            "abbr": "24附息国债12",
            "par_value": 100.0,
            "cp_type": "Coupon_Bear",
            "interest_type": "Fixed",
            "cp_rate_1st": 0.0167,
            "base_rate": null,
            "rate_spread": null,
            "inst_freq": 1,
            "carry_date": "2024-06-15",
            "maturity_date": "2026-06-15",
            "day_count": "ACT/ACT"
        }
        "#;

        let bond_attributes: Bond = serde_json::from_str(json_str).unwrap();
        println!("{:?}", bond_attributes);
        let json_str = r#"{"cp_rate": 0.0167}"#;
        let bond_attributes: Bond = serde_json::from_str(json_str).unwrap();
        println!("{:?}", bond_attributes);
    }

    #[test]
    fn test_nearest_cp_date() {
        // test bond with annual coupon
        let bond = Bond {
            carry_date: NaiveDate::from_ymd_opt(2014, 6, 15).unwrap(),
            maturity_date: NaiveDate::from_ymd_opt(2024, 6, 15).unwrap(),
            inst_freq: 1,
            ..Default::default()
        };
        let date = NaiveDate::from_ymd_opt(2018, 3, 15).unwrap();
        let (pre_cp_date, next_cp_date) = bond.get_nearest_cp_date(date).unwrap();
        assert_eq!(pre_cp_date, NaiveDate::from_ymd_opt(2017, 6, 15).unwrap());
        assert_eq!(next_cp_date, NaiveDate::from_ymd_opt(2018, 6, 15).unwrap());
        let date = NaiveDate::from_ymd_opt(2018, 6, 15).unwrap();
        let (pre_cp_date, next_cp_date) = bond.get_nearest_cp_date(date).unwrap();
        assert_eq!(pre_cp_date, NaiveDate::from_ymd_opt(2018, 6, 15).unwrap());
        assert_eq!(next_cp_date, NaiveDate::from_ymd_opt(2019, 6, 15).unwrap());

        // test bond with semi-annual coupon
        let bond = Bond {
            carry_date: NaiveDate::from_ymd_opt(2014, 6, 15).unwrap(),
            maturity_date: NaiveDate::from_ymd_opt(2024, 6, 15).unwrap(),
            inst_freq: 2,
            ..Default::default()
        };
        let date = NaiveDate::from_ymd_opt(2018, 9, 15).unwrap();
        let (pre_cp_date, next_cp_date) = bond.get_nearest_cp_date(date).unwrap();
        assert_eq!(pre_cp_date, NaiveDate::from_ymd_opt(2018, 6, 15).unwrap());
        assert_eq!(next_cp_date, NaiveDate::from_ymd_opt(2018, 12, 15).unwrap());
        let date = NaiveDate::from_ymd_opt(2019, 3, 15).unwrap();
        let (pre_cp_date, next_cp_date) = bond.get_nearest_cp_date(date).unwrap();
        assert_eq!(pre_cp_date, NaiveDate::from_ymd_opt(2018, 12, 15).unwrap());
        assert_eq!(next_cp_date, NaiveDate::from_ymd_opt(2019, 6, 15).unwrap());
    }

    #[test]
    fn month_end_coupon_dates_do_not_drift() {
        let d = |y, m, dd| NaiveDate::from_ymd_opt(y, m, dd).unwrap();
        // 05-31 起息半年付: 付息日应一直是 05-31 / 11-30, 不能在第一个 11-30 之后变成 05-30
        let bond = Bond {
            bond_code: "DRIFT.IB".into(),
            cp_rate: 0.03,
            inst_freq: 2,
            carry_date: d(2019, 5, 31),
            maturity_date: d(2029, 5, 31),
            ..Default::default()
        };
        assert_eq!(bond.get_nearest_cp_date(d(2019, 12, 2)).unwrap(), (d(2019, 11, 30), d(2020, 5, 31)));
        assert_eq!(bond.get_nearest_cp_date(d(2021, 6, 2)).unwrap(), (d(2021, 5, 31), d(2021, 11, 30)));
        assert_eq!(bond.get_nearest_cp_date(d(2021, 5, 31)).unwrap(), (d(2021, 5, 31), d(2021, 11, 30)));
        assert_eq!(bond.get_nearest_cp_date(d(2021, 5, 30)).unwrap(), (d(2020, 11, 30), d(2021, 5, 31)));
        // 到期前一天还剩最后一期
        assert_eq!(bond.remain_cp_num(d(2029, 5, 30), None).unwrap(), 1);
        assert_eq!(bond.get_last_cp_year_days().unwrap(), 365);
        assert_eq!(
            bond.remain_cp_dates_until(d(2027, 1, 1), d(2028, 6, 1), None).unwrap(),
            vec![d(2027, 5, 31), d(2027, 11, 30), d(2028, 5, 31)]
        );
        // 应计利息: 2021-06-02 距上一付息日 05-31 两天
        let ai = bond.calc_accrued_interest(d(2021, 6, 2), None).unwrap();
        assert!((ai - 1.5 * 2. / 183.).abs() < 1e-12, "{ai}");

        // 08-31 起息季付: 遇到 11-30、02-28 都要回到 31 日
        let q = Bond { inst_freq: 4, carry_date: d(2022, 8, 31), maturity_date: d(2025, 8, 31), ..bond.clone() };
        assert_eq!(q.get_nearest_cp_date(d(2023, 6, 1)).unwrap(), (d(2023, 5, 31), d(2023, 8, 31)));
        assert_eq!(q.get_nearest_cp_date(d(2024, 3, 1)).unwrap(), (d(2024, 2, 29), d(2024, 5, 31)));
    }

    #[test]
    fn test_remain_cp_num() {
        // test bond with annual coupon
        let bond = Bond {
            carry_date: NaiveDate::from_ymd_opt(2014, 6, 15).unwrap(),
            maturity_date: NaiveDate::from_ymd_opt(2024, 6, 15).unwrap(),
            inst_freq: 1,
            ..Default::default()
        };
        let date = NaiveDate::from_ymd_opt(2018, 3, 15).unwrap();
        let remain_cp_num = bond.remain_cp_num(date, None).unwrap();
        assert_eq!(remain_cp_num, 7);

        // test bond with semi-annual coupon
        let bond = Bond {
            carry_date: NaiveDate::from_ymd_opt(2014, 6, 15).unwrap(),
            maturity_date: NaiveDate::from_ymd_opt(2024, 6, 15).unwrap(),
            inst_freq: 2,
            ..Default::default()
        };
        let date = NaiveDate::from_ymd_opt(2018, 9, 15).unwrap();
        let remain_cp_num = bond.remain_cp_num(date, None).unwrap();
        assert_eq!(remain_cp_num, 12);
    }

    #[test]
    fn test_get_last_cp_year_days() {
        // test bond with annual coupon
        let bond = Bond {
            carry_date: NaiveDate::from_ymd_opt(2014, 6, 15).unwrap(),
            maturity_date: NaiveDate::from_ymd_opt(2024, 6, 15).unwrap(),
            inst_freq: 1,
            ..Default::default()
        };
        let last_cp_year_days = bond.get_last_cp_year_days().unwrap();
        assert_eq!(last_cp_year_days, 366);

        // test bond with semi-annual coupon
        let bond = Bond {
            carry_date: NaiveDate::from_ymd_opt(2014, 6, 15).unwrap(),
            maturity_date: NaiveDate::from_ymd_opt(2024, 6, 15).unwrap(),
            inst_freq: 2,
            ..Default::default()
        };
        let last_cp_year_days = bond.get_last_cp_year_days().unwrap();
        assert_eq!(last_cp_year_days, 366);

        // test bond with annual coupon, non-leap year, maturity date January 18
        let bond = Bond {
            carry_date: NaiveDate::from_ymd_opt(2014, 1, 18).unwrap(),
            maturity_date: NaiveDate::from_ymd_opt(2023, 1, 18).unwrap(),
            inst_freq: 1,
            ..Default::default()
        };
        let last_cp_year_days = bond.get_last_cp_year_days().unwrap();
        assert_eq!(last_cp_year_days, 365);
    }
}
