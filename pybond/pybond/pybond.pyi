from datetime import date
from pathlib import Path
from typing import overload

class Bond:
    """A class representing a bond instrument."""

    def __init__(self, code: str | int, path: str | Path | None = None) -> None:
        """
        Create a new Bond instance.

        Args:
            code: Bond code
            path: Path to directory containing bond data. Defaults to None

        Raises:
            ValueError: If bond data cannot be read or parsed
        """

    @staticmethod
    @overload
    def download(code: str | int, path: str | Path | None = None, source: str | None = None, save: bool = True) -> Bond: ...
    @staticmethod
    @overload
    def download(code: list[str | int], path: str | Path | None = None, source: str | None = None, save: bool = True) -> list[Bond]: ...

    @classmethod
    def from_json(cls, data: str) -> Bond:
        """Build a bond from bond-info JSON (same fields as the cached json files)."""
    def copy(self) -> Bond: ...
    @property
    def code(self) -> str:
        """债券代码, 不包含交易所后缀"""

    @property
    def full_code(self) -> str:
        """债券代码, 包含交易所后缀"""

    @property
    def market(self) -> str:
        """债券市场"""

    @property
    def abbr(self) -> str:
        """债券简称"""

    @property
    def name(self) -> str:
        """债券名称 (alias for abbr)"""

    @property
    def par_value(self) -> float:
        """债券面值"""

    @property
    def coupon_type(self) -> str:
        """息票品种"""

    @property
    def interest_type(self) -> str:
        """息票利率类型"""

    @property
    def coupon_rate(self) -> float:
        """票面利率, 浮动付息债券仅表示发行时票面利率"""

    @property
    def cp_rate(self) -> float:
        """票面利率, 浮动付息债券仅表示发行时票面利率"""

    @property
    def base_rate(self) -> float | None:
        """基准利率, 浮动付息债券适用"""

    @property
    def rate_spread(self) -> float | None:
        """固定利差, 浮动付息债券适用"""

    @property
    def inst_freq(self) -> int:
        """年付息次数"""

    @property
    def carry_date(self) -> date:
        """起息日"""

    @property
    def maturity_date(self) -> date:
        """到期日"""

    @property
    def day_count(self) -> str:
        """计息基准"""

    @property
    def issue_price(self) -> float | None:
        """发行价"""

    @property
    def amortization(self) -> list[tuple[date, float]] | None:
        """
        还本计划: 分期还本券为 [(还本日, 每 100 元原始面值偿还的本金), ...], 子弹券为 [], 未知为 None

        计划需完整(含已偿还部分), 合计 100。有还本计划时 par_value 不参与定价。
        通过 Bond(code) / 批量接口读取时, 未知的会自动补全: 国债、政策性金融债直接记为子弹券,
        其余从 Wind 查询(wss prepaymethod + wset cashflow)并写入本地缓存; Wind 不可用时按子弹券计算并警告一次。
        设置时接受 None(未知), [](子弹券), [(date, principal), ...] 或 [{"date": ..., "principal": ...}, ...],
        date 可以是 datetime.date 或 "YYYY-MM-DD"。
        """

    @amortization.setter
    def amortization(
        self, schedule: list[tuple[date | str, float]] | list[dict] | None
    ) -> None: ...
    @property
    def is_amortizing(self) -> bool:
        """是否为分期还本券(带还本计划)"""

    def cash_flows(self, date: date | str) -> list[tuple[date, float, float]]:
        """
        估值日之后的未来现金流 [(支付日, 利息, 本金), ...], 每 100 元原始面值

        估值日当天支付的现金流不包含在内。每期利息 = 票面利率 × 期初剩余本金 / 年付息次数。
        """

    def wal(self, date: date | str) -> float:
        """加权平均剩余期限(年, 按本金加权); 子弹券等于 remain_year"""

    def remain_principal(self, date: date | str) -> float:
        """估值日剩余本金(每 100 元原始面值); 子弹券返回 par_value"""

    def is_zero_coupon(self) -> bool:
        """是否为零息债券"""

    def remain_year(self, date: date | None = None) -> float:
        """剩余年数"""

    def issue_year(self) -> int:
        """发行年数"""

    @property
    def get_coupon(self) -> float:
        """
        获取区间付息(单个付息周期的利息金额)

        区间付息 = 票面利率 * 面值 / 年付息次数
        """

    @property
    def last_cp_year_days(self) -> int:
        """最后一个计息年度的天数"""

    def nearest_cp_date(self, date: date) -> tuple[date, date]:
        """获取上一付息日和下一付息日"""

    def remain_cp_num(self, date: date, next_cp_date: date | None = None) -> int:
        """剩余的付息次数"""

    def remain_cp_num_until(
        self, date: date, until_date: date, next_cp_date: date | None = None
    ) -> int:
        """剩余的付息次数直到指定日期"""

    def remain_cp_dates_until(
        self, date: date, until_date: date, next_cp_date: date | None = None
    ) -> list[date]:
        """剩余的付息日期列表"""

    def calc_ytm_with_price(
        self,
        dirty_price: float,
        date: date,
        cp_dates: tuple[date, date] | None = None,
        remain_cp_num: int | None = None,
    ) -> float:
        """通过债券全价计算ytm"""

class Future:
    """A class representing a treasury futures contract."""

    def __init__(self, code: str) -> None:
        """
        Create a new Future instance.

        Args:
            code: Future contract code
        """

    def copy(self) -> Future: ...
    def is_deliverable(
        self,
        bond: Bond | str,
        delivery_date: date | None = None,
    ) -> bool:
        """
        判断债券是否为可交割券

        条件: 固定利率附息债券; 发行期限与合约到期月份首日剩余期限(实际天数/365, 按合约套用当时的规则);
        交割月首日到最后交割日后第 11 个银行间工作日(含)之间不付息。
        结果是中金所名单的超集。要和名单一致, 调用方需另外筛选(Bond 里没有这些数据):
        - 银行间、上交所、深交所三个市场同时上市(定向特别国债不满足): 按 Wind b_info_fullname
          归并同一只券的 .IB/.SH/.SZ 代码, 三个都有才算;
        - 最后交易日(含)之前已上市: Wind b_info_listdate <= self.last_trading_date()。
        补上后仍有已知例外: 010007.IB、030003.IB 从未入选; 2400101.IB 不在 T2409, 2500101.IB 不在 T2512(银行间已上市, 推测交易所上市晚于最后交易日)。
        已公布合约的权威名单用 duck_ext 的 da.get_deliverable_bonds。

        Args:
            bond: Bond 对象或债券代码
            delivery_date: 可以传入已计算过的期货配对缴款日避免重复计算
        """

    def last_trading_date(self) -> date:
        """
        计算期货合约的最后交易日

        合约到期月份的第二个星期五, 遇法定假日顺延
        """

    def deliver_date(self) -> date:
        """
        获取期货合约的配对缴款日

        交割日为3天,其中第2天为缴款日,即最后交易日的第2个交易日
        """

    def last_delivery_date(self) -> date:
        """获取期货合约的最后交割日(最后交易日后第3个交易日)"""

    def first_trading_date(self) -> date:
        """
        获取期货合约的首个交易日

        对于首批上市合约,返回该品种的上市日期;
        对于后续合约,返回前3季度合约最后交易日的下一个交易日
        """

    def trading_window(self) -> tuple[date, date]:
        """
        获取期货合约的交易区间

        返回 (首个交易日, 最后交易日)
        """

    def code(self) -> str:
        """期货代码"""

    def market(self) -> str | None:
        """期货市场"""

    def next_future(self) -> Future:
        """获取下一季月合约"""

    def prev_future(self) -> Future:
        """获取上一季月合约"""

    @staticmethod
    def trading_futures(
        start: date,
        end: date | None = None,
        future_type: str | None = None,
    ) -> list[str]:
        """获取指定时间段内有交易的期货合约列表"""

    def future_type(self) -> str:
        """获取期货合约的类型"""

class TfEvaluator:
    """A class for evaluating treasury futures."""

    def __init__(
        self,
        future: Future | str,
        bond: Bond | str | int,
        date: date | str | None = None,
        future_price: float = float("nan"),
        bond_ytm: float = float("nan"),
        capital_rate: float = float("nan"),
        reinvest_rate: float | None = None,
    ) -> None: ...
    def copy(self) -> TfEvaluator: ...
    def date(self) -> date:
        """获取计算日期"""

    @property
    def bond_code(self) -> str:
        """获取债券代码"""

    @property
    def bond_ytm(self) -> float:
        """获取债券收益率"""

    @property
    def future(self) -> str:
        """获取期货代码"""

    @property
    def future_price(self) -> float:
        """获取期货价格"""

    @property
    def deliverable(self) -> bool:
        """判断债券是否是期货的可交割券"""

    def with_deliver_date(self) -> TfEvaluator:
        """计算期货配对缴款日"""

    def with_nearest_cp_dates(self) -> TfEvaluator:
        """计算前一付息日和下一付息日"""

    def with_deliver_cp_dates(self) -> TfEvaluator:
        """计算交割日的前一付息日和下一付息日"""

    def with_remain_days_to_deliver(self) -> TfEvaluator:
        """计算到交割的剩余天数"""

    def with_remain_cp_num(self) -> TfEvaluator:
        """计算剩余付息次数"""

    def with_accrued_interest(self) -> TfEvaluator:
        """计算应计利息"""

    def with_dirty_price(self) -> TfEvaluator:
        """计算债券全价"""

    def with_clean_price(self) -> TfEvaluator:
        """计算债券净价"""

    def with_duration(self) -> TfEvaluator:
        """计算修正久期"""

    def with_cf(self) -> TfEvaluator:
        """计算转换因子"""

    def with_basis_spread(self) -> TfEvaluator:
        """计算基差"""

    def with_deliver_accrued_interest(self) -> TfEvaluator:
        """
        计算国债期货交割应计利息

        国债期货交割应计利息=区间付息* (国债期货交割缴款日 - 国债期货交割前一付息日) / (国债期货交割下一付息日 - 国债期货交割前一付息日)

        按中金所发布公式, 计算结果四舍五入至小数点后7位
        """

    def with_future_dirty_price(self) -> TfEvaluator:
        """计算期货全价(发票价格)"""

    def with_remain_cp_to_deliver(self) -> TfEvaluator:
        """计算期间付息"""

    def with_deliver_cost(self) -> TfEvaluator:
        """
        计算交割成本

        交割成本=债券全价-期间��息
        """

    def with_f_b_spread(self) -> TfEvaluator:
        """计算期现价差"""

    def with_carry(self) -> TfEvaluator:
        """
        计算持有收益

        持有收益 = (交割日应计-交易日应计 + 期间付息) + 资金成本率*(加权平均期间付息-债券全价*剩余天数/365)
        """

    def with_net_basis_spread(self) -> TfEvaluator:
        """
        计算净基差

        净基差=基差-持有收益
        """

    def with_irr(self) -> TfEvaluator:
        """计算内部收益率IRR"""

    def with_future_ytm(self, use_deliver_date: bool = True) -> TfEvaluator:
        """计算期货隐含收益率"""

    def calc_all(self) -> TfEvaluator:
        """计算所有指标"""

    def update(
        self,
        future_price: float | None = None,
        bond_ytm: float | None = None,
        date: date | None = None,
        future: Future | str | None = None,
        bond: Bond | str | int | None = None,
        capital_rate: float | None = None,
        reinvest_rate: float | None = None,
    ) -> TfEvaluator:
        """
        根据新的日期、债券和期货信息更新评估器

        此函数会根据输入的新信息更新评估器的各个字段,
        并根据变化情况决定是否保留原有的计算结果。
        当输入的参数为None时, 会沿用原始评估器中的值。
        """

    @property
    def accrued_interest(self) -> float:
        """应计利息, 如果未计算会自动计算后返回"""

    @property
    def deliver_accrued_interest(self) -> float:
        """国债期货交割应计利息, 如果未计算会自动计算后返回"""

    @property
    def cf(self) -> float:
        """转换因子, 如果未计算会自动计算后返回"""

    @property
    def dirty_price(self) -> float:
        """债券全价, 如果未计算会自动计算后返回"""

    @property
    def clean_price(self) -> float:
        """债券净价, 如果未计算会自动计算后返回"""

    @property
    def future_dirty_price(self) -> float:
        """期货全价, 如果未计算会自动计算后返回"""

    @property
    def deliver_cost(self) -> float:
        """交割成本, 如果未计算会自动计算后返回"""

    @property
    def basis_spread(self) -> float:
        """基差, 如果未计算会自动计算后返回"""

    @property
    def f_b_spread(self) -> float:
        """期现价差, 如果未计算会自动计算后返回"""

    @property
    def carry(self) -> float:
        """持有收益, 如果未计算会自动计算后返回"""

    @property
    def net_basis_spread(self) -> float:
        """净基差, 如果未计算会自动计算后返回"""

    @property
    def duration(self) -> float:
        """修正久期, 如果未计算会自动计算后返回"""

    @property
    def irr(self) -> float:
        """内部收益率, 如果未计算会自动计算后返回"""

    @property
    def deliver_date(self) -> date:
        """期货配对缴款日, 如果未计算会自动计算后返回"""

    @property
    def cp_dates(self) -> tuple[date, date] | None:
        """前一付息日和下一付息日, 如果未计算会自动计算后返回"""

    @property
    def deliver_cp_dates(self) -> tuple[date, date]:
        """期货交割日的前一付息日和下一付息日, 如果未计算会自动计算后返回"""

    @property
    def remain_cp_num(self) -> int | None:
        """债券剩余付息次数, 如果未计算会自动计算后返回"""

    @property
    def remain_cp_to_deliver(self) -> float:
        """到交割的期间付息, 如果未计算会自动计算后返回"""

    @property
    def remain_cp_to_deliver_wm(self) -> float:
        """加权平均到交割的期间付息, 如果未计算会自动计算后返回"""

    def future_ytm(self, use_deliver_date: bool = True) -> float:
        """期货隐含收益率, 如果未计算会自动计算后返回"""

    def dv01(self) -> float:
        """计算DV01"""

    def future_dv01(
        self, ctd_bond: Bond | str | int | None = None, ctd_ytm: float = float("nan")
    ) -> float:
        """
        计算期货DV01

        Args:
            ctd_bond: CTD债券代码, 如果为None则使用当前债券
            ctd_ytm: CTD债券收益率
        """

    def neutral_cf(self, ctd_bond: Bond | str | int, ctd_ytm: float) -> float:
        """
        计算DV中性转换因子

        Args:
            ctd_bond: CTD债券代码
            ctd_ytm: CTD债券收益率
        """

    def neutral_net_basis_spread(
        self, ctd_bond: Bond | str | int, ctd_ytm: float
    ) -> float:
        """
        计算DV中性净基差

        dv中性净基差 = P - CF_Neutral * F - Carry

        Args:
            ctd_bond: CTD债券代码
            ctd_ytm: CTD债券收益率
        """
