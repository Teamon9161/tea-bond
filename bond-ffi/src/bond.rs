use super::utils::get_str;
use chrono::NaiveDate;
use std::ffi::{c_char, c_void};
use tea_bond::{Bond, CachedBond};

fn create_date(year: u32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year as i32, month, day).unwrap()
}

#[unsafe(no_mangle)]
pub extern "C" fn create_bond(code_ptr: *mut u8, code_len: usize) -> *mut c_void {
    let code = get_str(code_ptr, code_len);
    let bond = CachedBond::new(code, None).unwrap();
    bond.into_raw() as *mut c_void
}

#[unsafe(no_mangle)]
pub extern "C" fn free_bond(bond: *mut c_void) {
    if bond.is_null() {
        return;
    }
    unsafe {
        let _ = CachedBond::from_raw(bond as *const Bond);
    }
    // let _bond = unsafe { Box::from_raw(bond as *mut CachedBond) };
}

#[unsafe(no_mangle)]
pub extern "C" fn bond_coupon_rate(bond: *const Bond) -> f64 {
    let bond = unsafe { &*bond };
    bond.cp_rate
}

#[unsafe(no_mangle)]
pub extern "C" fn bond_full_code(bond: *const Bond) -> *mut c_char {
    let bond = unsafe { &*bond };
    std::ffi::CString::new(bond.bond_code()).unwrap().into_raw()
}

#[unsafe(no_mangle)]
pub extern "C" fn bond_calc_ytm(
    bond: *const Bond,
    dirty_price: f64,
    year: u32,
    month: u32,
    day: u32,
) -> f64 {
    let date = create_date(year, month, day);
    let bond = unsafe { &*bond };
    bond.calc_ytm_with_price(dirty_price, date, None, None)
        .unwrap()
}

#[unsafe(no_mangle)]
pub extern "C" fn bond_duration(
    bond: *const Bond,
    ytm: f64,
    year: u32,
    month: u32,
    day: u32,
) -> f64 {
    let date = create_date(year, month, day);
    let bond = unsafe { &*bond };
    bond.calc_duration(ytm, date, None, None).unwrap()
}

#[unsafe(no_mangle)]
pub extern "C" fn bond_accrued_interest(bond: *const Bond, year: u32, month: u32, day: u32) -> f64 {
    let date = create_date(year, month, day);
    let bond = unsafe { &*bond };
    bond.calc_accrued_interest(date, None).unwrap()
}

#[unsafe(no_mangle)]
pub extern "C" fn bond_dirty_price(
    bond: *const Bond,
    ytm: f64,
    year: u32,
    month: u32,
    day: u32,
) -> f64 {
    let date = create_date(year, month, day);
    let bond = unsafe { &*bond };
    bond.calc_dirty_price_with_ytm(ytm, date, None, None)
        .unwrap()
}

#[unsafe(no_mangle)]
pub extern "C" fn bond_clean_price(
    bond: *const Bond,
    ytm: f64,
    year: u32,
    month: u32,
    day: u32,
) -> f64 {
    let date = create_date(year, month, day);
    let bond = unsafe { &*bond };
    bond.calc_clean_price_with_ytm(ytm, date, None, None)
        .unwrap()
}

// ---- 分期还本相关(新增, 不改动上面已有函数的签名) ----

/// 加权平均剩余期限(年, 按本金加权); 子弹券等于剩余期限。出错返回 NaN
#[unsafe(no_mangle)]
pub extern "C" fn bond_wal(bond: *const Bond, year: u32, month: u32, day: u32) -> f64 {
    let date = create_date(year, month, day);
    let bond = unsafe { &*bond };
    bond.wal(date).unwrap_or(f64::NAN)
}

/// 估值日剩余本金(每 100 元原始面值); 子弹券返回 par_value。出错返回 NaN
#[unsafe(no_mangle)]
pub extern "C" fn bond_remain_principal(bond: *const Bond, year: u32, month: u32, day: u32) -> f64 {
    let date = create_date(year, month, day);
    let bond = unsafe { &*bond };
    bond.remain_principal(date).unwrap_or(f64::NAN)
}

/// 是否带还本计划
#[unsafe(no_mangle)]
pub extern "C" fn bond_is_amortizing(bond: *const Bond) -> bool {
    let bond = unsafe { &*bond };
    bond.is_amortizing()
}

/// 估值日之后的未来现金流
///
/// 把最多 `capacity` 期写入三个输出数组: 支付日(`YYYYMMDD` 整数)、利息、本金(每 100 元原始面值)。
/// 返回现金流总期数(可能大于 `capacity`, 此时只写了前 `capacity` 期); 出错返回 -1。
/// 可以先用 `capacity = 0` 调一次拿到期数再分配数组。
#[unsafe(no_mangle)]
pub extern "C" fn bond_cash_flows(
    bond: *const Bond,
    year: u32,
    month: u32,
    day: u32,
    dates_out: *mut i32,
    coupons_out: *mut f64,
    principals_out: *mut f64,
    capacity: usize,
) -> i64 {
    use chrono::Datelike;
    let date = create_date(year, month, day);
    let bond = unsafe { &*bond };
    let Ok(flows) = bond.cash_flows(date) else {
        return -1;
    };
    for (i, cf) in flows.iter().take(capacity).enumerate() {
        unsafe {
            if !dates_out.is_null() {
                *dates_out.add(i) =
                    cf.date.year() * 10000 + cf.date.month() as i32 * 100 + cf.date.day() as i32;
            }
            if !coupons_out.is_null() {
                *coupons_out.add(i) = cf.coupon;
            }
            if !principals_out.is_null() {
                *principals_out.add(i) = cf.principal;
            }
        }
    }
    flows.len() as i64
}
