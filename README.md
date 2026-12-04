# Tea-Bond
[![PyPI](https://img.shields.io/pypi/v/tea-bond)](https://pypi.org/project/tea-bond)
[![License](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Tea-Bond 是一个高性能的 Rust 债券计算库，专门用于中国债券市场的量化分析。提供完整的债券定价、收益率计算、期现套利分析等功能，同时支持 Python 绑定。

## 🚀 主要特性

### 债券计算功能
- **债券基本计算**: 收益率(YTM)、久期、应计利息、净价/全价转换
- **批量计算**: 高效的向量化计算支持

### 期货相关功能
- **转换因子计算**: 基于中金所标准的转换因子计算
- **交割日计算**: 自动计算期货合约的最后交易日和交割日
- **可交割券判断**: 判断债券是否符合期货交割标准

### 期现套利分析
- **基差计算**: 债券净价与期货价格的基差分析
- **净基差(BNOC)**: 扣除持有成本后的净基差
- **隐含回购利率(IRR)**: 期现套利的隐含融资成本
- **持有收益(Carry)**: 持有期间的收益分析

### 批量计算

* 支持通过Polars Expr计算相关指标
* 支持在Numba NoPython下使用


### 盈亏计算

- **实时盈亏**: 债券交易的实时盈亏计算
- **历史盈亏**: 基于历史交易数据的盈亏分析

## 📦 项目结构

```
tea-bond/
├── tea-bond/          # 核心债券计算库
├── tea-calendar/      # 交易日历库
├── pybond/           # Python 绑定库
```

## 🛠 安装

### Rust 依赖
```toml
[dependencies]
tea-bond = { git = "https://github.com/teamon9161/tea-bond.git", branch="master"}
```

### Python 安装
```bash
pip install tea-bond
```

## 📖 使用示例

### Python 示例

#### 基本债券计算

```python
from pybond import Bond

# 创建债券对象
bond = Bond(240215)
trade_date = "2025-02-03"
# 计算应计利息
accrued_interest = bond.accrued_interest(trade_date)
print(f"应计利息: {accrued_interest:.6f}")

# 根据收益率计算价格
ytm = 0.02115
clean_price = bond.clean_price(trade_date, ytm)
dirty_price = bond.dirty_price(trade_date, ytm)
print(f"净价: {clean_price:.6f}")
print(f"全价: {dirty_price:.6f}")
```

#### 分期还本券

地方债（尤其专项债）常见“存续期第 X～Y 年每年偿还 Z% 本金”。给 `Bond` 设置还本计划后，
全价、净价、应计利息、YTM、久期、现金流都按计划计算；没有还本计划的券仍按子弹券处理，结果与以前逐位一致。

```python
from datetime import date
from pybond import Bond

bond = Bond("2671117.IB")  # 26湖北债73：第 11～20 年每年偿还 10%
# principal 是每 100 元**原始**面值偿还的本金；计划要完整（含已还部分和到期日那笔），合计 100
bond.amortization = [(date(y, 9, 8), 10.0) for y in range(2037, 2047)]
bond.save()  # 写回 json 和本地缓存

d = date(2026, 12, 3)
bond.clean_price(0.02127, d)   # 101.1993，中债 101.1988
bond.duration(0.02127, d)      # 12.780，中债 12.7826
bond.wal(d)                    # 加权平均剩余期限 15.26 年（子弹券等于 remain_year）
bond.remain_principal(d)       # 剩余本金（每 100 元原始面值）
bond.cash_flows(d)             # [(支付日, 利息, 本金), ...]
```

- 报价口径与中债一致：价格按**每 100 元原始面值**计，已还过一部分本金的券，全价约等于剩余本金
  （剩余本金 40 的券全价约 41，不是约 100）。
- 每期利息 = 票面利率 × 该期期初剩余本金 / 年付息次数；应计利息也按当期期初剩余本金计算。
- 有还本计划时剩余本金由计划推出，`par_value`（Wind `latestpar`）不参与定价。
- `cash_flows(d)` 仅返回名义支付日晚于 `d` 的现金流，到期或已全部还清时返回 `[]`。
  一次还本付息券在到期日支付整个存续期利息；子弹券 `wal(d)` 直接返回 `remain_year(d)`。
- 分期还本 PnL 沿用兑付日次日入账的约定，资金成本从入账日起减少本金占用；
  跳过还本日的稀疏记录也按这一口径结转。同一计息期的现金流会缓存复用。
- 批量路径自动生效：`pybond.pl.Bonds` / `pybond.pd.Bonds` 的 `clean_price`、`duration` 等不用改，另有 `Bonds.wal(date)`、`Bonds.remain_principal(date)`、`Bonds.is_amortizing()`。
- 批量导入：`pybond.update_info(df)` 支持可选列 `amortization`（json 字符串或 `List[Struct{date, principal}]`）；
  `Bond.from_json` 也认 `amortization` 字段（结果只含传入的字段，不读也不写缓存，需要时调 `save`）。直接手改 `bonds_info/*.json` 后要调
  `pybond.pybond.reload_bond_json(code)`，否则本地缓存里的旧数据优先。
- **还本计划自动补全，一般不用手动设置**。`amortization` 有三态：`None` 未知、`[]` 子弹券、计划列表。
  读取债券（`Bond(code)`、`pl.Bonds` / `pd.Bonds` 等批量接口）时，未知的会自动补全：
  国债、政策性金融债和非附息券直接记为子弹券；其余用 Wind 的 `prepaymethod` 筛选，
  有提前还本条款的再从 `wset cashflow` 取还本计划，结果写入本地缓存，以后不再查。
  批量接口一次批量查询；Wind 不可用时按子弹券计算，整个进程只警告一次。
  旧版缓存迁移来的、Wind SQL 导入的券都会这样自动补全，不需要重新下载。

#### 债券信息下载与批量预热

```python
from pybond import Bond

bond = Bond.download("240012.IB")                  # 强制刷新，返回债券对象
bonds = Bond.download(["240012.IB", "2671117.IB"])
bonds = Bond.download(["240012.IB", "2671117.IB"], source="wind", save=False)
```

- `Bond.download(code)` 返回单个对象，`Bond.download([code, ...])` 返回列表（单元素列表也返回列表，空列表返回 `[]`）。
- 默认先走 Rust Wind，连接 / 请求失败时，Python 环境会自动尝试 WindPy；macOS 直接走 WindPy。
  两条路径共用 Rust 字段映射与还本计划校验，统一 `cp_rate`、`latestpar`、发行价、计息基准与零息券口径。
- 新券的基础信息与 `prepaymethod` 合并在一次 `wss` 中；具体分期还本日期 / 金额取自 `wset("cashflow")`，
  只对带提前还本条款的券额外查询。缓存中已有基础信息、但计划未知的券只补条款 / 计划，不重下基础信息。
- 批量下载去重后每 1000 只发一次 `wss`；传列表时 `download` 按输入顺序返回，重复代码也保留在返回值中。
  还本计划仍逐券查询。JSON 与内存缓存同步更新，整批只刷新一次磁盘映射。
- `source="wind"` 指定 WindPy；若所有自动下载（含 Polars 批量计算）都只能走 WindPy，
  在计算前设置 `os.environ["PYBOND_WIND_SOURCE"] = "wind"`，可跳过 Rust 连接尝试。
- `save=False` 返回对象并刷新进程内缓存，不写 JSON / 映射文件。还本计划下载失败保持 `None` 并警告，
  不会把失败固化为“已确认子弹券”。

#### 期现套利分析

```python
from pybond import TfEvaluator
from datetime import date

# 创建期现套利评估器
evaluator = TfEvaluator(
    "T2409",
    bond,
    date=date(2024, 8, 12),
    future_price=102.10
    bond_ytm=0.02115,
    capital_rate=0.019
)

# 计算指标

print(f"转换因子: {evaluator.cf:.4f}")
print(f"基差: {evaluator.basis_spread:.6f}")
print(f"净基差: {evaluator.net_basis_spread:.6f}")
print(f"隐含回购利率: {evaluator.irr:.6f}")
print(f"持有收益: {evaluator.carry:.6f}")

```

### Rust 示例

#### 基本债券计算
```rust
use tea_bond::*;
use chrono::NaiveDate;

// 创建债券对象
let bond = Bond {
    bond_code: "240006.IB".into(),
    mkt: Market::IB,
    par_value: 100.0,
    cp_type: CouponType::CouponBear,
    interest_type: InterestType::Fixed,
    cp_rate: 0.0228,
    inst_freq: 1,
    carry_date: NaiveDate::from_ymd_opt(2024, 3, 25).unwrap(),
    maturity_date: NaiveDate::from_ymd_opt(2031, 3, 25).unwrap(),
    day_count: BondDayCount::ActAct,
    ..Default::default()
};

let trade_date = NaiveDate::from_ymd_opt(2024, 8, 12).unwrap();

// 计算应计利息
let accrued_interest = bond.calc_accrued_interest(trade_date).unwrap();
println!("应计利息: {:.6}", accrued_interest);

// 根据收益率计算价格
let ytm = 0.02115;
let clean_price = bond.calc_clean_price_with_ytm(trade_date, ytm).unwrap();
let dirty_price = bond.calc_dirty_price_with_ytm(trade_date, ytm).unwrap();
println!("净价: {:.6}", clean_price);
println!("全价: {:.6}", dirty_price);

// 计算久期
let duration = bond.calc_duration(trade_date, ytm).unwrap();
println!("修正久期: {:.6}", duration);
```

#### 期现套利分析
```rust
use tea_bond::*;
use chrono::NaiveDate;

// 创建期现套利评估器
let mut evaluator = TfEvaluator {
    date: NaiveDate::from_ymd_opt(2024, 8, 12).unwrap(),
    future: FuturePrice {
        future: Future::new("T2409").into(),
        price: 105.5,
    },
    bond: BondYtm {
        bond: bond.into(),
        ytm: 0.02115,
    },
    capital_rate: 0.019,
    ..Default::default()
};

// 计算所有指标
let result = evaluator.calc_all().unwrap();

println!("转换因子: {:.4}", result.cf.unwrap());
println!("基差: {:.6}", result.basis_spread.unwrap());
println!("净基差: {:.6}", result.net_basis_spread.unwrap());
println!("隐含回购利率: {:.6}", result.irr.unwrap());
println!("持有收益: {:.6}", result.carry.unwrap());
```

## 📊 支持的计算指标

### 债券基本指标
- **收益率(YTM)**: 到期收益率计算
- **久期**: 修正久期和麦考利久期
- **应计利息**: 基于不同计息规则的应计利息
- **净价/全价**: 债券净价和全价的相互转换
- **分期还本**: 按还本计划生成现金流，计算价格、久期、加权平均剩余期限(WAL)
- **估值口径**: 对齐中债估值实测口径（末期单利、零息、利随本清、银行间兑付日历等），详见 [doc/valuation.md](doc/valuation.md)

### 期现套利指标
- **基差(Basis)**: `债券净价 - 期货价格 × 转换因子`
- **持有收益(Carry)**: `(交割日应计利息 - 交易日应计利息 + 期间付息) + 资金成本`
- **净基差(BNOC)**: `基差 - 持有收益`
- **隐含回购利率(IRR)**: `(发票价格 + 期间付息 - 债券全价) / (债券全价 × 剩余天数/365 - 加权平均期间付息)`
- **期现利差**: `发票价格 - 债券全价 + 期间付息`

### 转换因子计算
基于中金所标准的转换因子计算公式：
```
CF = (c/f + c/r + (1-c/r)/(1+r/f)^(n-1)) / (1+r/f)^(x*f/12) - (1-x*f/12)*c/f
```
其中：
- `r`: 虚拟券票面利率(3%)
- `c`: 可交割债券票面利率  
- `f`: 年付息次数
- `n`: 剩余付息次数
- `x`: 交割月到下一付息月的月份数

## 🔧 功能特性

### 高性能计算
- 使用 Rust 编写，提供卓越的计算性能
- 支持批量计算和向量化操作
- 内存安全和零成本抽象

### 完整的日历支持
- 上交所、中金所(CFFEX)交易日历
- 银行间市场交易日历
- 自动处理节假日和调休

### Python 集成
- 提供完整的 Python 绑定
- 支持 NumPy 和 Pandas 数据结构
- 支持Numba nopython模式
- 易于集成到现有的 Python 量化框架

## 🔍 API 文档

### 主要类型

#### Bond
债券基本信息和计算功能
```rust
pub struct Bond {
    pub bond_code: SmallStr,
    pub mkt: Market,
    pub par_value: f64,
    pub cp_type: CouponType,
    pub interest_type: InterestType,
    pub cp_rate: f64,
    pub inst_freq: i32,
    pub carry_date: NaiveDate,
    pub maturity_date: NaiveDate,
    pub day_count: BondDayCount,
    /// 还本计划(每 100 元原始面值偿还的本金), None 为子弹券
    pub amortization: Option<Vec<Amortization>>,
    // ...
}
```

`bond.cash_flows(date)` 生成估值日之后的现金流，子弹券和分期还本券共用这一个函数，所有定价指标都基于它。

#### Future
期货合约信息
```rust
pub struct Future {
    pub code: SmallStr,
    pub market: Option<SmallStr>,
}
```

#### TfEvaluator
期现套利评估器
```rust
pub struct TfEvaluator {
    pub date: NaiveDate,
    pub future: FuturePrice,
    pub bond: BondYtm,
    pub capital_rate: f64,
    pub reinvest_rate: Option<f64>,
    // ...
}
```

## 🧪 测试

运行测试：
```bash
# Rust 测试
cargo test

# Python 测试
cd pybond && python -m pytest
```

## 📋 系统要求

- Rust 1.70+ (对于 Rust 开发)
- Python 3.8+ (对于 Python 绑定)

## 🤝 贡献

欢迎提交 Issue 和 Pull Request！

## 📄 许可证

本项目使用 MIT 许可证。详见 [LICENSE](LICENSE) 文件。

## 🙏 致谢

- 感谢中金所提供的转换因子计算公式
- 参考文献：徐亮《国债期货投资策略与实务》

---

**注意**: 本库仅用于学术研究和教育目的，不构成投资建议。使用本库进行实际交易的风险由用户自行承担。
