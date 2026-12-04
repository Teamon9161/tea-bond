//! 读取债券时自动补全缺失的信息：还本计划（分期还本条款）、贴现券发行价
//!
//! `Bond::amortization` 有三种状态：
//! - `None`：未知。旧版缓存迁移来的、Wind SQL / 手写 json 导入的券都是这样；
//! - `Some(vec![])`：已确认没有还本计划（子弹券）；
//! - `Some(计划)`：分期还本券。
//!
//! 读取债券（[`Bond::read`]）时如果还本计划未知，就在这里自动补全，用户不用操心：
//! 1. 国债、政策性金融债、非附息券不会有分期还本条款，直接记为子弹券，不查 Wind；
//! 2. 其余的向 Wind 查询（wss `prepaymethod` 筛选 + wset 现金流取计划），结果写回本地缓存，以后不再查；
//! 3. Wind 不可用时按子弹券计算、不写缓存（以后 Wind 可用时会再查），本进程不再尝试 Wind，只警告一次。
//!
//! 批量计算（`Bond::ensure_cached`）会把整批未知的券一次查完，而不是逐只查。
//!
//! 贴现券的应计利息要用发行价，旧版缓存 / 早期下载的贴现券可能没有：同样在读取时向 Wind 批量补上并落盘。

use super::{Amortization, Bond, CouponType};
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

/// Wind 是否已确认不可用（本进程内只尝试一次）
static WIND_UNAVAILABLE: AtomicBool = AtomicBool::new(false);

/// 本进程内已向 Wind 查过、仍无法确定的券（Wind 查不到等），不再重复查询
static UNRESOLVED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

fn is_unresolved(bond: &Bond) -> bool {
    UNRESOLVED
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains(bond.bond_code())
}

fn mark_unresolved(bond: &Bond) {
    UNRESOLVED
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(bond.bond_code().to_string());
}

/// Wind 第一次失败时提示一次，之后本进程不再尝试
fn wind_failed(e: &anyhow::Error, what: &str, bonds: &[&Bond]) {
    if !WIND_UNAVAILABLE.swap(true, Ordering::Relaxed) {
        let sample: Vec<&str> = bonds.iter().take(5).map(|b| b.bond_code()).collect();
        eprintln!(
            "Warning: Wind 不可用（{e:#}），无法确认 {} 只债券（{}{}）{what}。\
             本进程不再尝试 Wind、也不再提示；Wind 可用后重新运行即可自动补全并写入本地缓存。",
            bonds.len(),
            sample.join(", "),
            if bonds.len() > sample.len() {
                " 等"
            } else {
                ""
            },
        );
    }
}

/// 简称里带这些字的券不会有分期还本条款：国债、国开 / 进出 / 农发等政策性金融债
const NO_AMORTIZATION_KEYWORDS: [&str; 4] = ["国债", "国开", "进出", "农发"];

impl Bond {
    /// 还本计划是否已确定（子弹券为 `Some([])`，未知为 `None`）
    #[inline]
    pub fn amortization_known(&self) -> bool {
        self.amortization.is_some()
    }

    /// 不用查条款就能确定没有分期还本的券：非附息券，以及国债、政策性金融债
    pub fn surely_bullet(&self) -> bool {
        self.cp_type != CouponType::CouponBear
            || NO_AMORTIZATION_KEYWORDS
                .iter()
                .any(|k| self.abbr.contains(k))
    }

    /// 贴现券缺发行价时算不了应计利息，要从 Wind 补
    #[inline]
    fn missing_issue_price(&self) -> bool {
        self.cp_type == CouponType::ZeroCoupon && self.issue_price.is_none()
    }

    /// 是否还有读取时需要补全的信息
    #[inline]
    fn incomplete(&self) -> bool {
        self.amortization.is_none() || self.missing_issue_price()
    }
}

/// 补全一批还本计划未知的债券，返回 `(下标, 补全后的债券, 是否来自 Wind)`；仍然未知的不在结果里
fn resolve_amortization(bonds: &[&Bond]) -> Vec<(usize, Bond, bool)> {
    let mut out = Vec::new();
    let mut pending = Vec::new();
    for (i, bond) in bonds.iter().enumerate() {
        if bond.amortization.is_some() {
            continue;
        }
        if bond.surely_bullet() {
            let mut bond = (*bond).clone();
            bond.amortization = Some(Vec::new());
            out.push((i, bond, false));
        } else if !is_unresolved(bond) {
            pending.push(i);
        }
    }
    if pending.is_empty() || WIND_UNAVAILABLE.load(Ordering::Relaxed) {
        return out;
    }
    let query: Vec<&Bond> = pending.iter().map(|&i| bonds[i]).collect();
    match query_wind(&query) {
        Ok(results) => {
            for (&i, schedule) in pending.iter().zip(results) {
                // Wind 查不到该券：保持未知，本进程不再查
                let Some(schedule) = schedule else {
                    mark_unresolved(bonds[i]);
                    continue;
                };
                let mut bond = bonds[i].clone();
                bond.amortization = Some(schedule);
                match bond.validate_amortization() {
                    Ok(()) => out.push((i, bond, true)),
                    Err(e) => {
                        mark_unresolved(&bond);
                        eprintln!(
                            "Warning: invalid amortization schedule from Wind ({e:#}); \
                         bond {} is priced as a bullet bond for now",
                            bond.bond_code()
                        )
                    }
                }
            }
        }
        Err(e) => wind_failed(
            &e,
            "是否带分期还本条款，暂按子弹券计算（国债、政策性金融债不受影响）",
            &query,
        ),
    }
    out
}

/// 补全一批债券缺失的信息：先补还本计划，再给缺发行价的贴现券补发行价。
/// 返回 `(下标, 补全后的债券, 是否来自 Wind)`，没有变化的不在结果里
fn resolve(bonds: &[&Bond]) -> Vec<(usize, Bond, bool)> {
    let mut out = resolve_amortization(bonds);
    let pending: Vec<usize> = (0..bonds.len())
        .filter(|&i| bonds[i].missing_issue_price() && !is_unresolved(bonds[i]))
        .collect();
    if pending.is_empty() || WIND_UNAVAILABLE.load(Ordering::Relaxed) {
        return out;
    }
    let query: Vec<&Bond> = pending.iter().map(|&i| bonds[i]).collect();
    match query_issue_price(&query) {
        Ok(prices) => {
            let slot: HashMap<usize, usize> =
                out.iter().enumerate().map(|(k, r)| (r.0, k)).collect();
            for (&i, price) in pending.iter().zip(prices) {
                let Some(price) = price else {
                    mark_unresolved(bonds[i]);
                    continue;
                };
                match slot.get(&i) {
                    Some(&k) => {
                        out[k].1.issue_price = Some(price);
                        out[k].2 = true;
                    }
                    None => {
                        let mut bond = bonds[i].clone();
                        bond.issue_price = Some(price);
                        out.push((i, bond, true));
                    }
                }
            }
        }
        Err(e) => wind_failed(&e, "的发行价，贴现券暂时无法计算应计利息 / 净价", &query),
    }
    out
}

#[cfg(feature = "download")]
fn query_issue_price(bonds: &[&Bond]) -> Result<Vec<Option<f64>>> {
    let codes: Vec<&str> = bonds.iter().map(|b| b.bond_code()).collect();
    Ok(Bond::download_batch(&codes)?
        .into_iter()
        .map(|r| r.ok().and_then(|b| b.issue_price))
        .collect())
}

#[cfg(not(feature = "download"))]
fn query_issue_price(_bonds: &[&Bond]) -> Result<Vec<Option<f64>>> {
    anyhow::bail!("tea-bond is built without the `download` feature")
}

#[cfg(feature = "download")]
fn query_wind(bonds: &[&Bond]) -> Result<Vec<Option<Vec<Amortization>>>> {
    super::download::wind_amortization(bonds)
}

#[cfg(not(feature = "download"))]
fn query_wind(_bonds: &[&Bond]) -> Result<Vec<Option<Vec<Amortization>>>> {
    anyhow::bail!("tea-bond is built without the `download` feature")
}

/// 单只读取时补全：确定下来的写回内存缓存，来自 Wind 的立即落盘
pub(crate) fn resolve_one(bond: Arc<Bond>) -> Result<Arc<Bond>> {
    let wind_blocked = WIND_UNAVAILABLE.load(Ordering::Relaxed) || is_unresolved(&bond);
    let local_fix = bond.amortization.is_none() && bond.surely_bullet();
    if !bond.incomplete() || (wind_blocked && !local_fix) {
        return Ok(bond);
    }
    match resolve(&[bond.as_ref()]).pop() {
        Some((_, resolved, from_wind)) => {
            resolved.save_disk(from_wind)?;
            Ok(Arc::new(resolved))
        }
        None => Ok(bond),
    }
}

/// 批量补全已缓存的券（一次 Wind 批量查询），结果写回缓存并落盘一次
#[cfg_attr(not(feature = "download"), allow(dead_code))]
pub(crate) fn resolve_cached_amortization(bonds: &[Arc<Bond>]) -> Result<()> {
    let unknown: Vec<&Bond> = bonds
        .iter()
        .map(|b| b.as_ref())
        .filter(|b| b.incomplete())
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    let resolved = resolve(&unknown);
    let flush = resolved.iter().any(|(_, _, from_wind)| *from_wind);
    let last = resolved.len().saturating_sub(1);
    for (k, (_, bond, _)) in resolved.iter().enumerate() {
        bond.save_disk(flush && k == last)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn treasury_and_policy_bank_bonds_are_bullet_without_wind() {
        for abbr in [
            "24附息国债06",
            "24国开10",
            "23进出05",
            "22农发15",
            "25特别国债02",
        ] {
            let bond = Bond {
                abbr: abbr.into(),
                ..Default::default()
            };
            assert!(bond.surely_bullet(), "{abbr}");
            let resolved = resolve_amortization(&[&bond]);
            assert_eq!(resolved.len(), 1);
            assert_eq!(resolved[0].1.amortization, Some(vec![]));
            assert!(!resolved[0].2);
        }
        let local = Bond {
            abbr: "21湖北债150".into(),
            ..Default::default()
        };
        assert!(!local.surely_bullet());
        let zero = Bond {
            abbr: "25贴现".into(),
            cp_type: CouponType::ZeroCoupon,
            ..Default::default()
        };
        assert!(zero.surely_bullet());
    }

    /// 不带 `download` feature 编译时 Wind 不可用: 未知的券保持未知(按子弹券算), 只尝试一次
    #[cfg(not(feature = "download"))]
    #[test]
    fn wind_unavailable_keeps_unknown_and_gives_up_once() {
        let local = Bond {
            bond_code: "2171394.IB".into(),
            abbr: "21湖北债150".into(),
            ..Default::default()
        };
        let treasury = Bond {
            bond_code: "240006.IB".into(),
            abbr: "24附息国债06".into(),
            ..Default::default()
        };
        let resolved = resolve_amortization(&[&local, &treasury]);
        assert_eq!(resolved.len(), 1, "only the treasury is resolved");
        assert_eq!(resolved[0].0, 1);
        assert!(WIND_UNAVAILABLE.load(Ordering::Relaxed));
        // 之后不再尝试 Wind, 直接按未知返回
        let again = resolve_one(Arc::new(local.clone())).unwrap();
        assert!(again.amortization.is_none());
        assert!(!again.is_amortizing());
        // 缺发行价的贴现券: 还本计划照样本地补全, 发行价留空等 Wind 可用时再补
        let bill = Bond {
            bond_code: "259960.IB".into(),
            cp_type: CouponType::ZeroCoupon,
            ..Default::default()
        };
        let bill = resolve_one(Arc::new(bill)).unwrap();
        assert_eq!(bill.amortization, Some(vec![]));
        assert!(bill.issue_price.is_none());
    }
}
