use super::default_dir;
use crate::{SmallStr, bond::Bond};
use anyhow::{Context, Result};
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};

pub type BondMapType = HashMap<SmallStr, Arc<Bond>>;

/// 全量债券数据的内存映射，按需加载。
/// 通过 `BONDS_INFO_MAP` 控制序列化文件路径，未设置时使用 `~/.tea-bond/bonds_info.map`。
///
/// bincode 只按字段顺序编码，`Bond` 增删字段后旧文件就读不出来了。所以每次改 `Bond` 的
/// 字段都要换一个文件名（[`map_path`]），并在 [`load_legacy`] 里保留上一版的读取逻辑；
/// 旧文件只读不写，没升级的程序（如 Excel 的 xl_bond）仍按旧格式读写旧文件，互不干扰。
pub(crate) static BOND_MAP: LazyLock<Mutex<Option<BondMapType>>> =
    LazyLock::new(|| Mutex::new(None));

/// 旧版（无 `amortization` 字段）的映射文件路径
fn legacy_map_path() -> PathBuf {
    std::env::var_os("BONDS_INFO_MAP")
        .map(PathBuf::from)
        .unwrap_or_else(|| default_dir().join("bonds_info.map"))
}

/// 当前格式（v2：带还本计划）的映射文件路径，如 `bonds_info.v2.map`
fn map_path() -> PathBuf {
    legacy_map_path().with_extension("v2.map")
}

/// v1 映射文件中的 `Bond`：字段与顺序必须和引入 `amortization` 之前的 `Bond` 完全一致
#[derive(serde::Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
struct BondV1 {
    bond_code: SmallStr,
    mkt: crate::bond::Market,
    abbr: SmallStr,
    par_value: f64,
    cp_type: crate::bond::CouponType,
    interest_type: crate::bond::InterestType,
    cp_rate: f64,
    base_rate: Option<f64>,
    rate_spread: Option<f64>,
    inst_freq: i32,
    #[serde(deserialize_with = "crate::bond::impl_traits::deserialize_date")]
    #[cfg_attr(test, serde(serialize_with = "crate::bond::impl_traits::serialize_date"))]
    carry_date: chrono::NaiveDate,
    #[serde(deserialize_with = "crate::bond::impl_traits::deserialize_date")]
    #[cfg_attr(test, serde(serialize_with = "crate::bond::impl_traits::serialize_date"))]
    maturity_date: chrono::NaiveDate,
    day_count: crate::bond::BondDayCount,
    issue_price: Option<f64>,
}

impl From<BondV1> for Bond {
    fn from(b: BondV1) -> Self {
        Bond {
            bond_code: b.bond_code,
            mkt: b.mkt,
            abbr: b.abbr,
            par_value: b.par_value,
            cp_type: b.cp_type,
            interest_type: b.interest_type,
            cp_rate: b.cp_rate,
            base_rate: b.base_rate,
            rate_spread: b.rate_spread,
            inst_freq: b.inst_freq,
            carry_date: b.carry_date,
            maturity_date: b.maturity_date,
            day_count: b.day_count,
            issue_price: b.issue_price,
            amortization: None,
        }
    }
}

/// 读旧版映射文件并转成当前的 `Bond`
fn load_legacy(path: &Path) -> Result<BondMapType> {
    let file = File::open(path).with_context(|| format!("Open legacy bond map at {:?}", path))?;
    let mut reader = BufReader::new(file);
    let cfg = bincode::config::standard();
    let map: HashMap<SmallStr, BondV1> = bincode::serde::decode_from_std_read(&mut reader, cfg)
        .context("Deserialize legacy bond map with bincode")?;
    Ok(map
        .into_iter()
        .map(|(k, v)| (k, Arc::new(Bond::from(v))))
        .collect())
}

fn normalize_code(code: &str) -> SmallStr {
    if code.contains('.') {
        code.into()
    } else {
        format!("{code}.IB").into()
    }
}

fn load_from_disk(path: &Path) -> Result<HashMap<SmallStr, Arc<Bond>>> {
    let file = File::open(path).with_context(|| format!("Open bond map at {:?}", path))?;
    let mut reader = BufReader::new(file);
    let cfg = bincode::config::standard();
    bincode::serde::decode_from_std_read(&mut reader, cfg)
        .context("Deserialize bond map with bincode")
}

fn flush_to_disk(path: &Path, map: &HashMap<SmallStr, Arc<Bond>>) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("Create parent dir for bond map at {:?}", path))?;
    }
    let file = File::create(path).with_context(|| format!("Create bond map at {:?}", path))?;
    let mut writer = BufWriter::new(file);
    let cfg = bincode::config::standard();
    bincode::serde::encode_into_std_write(map, &mut writer, cfg).context("Serialize bond map")?;
    writer.flush().context("Flush bond map writer")
}

fn ensure_loaded() {
    let mut guard = BOND_MAP.lock();
    if guard.is_some() {
        return;
    }
    let path = map_path();
    let map = if path.exists() {
        load_from_disk(&path).ok()
    } else {
        // 还没有新格式文件：从旧文件迁移，下次落盘时写成新格式
        load_legacy(&legacy_map_path()).ok()
    };
    *guard = Some(map.unwrap_or_default());
}

/// Clears the global bond cache (`BOND_MAP`), freeing all cached bonds.
#[inline]
pub fn free_bond_map() {
    let mut guard = BOND_MAP.lock();
    if let Some(s) = guard.as_mut() {
        s.clear();
    }
}

impl Bond {
    /// 从内存/磁盘映射读取债券；首次调用会尝试从磁盘加载。
    pub fn read_disk(code: &str) -> Result<Arc<Self>> {
        ensure_loaded();
        let normalized = normalize_code(code);
        let guard = BOND_MAP.lock();
        let map = guard.as_ref().expect("bond map should be initialized");
        map.get(normalized.as_str())
            .cloned()
            .with_context(|| format!("Bond {} not found in disk map", normalized))
    }

    /// 写入/更新内存映射；`flush_all` 为 true 时同步落盘。
    ///
    /// 还本计划未知（`None`）的不会覆盖缓存里已确定的还本计划：Wind SQL / duckdb / 旧 json
    /// 都不带还本计划，重新导入基础信息时不能把已经补全的计划冲掉。
    pub fn save_disk(&self, flush_all: bool) -> Result<()> {
        ensure_loaded();
        let mut guard = BOND_MAP.lock();
        let map = guard.as_mut().expect("bond map should be initialized");
        let mut bond = self.clone();
        if bond.amortization.is_none() {
            bond.amortization = map
                .get(self.bond_code())
                .and_then(|old| old.amortization.clone());
        }
        map.insert(self.bond_code().into(), Arc::new(bond));
        if flush_all {
            let path = map_path();
            flush_to_disk(&path, map)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bond::Amortization;
    use chrono::NaiveDate;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("tea_bond_{}_{}", std::process::id(), name))
    }

    #[test]
    fn legacy_map_is_migrated() {
        let d = |y, m, dd| NaiveDate::from_ymd_opt(y, m, dd).unwrap();
        let v1 = BondV1 {
            bond_code: "240012.IB".into(),
            mkt: crate::bond::Market::IB,
            abbr: "24附息国债12".into(),
            par_value: 60.0,
            cp_type: crate::bond::CouponType::CouponBear,
            interest_type: crate::bond::InterestType::Fixed,
            cp_rate: 0.0167,
            base_rate: None,
            rate_spread: None,
            inst_freq: 1,
            carry_date: d(2024, 6, 15),
            maturity_date: d(2026, 6, 15),
            day_count: crate::bond::BondDayCount::ActAct,
            issue_price: Some(99.5),
        };
        let mut legacy = HashMap::new();
        legacy.insert(SmallStr::from("240012.IB"), v1);
        let path = temp_path("legacy.map");
        let cfg = bincode::config::standard();
        let bytes = bincode::serde::encode_to_vec(&legacy, cfg).unwrap();
        std::fs::write(&path, bytes).unwrap();

        let map = load_legacy(&path).unwrap();
        let bond = map.get("240012.IB").unwrap();
        assert_eq!(bond.par_value, 60.0);
        assert_eq!(bond.issue_price, Some(99.5));
        assert_eq!(bond.maturity_date, d(2026, 6, 15));
        assert!(bond.amortization.is_none());
        // 新格式不能被当成旧格式读
        assert!(load_from_disk(&path).is_err() || load_from_disk(&path).unwrap().is_empty());

        // 新格式带还本计划往返
        let mut bond = (**bond).clone();
        bond.amortization = Some(vec![
            Amortization::new(d(2025, 6, 15), 40.),
            Amortization::new(d(2026, 6, 15), 60.),
        ]);
        let mut new_map: BondMapType = HashMap::new();
        new_map.insert("240012.IB".into(), Arc::new(bond));
        let new_path = temp_path("v2.map");
        flush_to_disk(&new_path, &new_map).unwrap();
        let back = load_from_disk(&new_path).unwrap();
        assert_eq!(
            back.get("240012.IB").unwrap().amortization.as_ref().unwrap()[1],
            Amortization::new(d(2026, 6, 15), 60.)
        );
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(new_path);
    }
}
