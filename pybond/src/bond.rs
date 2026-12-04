use std::{ops::Deref, path::PathBuf};

use crate::utils::{extract_date, extract_date2};
use chrono::NaiveDate;
use pyo3::{exceptions::PyValueError, prelude::*, types::PyType};
use tea_bond::*;

#[pyclass(name = "Bond", subclass)]
#[derive(PartialEq, Eq, Clone)]
pub struct PyBond(pub CachedBond);

impl From<Bond> for PyBond {
    #[inline]
    fn from(bond: Bond) -> Self {
        Self(bond.into())
    }
}

impl Deref for PyBond {
    type Target = Bond;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// 从 Python 对象解析还本计划: `[(date, principal), ...]` 或 `[{"date": ..., "principal": ...}, ...]`
pub(crate) fn extract_amortization(obj: &Bound<'_, PyAny>) -> PyResult<Vec<Amortization>> {
    use pyo3::types::PyDict;
    let mut out = Vec::new();
    for item in obj.try_iter()? {
        let item = item?;
        let (date, principal) = if let Ok(dict) = item.downcast::<PyDict>() {
            let date = dict
                .get_item("date")?
                .ok_or_else(|| PyValueError::new_err("amortization item needs a `date` key"))?;
            let principal = dict.get_item("principal")?.ok_or_else(|| {
                PyValueError::new_err("amortization item needs a `principal` key")
            })?;
            (extract_date(&date)?, principal.extract::<f64>()?)
        } else {
            let (date, principal): (Bound<'_, PyAny>, f64) = item.extract().map_err(|_| {
                PyValueError::new_err(
                    "amortization item should be (date, principal) or {\"date\": ..., \"principal\": ...}",
                )
            })?;
            (extract_date(&date)?, principal)
        };
        out.push(Amortization::new(date, principal));
    }
    out.sort_by_key(|a| a.date);
    Ok(out)
}

#[cfg(feature = "download")]
#[pyfunction]
pub fn download_bond(code: &str) -> PyResult<PyBond> {
    let rt = tea_bond::export::tokio::runtime::Runtime::new()?;
    let bond = rt.block_on(async { Bond::download(code).await })?;
    // Refresh the cache with this genuinely fresh download *before* converting
    // to PyBond: CachedBond::from_bond (which the conversion below goes through)
    // prefers whatever's already cached, so without this a redownload meant to
    // fix bad cached info would just hand back the stale entry.
    bond.save_disk(false)?;
    Ok(bond.into())
}

#[cfg(feature = "download")]
#[pyfunction(name = "_download_bonds")]
#[pyo3(signature = (codes, path=None, save=true))]
pub fn download_bonds(
    codes: Vec<String>,
    path: Option<PathBuf>,
    save: bool,
) -> PyResult<Vec<PyBond>> {
    let refs: Vec<&str> = codes.iter().map(String::as_str).collect();
    let results = Bond::download_batch(&refs)?;
    let mut bonds = Vec::new();
    let mut errors = Vec::new();
    for (code, result) in codes.iter().zip(results) {
        match result {
            Ok(bond) => bonds.push(bond),
            Err(e) => errors.push(format!("{code}: {e:#}")),
        }
    }
    if !errors.is_empty() {
        return Err(PyValueError::new_err(errors.join("\n")));
    }
    crate::wind::persist_downloads(bonds, path, save)
}

/// Re-read a bond's JSON file (bypassing the bond map cache) and write it into
/// the map cache, flushing the map to disk. Used after the WindPy download path,
/// which only writes the JSON file.
#[pyfunction]
#[pyo3(signature = (code, path=None))]
pub fn reload_bond_json(code: &str, path: Option<PathBuf>) -> PyResult<()> {
    let bond = Bond::read_json(code, path.as_deref(), false)?;
    bond.save_disk(true)?;
    Ok(())
}

#[pymethods]
impl PyBond {
    /// Create a new Bond instance
    ///
    /// Args:
    ///     code (str): Bond code
    ///     path (str, optional): Path to directory containing bond data. Defaults to ""
    ///
    /// Returns:
    ///     Bond: New Bond instance
    ///
    /// Raises:
    ///     ValueError: If bond data cannot be read or parsed
    #[new]
    #[pyo3(signature = (code="", path=None))]
    fn new(code: &str, path: Option<PathBuf>) -> PyResult<Self> {
        crate::utils::get_bond_from_code(code, path.as_deref())
    }

    /// Save the bond data to a file.
    ///
    /// Args:
    ///     path (Optional[PathBuf]): The path where the bond data will be saved.
    ///                               If not provided, the default path will be used.
    ///
    /// Returns:
    ///     None
    ///
    /// Raises:
    ///     IOError: If the bond data cannot be saved to the specified path.
    #[pyo3(signature = (path=None))]
    fn save(&self, path: Option<PathBuf>) -> PyResult<()> {
        let path = Bond::get_json_save_path(self.bond_code(), path.as_deref());
        self.0.save_json(path)?;
        // Also refresh the bond map cache (`Bond::read`'s `read_disk` check runs
        // before it ever looks at the JSON file) and flush it to disk: a new
        // process loads the map file first, so without the flush a re-download
        // that overwrites the JSON is still shadowed by the stale map entry.
        self.0.save_disk(true)?;
        Ok(())
    }

    /// 由债券信息 JSON（与本地缓存的 json 文件同格式）构造债券，返回调用类（含 Python 子类）的实例
    ///
    /// 结果只包含 JSON 中的字段：即使该代码已在缓存中也不会被缓存值替换，也不写入缓存（需要时调用 `save`）。
    #[classmethod]
    fn from_json<'py>(cls: &Bound<'py, PyType>, str: &str) -> PyResult<Bound<'py, PyAny>> {
        use crate::bond::export::serde_json;
        let bond: Bond =
            serde_json::from_str(str).map_err(|e| PyValueError::new_err(e.to_string()))?;
        bond.validate_amortization()?;
        let obj = cls.call1(("",))?;
        obj.downcast::<Self>()?.borrow_mut().0 = CachedBond::detached(bond);
        Ok(obj)
    }

    fn __repr__(&self) -> String {
        format!("{:?}", self.0)
    }

    fn __eq__(&self, other: &Self) -> bool {
        self.0 == other.0
    }

    fn copy(&self) -> Self {
        self.clone()
    }

    /// 债券代码, 不包含交易所后缀
    #[getter]
    pub fn code(&self) -> &str {
        self.0.code()
    }

    #[setter]
    pub fn set_code(&mut self, code: &str) {
        let raw = self.0.as_mut_ptr();
        unsafe {
            let bond = &mut *raw;
            bond.bond_code = format!("{}.{:?}", code, bond.mkt).into();
        }
    }

    #[setter]
    pub fn set_bond_code(&mut self, code: &str) {
        self.set_code(code)
    }

    /// 债券代码, 包含交易所后缀
    #[getter]
    pub fn full_code(&self) -> &str {
        &self.0.bond_code
    }

    #[setter]
    pub fn set_full_code(&mut self, full_code: &str) -> PyResult<()> {
        let raw = self.0.as_mut_ptr();
        unsafe {
            let bond = &mut *raw;
            bond.bond_code = full_code.into();
            bond.mkt = full_code.split('.').next_back().unwrap_or("IB").parse()?;
        }
        Ok(())
    }

    /// 债券市场
    #[getter]
    pub fn market(&self) -> String {
        format!("{:?}", self.0.mkt)
    }

    #[setter]
    pub fn set_market(&mut self, market: &str) -> PyResult<()> {
        let raw = self.0.as_mut_ptr();
        unsafe {
            let bond = &mut *raw;
            bond.mkt = market.parse()?;
        }
        Ok(())
    }

    /// 债券简称
    #[getter]
    pub fn abbr(&self) -> &str {
        &self.0.abbr
    }

    #[setter]
    pub fn set_abbr(&mut self, abbr: &str) {
        let raw = self.0.as_mut_ptr();
        unsafe {
            let bond = &mut *raw;
            bond.abbr = abbr.into();
        }
    }

    /// 债券名称 (alias for abbr)
    #[getter]
    pub fn name(&self) -> &str {
        self.abbr()
    }

    #[setter]
    pub fn set_name(&mut self, name: &str) {
        self.set_abbr(name);
    }

    /// 债券面值
    #[getter]
    pub fn par_value(&self) -> f64 {
        self.0.par_value
    }

    #[setter]
    pub fn set_par_value(&mut self, par_value: f64) {
        let raw = self.0.as_mut_ptr();
        unsafe {
            let bond = &mut *raw;
            bond.par_value = par_value;
        }
    }

    /// 息票品种
    #[getter]
    pub fn coupon_type(&self) -> String {
        format!("{:?}", self.0.cp_type)
    }

    #[setter]
    pub fn set_coupon_type(&mut self, coupon_type: &str) -> PyResult<()> {
        let raw = self.0.as_mut_ptr();
        unsafe {
            let bond = &mut *raw;
            bond.cp_type = coupon_type.parse()?;
        }
        Ok(())
    }

    /// 息票利率类型
    #[getter]
    pub fn interest_type(&self) -> String {
        format!("{:?}", self.0.interest_type)
    }

    #[setter]
    pub fn set_interest_type(&mut self, typ: &str) -> PyResult<()> {
        let raw = self.0.as_mut_ptr();
        unsafe {
            let bond = &mut *raw;
            bond.interest_type = typ.parse()?;
        }
        Ok(())
    }

    /// 票面利率, 浮动付息债券仅表示发行时票面利率
    #[getter]
    pub fn coupon_rate(&self) -> f64 {
        self.0.cp_rate
    }

    #[getter]
    pub fn cp_rate(&self) -> f64 {
        self.0.cp_rate
    }

    #[setter]
    pub fn set_coupon_rate(&mut self, coupon_rate: f64) {
        let raw = self.0.as_mut_ptr();
        unsafe {
            let bond = &mut *raw;
            bond.cp_rate = coupon_rate;
        }
    }

    #[setter]
    pub fn set_cp_rate_1st(&mut self, cp_rate_1st: f64) {
        self.set_coupon_rate(cp_rate_1st);
    }

    #[setter]
    pub fn set_cp_rate(&mut self, cp_rate: f64) {
        self.set_coupon_rate(cp_rate);
    }

    /// 基准利率, 浮动付息债券适用
    #[getter]
    pub fn base_rate(&self) -> Option<f64> {
        self.0.base_rate
    }

    /// 固定利差, 浮动付息债券适用
    #[getter]
    pub fn rate_spread(&self) -> Option<f64> {
        self.0.rate_spread
    }

    /// 年付息次数
    #[getter]
    pub fn inst_freq(&self) -> i32 {
        self.0.inst_freq
    }

    #[setter]
    pub fn set_inst_freq(&mut self, inst_freq: i32) {
        let raw = self.0.as_mut_ptr();
        unsafe {
            let bond = &mut *raw;
            bond.inst_freq = inst_freq;
        }
    }

    /// 起息日
    #[getter]
    pub fn carry_date(&self) -> NaiveDate {
        self.0.carry_date
    }

    #[setter]
    pub fn set_carry_date(&mut self, carry_date: &Bound<'_, PyAny>) -> PyResult<()> {
        let carry_date = extract_date(carry_date)?;
        let raw = self.0.as_mut_ptr();
        unsafe {
            let bond = &mut *raw;
            bond.carry_date = carry_date;
        }
        Ok(())
    }

    /// 到期日
    #[getter]
    pub fn maturity_date(&self) -> NaiveDate {
        self.0.maturity_date
    }

    #[setter]
    pub fn set_maturity_date(&mut self, maturity_date: &Bound<'_, PyAny>) -> PyResult<()> {
        let maturity_date = extract_date(maturity_date)?;
        let raw = self.0.as_mut_ptr();
        unsafe {
            let bond = &mut *raw;
            bond.maturity_date = maturity_date;
        }
        Ok(())
    }

    /// 计息基准
    #[getter]
    pub fn day_count(&self) -> String {
        format!("{:?}", self.0.day_count)
    }

    #[setter]
    pub fn set_day_count(&mut self, day_count: &str) -> PyResult<()> {
        let raw = self.0.as_mut_ptr();
        unsafe {
            let bond = &mut *raw;
            bond.day_count = day_count.parse()?;
        }
        Ok(())
    }

    /// 发行价
    #[getter]
    pub fn issue_price(&self) -> Option<f64> {
        self.0.issue_price
    }

    #[setter]
    pub fn set_issue_price(&mut self, issue_price: Option<f64>) {
        let raw = self.0.as_mut_ptr();
        unsafe {
            let bond = &mut *raw;
            bond.issue_price = issue_price;
        }
    }

    /// 还本计划: 分期还本券为 `[(还本日, 每 100 元原始面值偿还的本金), ...]`, 子弹券为 `[]`, 未知为 None
    ///
    /// 计划需完整(含已偿还部分), 合计 100。读取债券时未知的会自动补全(见 tea-bond `bond/resolve.rs`)。
    #[getter]
    pub fn amortization(&self) -> Option<Vec<(NaiveDate, f64)>> {
        self.0
            .amortization
            .as_ref()
            .map(|a| a.iter().map(|a| (a.date, a.principal)).collect())
    }

    /// 设置还本计划
    ///
    /// 接受 None(未知), `[]`(子弹券), `[(date, principal), ...]` 或 `[{"date": ..., "principal": ...}, ...]`,
    /// date 可以是 `datetime.date` 或 `"YYYY-MM-DD"` 字符串。
    #[setter]
    pub fn set_amortization(&mut self, schedule: Option<&Bound<'_, PyAny>>) -> PyResult<()> {
        let schedule = match schedule {
            Some(s) if !s.is_none() => Some(extract_amortization(s)?),
            _ => None,
        };
        let mut bond = (*self.0).clone();
        bond.amortization = schedule;
        bond.validate_amortization()?;
        let raw = self.0.as_mut_ptr();
        unsafe {
            (*raw).amortization = bond.amortization;
        }
        Ok(())
    }

    /// 是否为分期还本券(带还本计划)
    #[getter]
    pub fn is_amortizing(&self) -> bool {
        self.0.is_amortizing()
    }

    /// 估值日之后的未来现金流(每 100 元原始面值)
    ///
    /// 返回 `[(支付日, 利息, 本金), ...]`, 估值日当天支付的不含在内。
    /// 子弹券到期一次还本; 分期还本券每期利息按期初剩余本金计算。
    pub fn cash_flows(&self, date: &Bound<'_, PyAny>) -> PyResult<Vec<(NaiveDate, f64, f64)>> {
        let date = extract_date(date)?;
        Ok(self
            .0
            .cash_flows(date)?
            .into_iter()
            .map(|cf| (cf.date, cf.coupon, cf.principal))
            .collect())
    }

    /// 加权平均剩余期限(年, 按本金加权); 子弹券等于 remain_year
    pub fn wal(&self, date: &Bound<'_, PyAny>) -> PyResult<f64> {
        let date = extract_date(date)?;
        Ok(self.0.wal(date)?)
    }

    /// 估值日的剩余本金(每 100 元原始面值); 子弹券返回 par_value
    pub fn remain_principal(&self, date: &Bound<'_, PyAny>) -> PyResult<f64> {
        let date = extract_date(date)?;
        Ok(self.0.remain_principal(date)?)
    }

    /// 是否为零息债券
    pub fn is_zero_coupon(&self) -> bool {
        self.0.is_zero_coupon()
    }

    /// 剩余年数
    #[pyo3(signature = (date=None))]
    pub fn remain_year(&self, date: Option<&Bound<'_, PyAny>>) -> PyResult<f64> {
        let date = date.map(extract_date).transpose()?;
        Ok(self.0.remain_year(date.unwrap_or(self.maturity_date())))
    }

    /// 发行年数
    #[getter]
    pub fn issue_year(&self) -> i32 {
        self.0.issue_year()
    }

    /// 获取区间付息（单个付息周期的利息金额）
    ///
    /// 区间付息 = 票面利率 * 面值 / 年付息次数
    #[getter]
    pub fn get_coupon(&self) -> f64 {
        self.0.get_coupon()
    }

    /// 最后一个计息年度的天数
    #[getter]
    pub fn last_cp_year_days(&self) -> PyResult<i64> {
        Ok(self.0.get_last_cp_year_days()?)
    }

    /// 获取上一付息日和下一付息日
    pub fn nearest_cp_date(&self, date: &Bound<'_, PyAny>) -> PyResult<(NaiveDate, NaiveDate)> {
        let date = extract_date(date)?;
        Ok(self.0.get_nearest_cp_date(date)?)
    }

    /// 剩余的付息次数
    #[pyo3(signature = (date, next_cp_date=None))]
    pub fn remain_cp_num(
        &self,
        date: &Bound<'_, PyAny>,
        next_cp_date: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<i32> {
        let date = extract_date(date)?;
        let next_cp_date: Option<NaiveDate> = next_cp_date.map(extract_date).transpose()?;
        Ok(self.0.remain_cp_num(date, next_cp_date)?)
    }

    /// 剩余的付息次数直到指定日期
    #[pyo3(signature = (date, until_date, next_cp_date=None))]
    pub fn remain_cp_num_until(
        &self,
        date: &Bound<'_, PyAny>,
        until_date: &Bound<'_, PyAny>,
        next_cp_date: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<i32> {
        let date = extract_date(date)?;
        let until_date = extract_date(until_date)?;
        let next_cp_date: Option<NaiveDate> = next_cp_date.map(extract_date).transpose()?;
        Ok(self.0.remain_cp_num_until(date, until_date, next_cp_date)?)
    }

    /// 剩余的付息日期列表
    #[pyo3(signature = (date, until_date, next_cp_date=None))]
    pub fn remain_cp_dates_until(
        &self,
        date: &Bound<'_, PyAny>,
        until_date: &Bound<'_, PyAny>,
        next_cp_date: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Vec<NaiveDate>> {
        let date = extract_date(date)?;
        let until_date = extract_date(until_date)?;
        let next_cp_date: Option<NaiveDate> = next_cp_date.map(extract_date).transpose()?;
        Ok(self
            .0
            .remain_cp_dates_until(date, until_date, next_cp_date)?)
    }

    /// 计算应计利息
    ///
    /// 银行间和交易所的计算规则不同,银行间是算头不算尾,而交易所是算头又算尾
    #[pyo3(signature = (calculating_date, cp_dates=None))]
    pub fn calc_accrued_interest(
        &self,
        calculating_date: &Bound<'_, PyAny>,
        cp_dates: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<f64> {
        let calculating_date = extract_date(calculating_date)?;
        let cp_dates: Option<(NaiveDate, NaiveDate)> = cp_dates.map(extract_date2).transpose()?;
        Ok(self.0.calc_accrued_interest(calculating_date, cp_dates)?)
    }

    /// 通过ytm计算债券全价
    #[pyo3(signature = (ytm, date, cp_dates=None, remain_cp_num=None))]
    pub fn calc_dirty_price_with_ytm(
        &self,
        ytm: f64,
        date: &Bound<'_, PyAny>,
        cp_dates: Option<&Bound<'_, PyAny>>,
        remain_cp_num: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<f64> {
        let date = extract_date(date)?;
        let cp_dates: Option<(NaiveDate, NaiveDate)> = cp_dates.map(extract_date2).transpose()?;
        let remain_cp_num: Option<i32> = remain_cp_num.map(|d| d.extract()).transpose()?;
        Ok(self
            .0
            .calc_dirty_price_with_ytm(ytm, date, cp_dates, remain_cp_num)?)
    }

    /// 通过ytm计算债券净价
    #[pyo3(signature = (ytm, date, cp_dates=None, remain_cp_num=None))]
    pub fn calc_clean_price_with_ytm(
        &self,
        ytm: f64,
        date: &Bound<'_, PyAny>,
        cp_dates: Option<&Bound<'_, PyAny>>,
        remain_cp_num: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<f64> {
        let date = extract_date(date)?;
        let cp_dates: Option<(NaiveDate, NaiveDate)> = cp_dates.map(extract_date2).transpose()?;
        let remain_cp_num: Option<i32> = remain_cp_num.map(|d| d.extract()).transpose()?;
        Ok(self
            .0
            .calc_clean_price_with_ytm(ytm, date, cp_dates, remain_cp_num)?)
    }

    /// 通过债券全价计算ytm
    #[pyo3(signature = (dirty_price, date, cp_dates=None, remain_cp_num=None))]
    pub fn calc_ytm_with_price(
        &self,
        dirty_price: f64,
        date: &Bound<'_, PyAny>,
        cp_dates: Option<&Bound<'_, PyAny>>,
        remain_cp_num: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<f64> {
        let date = extract_date(date)?;
        let cp_dates: Option<(NaiveDate, NaiveDate)> = cp_dates.map(extract_date2).transpose()?;
        let remain_cp_num: Option<i32> = remain_cp_num.map(|d| d.extract()).transpose()?;
        Ok(self
            .0
            .calc_ytm_with_price(dirty_price, date, cp_dates, remain_cp_num)?)
    }

    /// 计算麦考利久期
    #[pyo3(signature = (ytm, date, cp_dates=None, remain_cp_num=None))]
    pub fn calc_macaulay_duration(
        &self,
        ytm: f64,
        date: &Bound<'_, PyAny>,
        cp_dates: Option<&Bound<'_, PyAny>>,
        remain_cp_num: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<f64> {
        let date = extract_date(date)?;
        let cp_dates: Option<(NaiveDate, NaiveDate)> = cp_dates.map(extract_date2).transpose()?;
        let remain_cp_num: Option<i32> = remain_cp_num.map(|d| d.extract()).transpose()?;
        Ok(self
            .0
            .calc_macaulay_duration(ytm, date, cp_dates, remain_cp_num)?)
    }

    /// 计算修正久期
    #[pyo3(signature = (ytm, date, cp_dates=None, remain_cp_num=None))]
    pub fn calc_duration(
        &self,
        ytm: f64,
        date: &Bound<'_, PyAny>,
        cp_dates: Option<&Bound<'_, PyAny>>,
        remain_cp_num: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<f64> {
        let date = extract_date(date)?;
        let cp_dates: Option<(NaiveDate, NaiveDate)> = cp_dates.map(extract_date2).transpose()?;
        let remain_cp_num: Option<i32> = remain_cp_num.map(|d| d.extract()).transpose()?;
        Ok(self.0.calc_duration(ytm, date, cp_dates, remain_cp_num)?)
    }
}
