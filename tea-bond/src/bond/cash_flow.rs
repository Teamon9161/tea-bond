//! 现金流生成：子弹券与分期还本券共用同一套逻辑
//!
//! 口径约定：
//! - 还本计划 [`Amortization::principal`] 是“每 100 元**原始**面值在该日偿还的本金”，
//!   计划必须完整（含已经偿还的部分和到期日的最后一笔），合计为 100。
//! - 定价输出（全价、净价、应计利息、现金流金额）都按“每 100 元原始面值”计，与中债估值一致：
//!   已还过本金的券，全价约等于剩余本金而不是 100。
//! - 有还本计划时，剩余本金完全由计划推出，`par_value`（Wind `latestpar`，下载当天的剩余面值）不参与定价；
//!   没有还本计划时，按子弹券处理，本金 = `par_value`。折现口径见 `pricing.rs`。

use super::Bond;
use super::enums::{BondDayCount, CouponType};
use super::impl_traits::{deserialize_date, serialize_date};
use anyhow::{Result, bail, ensure};
use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};

/// 还本计划的本金合计，即原始面值
pub const AMORTIZATION_TOTAL: f64 = 100.0;
/// 还本计划合计与 100 的容差
const AMORTIZATION_TOLERANCE: f64 = 1e-6;
/// 剩余本金小于该值视为已全部偿还
const ZERO_PRINCIPAL: f64 = 1e-9;

/// 还本计划中的一笔本金偿还
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Amortization {
    /// 还本日（名义日期，与付息日对齐；节假日顺延后的实际兑付日也可以，会吸附到最近的付息日）
    #[serde(
        deserialize_with = "deserialize_date",
        serialize_with = "serialize_date"
    )]
    pub date: NaiveDate,
    /// 每 100 元原始面值在该日偿还的本金
    pub principal: f64,
}

impl Amortization {
    #[inline]
    pub fn new(date: NaiveDate, principal: f64) -> Self {
        Self { date, principal }
    }
}

/// 一期未来现金流（每 100 元原始面值）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CashFlow {
    /// 支付日（名义付息日；最后一期为到期日）
    pub date: NaiveDate,
    /// 附息券：票面利率 × 该期期初剩余本金 / 年付息次数；一次还本付息券为存续期全部利息
    pub coupon: f64,
    /// 当日偿还的本金
    pub principal: f64,
}

impl CashFlow {
    #[inline]
    pub fn amount(&self) -> f64 {
        self.coupon + self.principal
    }
}

/// 某一估值日的未来现金流，以及估值所需的付息区间
#[derive(Debug, Clone)]
pub(crate) struct CashFlowSchedule {
    pub pre_cp_date: NaiveDate,
    pub next_cp_date: NaiveDate,
    pub flows: Vec<CashFlow>,
}

/// 定价用的未来现金流
///
/// 子弹券走 `Bullet`：只记期数和金额，不生成日期、不分配内存，多期公式与引入还本计划前逐位一致；
/// 分期还本券才生成逐期现金流。
#[derive(Debug, Clone)]
pub(crate) enum PricingFlows {
    /// `n` 期等额利息 `coupon`，最后一期偿还 `principal`（估值日已到名义到期日时 `n` 为 0，仍按最后一期定价）
    Bullet {
        n: usize,
        coupon: f64,
        principal: f64,
    },
    Amortizing(Vec<CashFlow>),
}

impl PricingFlows {
    #[inline]
    pub fn len(&self) -> usize {
        match self {
            Self::Bullet { n, .. } => *n,
            Self::Amortizing(flows) => flows.len(),
        }
    }

    /// 第一期的本息合计（只剩一期时即到期金额），按 `principal + coupon` 的顺序相加
    #[inline]
    pub fn first_amount(&self) -> f64 {
        match self {
            Self::Bullet {
                coupon, principal, ..
            } => principal + coupon,
            Self::Amortizing(flows) => flows[0].principal + flows[0].coupon,
        }
    }

    /// 多期现金流按付息周期复利折现, 第 i 期的折现指数为 w + i (w = 距下一付息日天数 / 当期天数)
    pub fn pv_compound(&self, ytm: f64, inst_freq: f64, w: f64) -> f64 {
        match self {
            Self::Bullet {
                n,
                coupon,
                principal,
            } => {
                let coupon_cf = (0..*n).fold(0., |acc, i| {
                    let discount_factor = (1. + ytm / inst_freq).powf(w + i as f64);
                    acc + coupon / discount_factor
                });
                let discount_factor = (1. + ytm / inst_freq).powf(w + (*n as f64 - 1.));
                principal / discount_factor + coupon_cf
            }
            Self::Amortizing(flows) => {
                // 利息与本金分开累加, 与子弹券的计算顺序一致
                let coupon_cf = flows.iter().enumerate().fold(0., |acc, (i, cf)| {
                    let discount_factor = (1. + ytm / inst_freq).powf(w + i as f64);
                    acc + cf.coupon / discount_factor
                });
                let principal_cf = flows
                    .iter()
                    .enumerate()
                    .filter(|(_, cf)| cf.principal != 0.)
                    .fold(0., |acc, (i, cf)| {
                        let discount_factor = (1. + ytm / inst_freq).powf(w + i as f64);
                        acc + cf.principal / discount_factor
                    });
                principal_cf + coupon_cf
            }
        }
    }

    /// 多期现金流的麦考利久期：第 i 期（i 从 0 开始）的时间为 (w+i)/f，与复利折现指数一致，
    /// 所以修正久期恰为此久期除以 (1+y/f)。先累加利息，再累加本金（与 `pv_compound` 顺序一致）。
    pub fn macaulay_duration(&self, ytm: f64, inst_freq: f64, w: f64) -> f64 {
        let discounted = |i: f64, amount: f64| {
            let discount_factor = (1. + ytm / inst_freq).powf(w + i);
            (amount / discount_factor, (w + i) / inst_freq)
        };
        let (mut p, mut pt) = (0., 0.);
        let mut add = |(cf, t): (f64, f64)| {
            p += cf;
            pt += cf * t;
        };
        match self {
            Self::Bullet {
                n,
                coupon,
                principal,
            } => {
                (0..*n).for_each(|i| add(discounted(i as f64, *coupon)));
                add(discounted(*n as f64 - 1., *principal));
            }
            Self::Amortizing(flows) => {
                flows
                    .iter()
                    .enumerate()
                    .for_each(|(i, cf)| add(discounted(i as f64, cf.coupon)));
                flows
                    .iter()
                    .enumerate()
                    .filter(|(_, cf)| cf.principal != 0.)
                    .for_each(|(i, cf)| add(discounted(i as f64, cf.principal)));
            }
        }
        pt / p
    }
}

/// 定价所需的付息区间与未来现金流
#[derive(Debug, Clone)]
pub(crate) struct PricingSchedule {
    pub pre_cp_date: NaiveDate,
    pub next_cp_date: NaiveDate,
    pub flows: PricingFlows,
}

/// 两个日期之间的年数，与 [`Bond::remain_year`] 的口径相同
#[inline]
pub(crate) fn year_frac(from: NaiveDate, to: NaiveDate) -> f64 {
    let year_diff = to.year() - from.year();
    let month_diff = to.month() as i32 - from.month() as i32;
    let date_diff = to.day() as i32 - from.day() as i32;
    year_diff as f64 + month_diff as f64 / 12.0 + date_diff as f64 / 365.0
}

/// 还本日 `date` 是否落在付息区间 `(pre, next]` 之后的部分，即在估值日看来尚未偿还。
///
/// 还本日按最近的付息日归属（距离相等时归前一个），所以节假日顺延后的实际兑付日
/// 也会被算到对应的名义付息日上。
#[inline]
fn is_after_period_start(date: NaiveDate, pre: NaiveDate, next: NaiveDate) -> bool {
    2 * (date - pre).num_days() > (next - pre).num_days()
}

impl Bond {
    /// 是否带有还本计划（分期还本券）
    #[inline]
    pub fn is_amortizing(&self) -> bool {
        self.amortization.as_ref().is_some_and(|a| !a.is_empty())
    }

    /// 检查还本计划是否合法：本金非负，合计为 100，还本日在起息日之后、到期日之前（含）
    pub fn validate_amortization(&self) -> Result<()> {
        let Some(schedule) = self.amortization.as_deref() else {
            return Ok(());
        };
        if schedule.is_empty() {
            return Ok(());
        }
        ensure!(
            self.cp_type == CouponType::CouponBear,
            "Bond {}: amortization schedule is only supported for coupon-bearing bonds",
            self.bond_code()
        );
        let mut total = 0.;
        for a in schedule {
            ensure!(
                a.principal.is_finite() && a.principal >= 0.,
                "Bond {}: invalid amortization principal {} on {}",
                self.bond_code(),
                a.principal,
                a.date
            );
            ensure!(
                a.date > self.carry_date && a.date <= self.maturity_date + chrono::Days::new(15),
                "Bond {}: amortization date {} is outside ({}, {}]",
                self.bond_code(),
                a.date,
                self.carry_date,
                self.maturity_date
            );
            total += a.principal;
        }
        ensure!(
            (total - AMORTIZATION_TOTAL).abs() < AMORTIZATION_TOLERANCE,
            "Bond {}: amortization principal should sum to {} (per 100 original face), got {}",
            self.bond_code(),
            AMORTIZATION_TOTAL,
            total
        );
        Ok(())
    }

    /// 在付息区间 `(pre, next]` 期初的剩余本金（每 100 元原始面值）
    ///
    /// 子弹券直接返回 `par_value`。
    pub(crate) fn period_principal(&self, pre: NaiveDate, next: NaiveDate) -> Result<f64> {
        match self.amortization.as_deref() {
            Some(schedule) if !schedule.is_empty() => {
                self.validate_amortization()?;
                Ok(schedule
                    .iter()
                    .filter(|a| is_after_period_start(a.date, pre, next))
                    .map(|a| a.principal)
                    .sum())
            }
            _ => Ok(self.par_value),
        }
    }

    /// 估值日的剩余本金（每 100 元原始面值）
    ///
    /// 子弹券返回 `par_value`；分期还本券由还本计划推出。还本日当天视为已偿还。
    pub fn remain_principal(&self, date: NaiveDate) -> Result<f64> {
        if !self.is_amortizing() {
            return Ok(self.par_value);
        }
        if date >= self.maturity_date {
            return Ok(0.);
        }
        let (pre, next) = self.get_nearest_cp_date(date)?;
        self.period_principal(pre, next)
    }

    /// 生成估值日之后的未来现金流（估值日当天支付的现金流不包含在内）
    ///
    /// `cp_dates` / `remain_cp_num` 与定价函数的同名参数含义相同，已算好时可传入以免重复计算。
    pub(crate) fn cash_flow_schedule(
        &self,
        date: NaiveDate,
        cp_dates: Option<(NaiveDate, NaiveDate)>,
        remain_cp_num: Option<i32>,
    ) -> Result<CashFlowSchedule> {
        if self.is_zero_coupon() {
            ensure!(
                !self.is_amortizing(),
                "Zero coupon bond {} does not support amortization",
                self.bond_code()
            );
            return Ok(CashFlowSchedule {
                pre_cp_date: self.carry_date,
                next_cp_date: self.maturity_date,
                flows: vec![CashFlow {
                    date: self.maturity_date,
                    coupon: 0.,
                    principal: self.par_value,
                }],
            });
        }
        let (pre_cp_date, next_cp_date) = match cp_dates {
            Some(cp_dates) => cp_dates,
            None => self.get_nearest_cp_date(date)?,
        };
        let n = match remain_cp_num {
            Some(n) => n,
            None => self.remain_cp_num(date, None)?,
        };
        // 定价兼容路径保留最后一期（含付息次数为 0 的边界）。
        // 公共 cash_flows 会先排除到期 / 全部还清的情况，不对外返回已支付现金流。
        let count = n.max(1) as usize;
        let mut dates: Vec<NaiveDate> = self.cp_dates_from(next_cp_date)?.take(count).collect();
        // 最后一期是到期日
        *dates.last_mut().unwrap() = self.maturity_date;

        let flows = match self.amortization.as_deref() {
            Some(schedule) if !schedule.is_empty() => {
                self.validate_amortization()?;
                self.amortizing_flows(schedule, pre_cp_date, next_cp_date, &dates)?
            }
            _ => {
                let coupon = self.get_coupon();
                dates
                    .iter()
                    .enumerate()
                    .map(|(i, &date)| CashFlow {
                        date,
                        coupon,
                        principal: if i + 1 == count { self.par_value } else { 0. },
                    })
                    .collect()
            }
        };
        Ok(CashFlowSchedule {
            pre_cp_date,
            next_cp_date,
            flows,
        })
    }

    /// 附息券定价用的现金流：子弹券直接给出期数与金额（不生成日期），分期还本券走 [`Self::cash_flow_schedule`]
    pub(crate) fn pricing_schedule(
        &self,
        date: NaiveDate,
        cp_dates: Option<(NaiveDate, NaiveDate)>,
        remain_cp_num: Option<i32>,
    ) -> Result<PricingSchedule> {
        if self.is_amortizing() {
            let sch = self.cash_flow_schedule(date, cp_dates, remain_cp_num)?;
            return Ok(PricingSchedule {
                pre_cp_date: sch.pre_cp_date,
                next_cp_date: sch.next_cp_date,
                flows: PricingFlows::Amortizing(sch.flows),
            });
        }
        let (pre_cp_date, next_cp_date) = match cp_dates {
            Some(cp_dates) => cp_dates,
            None => self.get_nearest_cp_date(date)?,
        };
        let n = match remain_cp_num {
            Some(n) => n,
            None => self.remain_cp_num(date, Some(next_cp_date))?,
        };
        Ok(PricingSchedule {
            pre_cp_date,
            next_cp_date,
            flows: PricingFlows::Bullet {
                n: n.max(0) as usize,
                coupon: self.get_coupon(),
                principal: self.par_value,
            },
        })
    }

    fn amortizing_flows(
        &self,
        schedule: &[crate::bond::Amortization],
        pre_cp_date: NaiveDate,
        next_cp_date: NaiveDate,
        dates: &[NaiveDate],
    ) -> Result<Vec<CashFlow>> {
        let mut future: Vec<&Amortization> = schedule
            .iter()
            .filter(|a| is_after_period_start(a.date, pre_cp_date, next_cp_date))
            .collect();
        future.sort_by_key(|a| a.date);
        let mut outstanding: f64 = future.iter().map(|a| a.principal).sum();
        if outstanding <= ZERO_PRINCIPAL {
            bail!(
                "Bond {} has been fully repaid before the cash flow date {}",
                self.bond_code(),
                next_cp_date
            );
        }
        // 每笔还本吸附到最近的付息日(距离相等归前一个)，越过最后一期的并入最后一期
        let mut repay = vec![0.; dates.len()];
        let mut k = 0;
        for a in future {
            while k + 1 < dates.len()
                && 2 * (a.date - dates[k]).num_days() > (dates[k + 1] - dates[k]).num_days()
            {
                k += 1;
            }
            repay[k] += a.principal;
        }
        let last = dates.len() - 1;
        let mut flows = Vec::with_capacity(dates.len());
        for (i, &date) in dates.iter().enumerate() {
            let coupon = self.cp_rate * outstanding / self.inst_freq as f64;
            let principal = if i == last {
                outstanding
            } else {
                repay[i].min(outstanding)
            };
            outstanding -= principal;
            flows.push(CashFlow {
                date,
                coupon,
                principal,
            });
            if outstanding <= ZERO_PRINCIPAL {
                // 提前全部还清：之后没有现金流，最后一笔把舍入残差也一并还掉
                flows.last_mut().unwrap().principal += outstanding;
                break;
            }
        }
        Ok(flows)
    }

    /// 估值日之后的未来现金流（每 100 元原始面值）
    ///
    /// 子弹券：每期利息 = 票面利率 × `par_value` / 年付息次数，到期日偿还 `par_value`；
    /// 分期还本券：每期利息按该期期初剩余本金计算，还本日支付计划中的本金。
    /// 到期一次还本付息券：按计息基准累计全部存续期的利息，在到期日一次支付。
    /// 估值日当天支付的现金流视为已支付，不包含在内。
    pub fn cash_flows(&self, date: NaiveDate) -> Result<Vec<CashFlow>> {
        // 这里描述真实的未来现金流；不改变 pricing_schedule 的历史定价边界行为。
        if date >= self.maturity_date {
            return Ok(Vec::new());
        }
        if self.is_one_time() {
            self.validate_amortization()?;
            return Ok(vec![CashFlow {
                date: self.maturity_date,
                coupon: self.cp_rate * self.par_value * self.interest_years(self.maturity_date)?,
                principal: self.par_value,
            }]);
        }
        if self.is_amortizing() && self.remain_principal(date)? <= ZERO_PRINCIPAL {
            return Ok(Vec::new());
        }
        Ok(self.cash_flow_schedule(date, None, None)?.flows)
    }

    /// 起息日至 `end` 的计息年数（利随本清券的应计利息与到期利息共用，`end` 不晚于起息日时为 0）
    ///
    /// Act/Act 按起息日周年分段：整年数 K + 不足一年的天数 / 该计息年度天数（中债 `K×C + C/TY×t`，t 与 TY 均不计 2 月 29 日），
    /// 不用天数 / 365 向下取整，避免闰年把整年误算成一年多。固定日基准按天数折算。
    pub(crate) fn interest_years(&self, end: NaiveDate) -> Result<f64> {
        use crate::day_counter::{DayCountRule, THIRTY};
        let start = self.carry_date;
        if end <= start {
            return Ok(0.);
        }
        let days = (end - start).num_days() as f64;
        Ok(match self.day_count {
            BondDayCount::Act365 | BondDayCount::Act365F => days / 365.,
            BondDayCount::Act360 => days / 360.,
            BondDayCount::Thirty365 => THIRTY.count_days(start, end) as f64 / 365.,
            BondDayCount::Thirty360 => THIRTY.count_days(start, end) as f64 / 360.,
            BondDayCount::ActAct => {
                // 中债：不足一年部分与计息年度天数都不计 2 月 29 日
                use super::pricing::days_excluding_leap;
                let (pre, next) = self.carry_year(end);
                (pre.year() - start.year()) as f64
                    + days_excluding_leap(pre, end) as f64 / days_excluding_leap(pre, next) as f64
            }
            _ => bail!(
                "Bond {}: unsupported day count for one-time interest: {:?}",
                self.bond_code(),
                self.day_count
            ),
        })
    }

    /// `date` 所在的计息年度 `[起息日 + k 年, 起息日 + k+1 年)`（起息日前按第一个计息年度）
    pub(crate) fn carry_year(&self, date: NaiveDate) -> (NaiveDate, NaiveDate) {
        use chrono::Months;
        let start = self.carry_date;
        let mut years = (date.year() - start.year()).max(0) as u32;
        if years > 0 && start + Months::new(years * 12) > date {
            years -= 1;
        }
        (
            start + Months::new(years * 12),
            start + Months::new((years + 1) * 12),
        )
    }

    /// 加权平均剩余期限（Weighted Average Life，按本金加权，单位：年）
    ///
    /// 子弹券与 [`Bond::remain_year`] 逐位相同；分期还本券是各笔未来还本距估值日年数的本金加权平均。
    pub fn wal(&self, date: NaiveDate) -> Result<f64> {
        if !self.is_amortizing() {
            return Ok(self.remain_year(date));
        }
        let flows = self.cash_flows(date)?;
        let total: f64 = flows.iter().map(|cf| cf.principal).sum();
        ensure!(
            total > 0.,
            "Bond {} has no remaining principal on {}",
            self.bond_code(),
            date
        );
        Ok(flows
            .iter()
            .filter(|cf| cf.principal != 0.)
            .fold(0., |acc, cf| {
                acc + cf.principal / total * year_frac(date, cf.date)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bond::Market;

    fn d(y: i32, m: u32, dd: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, dd).unwrap()
    }

    /// 10 年期、年付息、票面 3%，2020-06-15 起息
    fn bullet() -> Bond {
        Bond {
            bond_code: "TEST.IB".into(),
            mkt: Market::IB,
            cp_rate: 0.03,
            inst_freq: 1,
            carry_date: d(2020, 6, 15),
            maturity_date: d(2030, 6, 15),
            ..Default::default()
        }
    }

    /// 同一只券，第 6～10 年每年还 20%
    fn equal_amortizing() -> Bond {
        Bond {
            amortization: Some(
                (2026..=2030)
                    .map(|y| Amortization::new(d(y, 6, 15), 20.))
                    .collect(),
            ),
            ..bullet()
        }
    }

    /// 独立实现的银行间定价公式：多期复利，只剩一期单利
    fn reference_dirty(bond: &Bond, ytm: f64, date: NaiveDate) -> f64 {
        use crate::bond::pricing::days_excluding_leap;
        let flows = bond.cash_flows(date).unwrap();
        let (pre, next) = bond.get_nearest_cp_date(date).unwrap();
        let w = days_excluding_leap(date, next) as f64 / days_excluding_leap(pre, next) as f64;
        let f = bond.inst_freq as f64;
        if flows.len() == 1 {
            let t = bond.payment_years(date, flows[0].date);
            flows[0].amount() / (1. + ytm * t)
        } else {
            flows
                .iter()
                .enumerate()
                .map(|(i, cf)| cf.amount() / (1. + ytm / f).powf(w + i as f64))
                .sum()
        }
    }

    fn all_metrics(bond: &Bond, ytm: f64, date: NaiveDate) -> [u64; 7] {
        let dirty = bond
            .calc_dirty_price_with_ytm(ytm, date, None, None)
            .unwrap();
        [
            dirty.to_bits(),
            bond.calc_clean_price_with_ytm(ytm, date, None, None)
                .unwrap()
                .to_bits(),
            bond.calc_ytm_with_price(dirty, date, None, None)
                .unwrap()
                .to_bits(),
            bond.calc_macaulay_duration(ytm, date, None, None)
                .unwrap()
                .to_bits(),
            bond.calc_duration(ytm, date, None, None).unwrap().to_bits(),
            bond.calc_accrued_interest(date, None).unwrap().to_bits(),
            bond.wal(date).unwrap().to_bits(),
        ]
    }

    #[test]
    fn single_repayment_at_maturity_equals_bullet() {
        for (freq, mkt) in [(1, Market::IB), (2, Market::IB), (2, Market::SSE)] {
            let bullet = Bond {
                inst_freq: freq,
                mkt,
                ..bullet()
            };
            let single = Bond {
                amortization: Some(vec![Amortization::new(bullet.maturity_date, 100.)]),
                ..bullet.clone()
            };
            let mut date = d(2020, 6, 16);
            while date < d(2030, 6, 15) {
                for ytm in [0.012, 0.03, 0.05] {
                    assert_eq!(
                        all_metrics(&bullet, ytm, date),
                        all_metrics(&single, ytm, date),
                        "freq {freq}, {mkt:?}, {date}, ytm {ytm}"
                    );
                }
                assert_eq!(
                    bullet.cash_flows(date).unwrap(),
                    single.cash_flows(date).unwrap()
                );
                date = date + chrono::Days::new(23);
            }
        }
    }

    #[test]
    fn bullet_wal_is_remain_year() {
        let bond = Bond {
            inst_freq: 2,
            ..bullet()
        };
        let date = d(2023, 2, 7);
        assert_eq!(bond.wal(date).unwrap(), bond.remain_year(date));
    }

    #[test]
    fn cash_flows_exclude_maturity_and_fully_repaid_bonds() {
        for bond in [
            bullet(),
            equal_amortizing(),
            Bond {
                cp_type: CouponType::ZeroCoupon,
                inst_freq: 0,
                ..bullet()
            },
            Bond {
                cp_type: CouponType::OneTime,
                ..bullet()
            },
        ] {
            let maturity = bond.maturity_date;
            assert_eq!(
                bond.cash_flows(maturity - chrono::Days::new(1))
                    .unwrap()
                    .len(),
                1
            );
            assert!(bond.cash_flows(maturity).unwrap().is_empty());
            assert!(
                bond.cash_flows(maturity + chrono::Days::new(1))
                    .unwrap()
                    .is_empty()
            );
        }
        let early = Bond {
            amortization: Some(vec![Amortization::new(d(2028, 6, 15), 100.)]),
            ..bullet()
        };
        assert!(early.cash_flows(d(2028, 6, 14)).unwrap()[0].principal > 0.);
        assert!(early.cash_flows(d(2028, 6, 15)).unwrap().is_empty());
        assert!(early.cash_flows(d(2029, 1, 1)).unwrap().is_empty());
        assert!(early.wal(d(2028, 6, 15)).is_err());
    }

    #[test]
    fn one_time_cash_flow_pays_all_years_interest() {
        let bond = Bond {
            cp_type: CouponType::OneTime,
            ..bullet()
        };
        for date in [bond.carry_date, d(2027, 6, 16), d(2030, 6, 14)] {
            assert_eq!(
                bond.cash_flows(date).unwrap(),
                vec![CashFlow {
                    date: bond.maturity_date,
                    coupon: 30.,
                    principal: 100.,
                }]
            );
        }
        let one_year = Bond {
            maturity_date: d(2021, 6, 15),
            ..bond
        };
        assert_eq!(one_year.cash_flows(d(2020, 6, 16)).unwrap()[0].coupon, 3.);
    }

    #[test]
    fn one_time_interest_respects_day_count_and_leap_anniversaries() {
        let bond = Bond {
            cp_type: CouponType::OneTime,
            carry_date: d(2024, 2, 29),
            maturity_date: d(2025, 2, 28),
            ..bullet()
        };
        assert_eq!(bond.cash_flows(bond.carry_date).unwrap()[0].coupon, 3.);
        let stub = Bond {
            maturity_date: d(2024, 8, 29),
            ..bond.clone()
        };
        // Feb 29 never accrues (CNBD), even as the carry date: 181 of 364 days
        assert_eq!(
            stub.cash_flows(stub.carry_date).unwrap()[0].coupon,
            3. * 181. / 364.
        );
        for (day_count, denominator) in
            [(BondDayCount::Act360, 360.), (BondDayCount::Act365F, 365.)]
        {
            let fixed = Bond {
                day_count,
                maturity_date: d(2028, 2, 29),
                ..bond.clone()
            };
            let expected =
                3. * (fixed.maturity_date - fixed.carry_date).num_days() as f64 / denominator;
            assert!(
                (fixed.cash_flows(fixed.carry_date).unwrap()[0].coupon - expected).abs() < 1e-12
            );
        }
    }

    #[test]
    fn bullet_wal_fast_path_includes_zero_coupon_and_maturity_boundaries() {
        for cp_type in [
            CouponType::CouponBear,
            CouponType::ZeroCoupon,
            CouponType::OneTime,
        ] {
            let bond = Bond {
                cp_type,
                inst_freq: if cp_type == CouponType::ZeroCoupon {
                    0
                } else {
                    2
                },
                ..bullet()
            };
            for date in [
                bond.carry_date,
                d(2024, 2, 29),
                bond.maturity_date,
                d(2030, 7, 1),
            ] {
                assert_eq!(
                    bond.wal(date).unwrap().to_bits(),
                    bond.remain_year(date).to_bits()
                );
            }
        }
    }

    #[test]
    fn maturity_date_prices_the_final_flow_despite_empty_public_cash_flows() {
        let bond = bullet();
        let date = bond.maturity_date;
        assert!(bond.cash_flows(date).unwrap().is_empty());
        let schedule = bond.pricing_schedule(date, None, None).unwrap();
        assert_eq!(schedule.flows.len(), 0);
        assert_eq!(schedule.flows.first_amount(), 103.);
        let t = bond.payment_years(date, date);
        assert_eq!(
            bond.calc_dirty_price_with_ytm(0.025, date, None, None)
                .unwrap(),
            103. / (1. + 0.025 * t)
        );
    }

    #[test]
    fn equal_amortization_cash_flows() {
        let bond = equal_amortizing();
        let flows = bond.cash_flows(d(2024, 3, 1)).unwrap();
        let expect: Vec<(NaiveDate, f64, f64)> = vec![
            (d(2024, 6, 15), 3.0, 0.),
            (d(2025, 6, 15), 3.0, 0.),
            (d(2026, 6, 15), 3.0, 20.),
            (d(2027, 6, 15), 2.4, 20.),
            (d(2028, 6, 15), 1.8, 20.),
            (d(2029, 6, 15), 1.2, 20.),
            (d(2030, 6, 15), 0.6, 20.),
        ];
        assert_eq!(flows.len(), expect.len());
        for (cf, (date, coupon, principal)) in flows.iter().zip(expect) {
            assert_eq!(cf.date, date);
            assert!((cf.coupon - coupon).abs() < 1e-12, "{cf:?}");
            assert!((cf.principal - principal).abs() < 1e-12, "{cf:?}");
        }
        let total: f64 = flows.iter().map(|cf| cf.principal).sum();
        assert!((total - 100.).abs() < 1e-12);

        // WAL: 各笔还本距估值日年数的本金加权平均
        let date = d(2024, 3, 1);
        let wal: f64 = (2026..=2030)
            .map(|y| 0.2 * year_frac(date, d(y, 6, 15)))
            .sum();
        assert!((bond.wal(date).unwrap() - wal).abs() < 1e-12);
        assert!(bond.wal(date).unwrap() < bond.remain_year(date));
    }

    #[test]
    fn equal_amortization_pricing() {
        let bond = equal_amortizing();
        let bullet = bullet();
        for date in [d(2021, 1, 4), d(2024, 3, 1), d(2026, 11, 30), d(2029, 7, 1)] {
            for ytm in [0.015, 0.03, 0.045] {
                let dirty = bond
                    .calc_dirty_price_with_ytm(ytm, date, None, None)
                    .unwrap();
                assert!((dirty - reference_dirty(&bond, ytm, date)).abs() < 1e-10);
                let back = bond.calc_ytm_with_price(dirty, date, None, None).unwrap();
                assert!((back - ytm).abs() < 1e-8, "{date} {ytm} {back}");
                let clean = bond
                    .calc_clean_price_with_ytm(ytm, date, None, None)
                    .unwrap();
                let ai = bond.calc_accrued_interest(date, None).unwrap();
                assert!((dirty - clean - ai).abs() < 1e-12);
                // 数值久期
                let h = 1e-6;
                let up = bond
                    .calc_dirty_price_with_ytm(ytm + h, date, None, None)
                    .unwrap();
                let dn = bond
                    .calc_dirty_price_with_ytm(ytm - h, date, None, None)
                    .unwrap();
                let numeric = -(up - dn) / (2. * h) / dirty;
                let duration = bond.calc_duration(ytm, date, None, None).unwrap();
                // 单利和复利的修正久期均与价格对收益率的数值导数一致。
                assert!(
                    (duration - numeric).abs() < 1e-8,
                    "{date} {duration} {numeric}"
                );
                if date < d(2026, 6, 15) {
                    assert!(duration < bullet.calc_duration(ytm, date, None, None).unwrap());
                }
            }
        }
    }

    #[test]
    fn valuation_around_repayment_date() {
        let bond = equal_amortizing();
        let ytm = 0.025;
        let before = d(2027, 6, 14);
        let on = d(2027, 6, 15);
        let after = d(2027, 6, 16);
        assert!((bond.remain_principal(before).unwrap() - 80.).abs() < 1e-12);
        assert!((bond.remain_principal(on).unwrap() - 60.).abs() < 1e-12);
        assert!((bond.remain_principal(after).unwrap() - 60.).abs() < 1e-12);

        // 应计利息按当期期初剩余本金
        let ai_before = bond.calc_accrued_interest(before, None).unwrap();
        assert!((ai_before - 0.03 * 80. * 364. / 365.).abs() < 1e-12);
        assert_eq!(bond.calc_accrued_interest(on, None).unwrap(), 0.);
        let ai_after = bond.calc_accrued_interest(after, None).unwrap();
        // 计息期含 2028-02-29，银行间应计利息不计 2 月 29 日：TS = 365
        assert!((ai_after - 0.03 * 60. / 365.).abs() < 1e-12);

        // 还本日当天的现金流已支付
        let flows_before = bond.cash_flows(before).unwrap();
        let flows_on = bond.cash_flows(on).unwrap();
        assert_eq!(flows_before.len(), flows_on.len() + 1);
        assert_eq!(flows_before[0].date, on);
        assert!((flows_before[0].amount() - (2.4 + 20.)).abs() < 1e-12);
        assert_eq!(bond.cash_flows(after).unwrap(), flows_on);

        // 全价跨过还本日: 前一天 ≈ 当天全价 + 当天支付的本息(差一天的折现)
        let p_before = bond
            .calc_dirty_price_with_ytm(ytm, before, None, None)
            .unwrap();
        let p_on = bond.calc_dirty_price_with_ytm(ytm, on, None, None).unwrap();
        let p_after = bond
            .calc_dirty_price_with_ytm(ytm, after, None, None)
            .unwrap();
        assert!((p_before - (p_on + 22.4)).abs() < 0.01, "{p_before} {p_on}");
        assert!((p_after - p_on).abs() < 0.01);
        // 净价连续
        let c_before = bond
            .calc_clean_price_with_ytm(ytm, before, None, None)
            .unwrap();
        let c_on = bond.calc_clean_price_with_ytm(ytm, on, None, None).unwrap();
        assert!((c_before - 20. - c_on).abs() < 0.01, "{c_before} {c_on}");
    }

    #[test]
    fn partially_repaid_bond_prices_per_original_face() {
        // 已还 40%: 在付息日、收益率等于票面利率时, 全价 = 剩余本金
        let bond = equal_amortizing();
        let date = d(2027, 6, 15);
        let dirty = bond
            .calc_dirty_price_with_ytm(0.03, date, None, None)
            .unwrap();
        assert!((dirty - 60.).abs() < 1e-10, "{dirty}");
        // 已还过本金后的计算不依赖 par_value(Wind latestpar)
        let with_latest_par = Bond {
            par_value: 60.,
            ..bond.clone()
        };
        let date = d(2027, 12, 3);
        assert_eq!(
            all_metrics(&bond, 0.021, date),
            all_metrics(&with_latest_par, 0.021, date)
        );
        // 半年付息同理
        let semi = Bond {
            inst_freq: 2,
            ..equal_amortizing()
        };
        let dirty = semi
            .calc_dirty_price_with_ytm(0.03, d(2028, 12, 15), None, None)
            .unwrap();
        assert!((dirty - 40.).abs() < 1e-10, "{dirty}");
    }

    #[test]
    fn last_cash_flow_uses_simple_interest() {
        let bond = equal_amortizing();
        let date = d(2030, 1, 10);
        let flows = bond.cash_flows(date).unwrap();
        assert_eq!(flows.len(), 1);
        assert!((flows[0].amount() - 20.6).abs() < 1e-12);
        let ytm = 0.02;
        let dirty = bond
            .calc_dirty_price_with_ytm(ytm, date, None, None)
            .unwrap();
        // 2030-06-15 is Saturday: the last payment discounts to Monday.
        let days = (d(2030, 6, 17) - date).num_days() as f64;
        assert!((dirty - 20.6 / (1. + ytm * days / 365.)).abs() < 1e-12);
        assert!((bond.calc_ytm_with_price(dirty, date, None, None).unwrap() - ytm).abs() < 1e-12);
    }

    #[test]
    fn early_full_repayment_counts_remaining_flows() {
        // 还本计划在到期日之前就还清: 之后没有现金流, 只剩一期时按单利
        let bond = Bond {
            amortization: Some(vec![
                Amortization::new(d(2028, 6, 15), 50.),
                Amortization::new(d(2029, 6, 15), 50.),
            ]),
            ..bullet()
        };
        let flows = bond.cash_flows(d(2027, 1, 1)).unwrap();
        assert_eq!(flows.last().unwrap().date, d(2029, 6, 15));
        assert_eq!(flows.len(), 3);
        let flows = bond.cash_flows(d(2028, 9, 1)).unwrap();
        assert_eq!(flows.len(), 1);
        assert!((flows[0].amount() - 51.5).abs() < 1e-12);
    }

    #[test]
    fn holiday_adjusted_repayment_dates_snap_to_coupon_dates() {
        let nominal = equal_amortizing();
        let adjusted = Bond {
            amortization: Some(
                (2026..=2030)
                    .map(|y| Amortization::new(d(y, 6, 17), 20.))
                    .collect(),
            ),
            ..bullet()
        };
        for date in [d(2024, 3, 1), d(2027, 6, 15), d(2027, 6, 16)] {
            assert_eq!(
                nominal.cash_flows(date).unwrap(),
                adjusted.cash_flows(date).unwrap()
            );
        }
    }

    #[test]
    fn invalid_schedule_is_rejected() {
        let bond = Bond {
            amortization: Some(vec![Amortization::new(d(2030, 6, 15), 80.)]),
            ..bullet()
        };
        assert!(
            bond.calc_dirty_price_with_ytm(0.02, d(2024, 1, 1), None, None)
                .is_err()
        );
        let bond = Bond {
            amortization: Some(vec![
                Amortization::new(d(2019, 6, 15), 20.),
                Amortization::new(d(2030, 6, 15), 80.),
            ]),
            ..bullet()
        };
        assert!(bond.validate_amortization().is_err());
    }

    #[test]
    fn json_round_trip() {
        // 旧 json 没有 amortization 字段
        let old = r#"{"bond_code":"240012.IB","cp_rate":0.0167,"carry_date":"2024-06-15","maturity_date":"2026-06-15"}"#;
        let bond: Bond = serde_json::from_str(old).unwrap();
        assert!(bond.amortization.is_none());
        let new = r#"{"bond_code":"2671117.IB","cp_rate":0.0222,"inst_freq":2,
            "carry_date":"2026-09-08","maturity_date":"2046-09-08",
            "amortization":[{"date":"2037-09-08","principal":10.0},{"date":"2038-09-08","principal":90}]}"#;
        let bond: Bond = serde_json::from_str(new).unwrap();
        assert_eq!(
            bond.amortization.as_ref().unwrap()[0],
            Amortization::new(d(2037, 9, 8), 10.)
        );
        let s = serde_json::to_string(&bond).unwrap();
        let back: Bond = serde_json::from_str(&s).unwrap();
        assert_eq!(back.amortization, bond.amortization);
    }
}
