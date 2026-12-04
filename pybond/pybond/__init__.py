from __future__ import annotations

from .bond import Bond
from .pybond import Future, Ib, Sse, get_version, update_info_from_wind_sql_df
from .pybond import TfEvaluator as _TfEvaluatorRS

__version__ = get_version()


def _amortization_to_json(schedule) -> str | None:
    import json

    if schedule is None:
        return None
    items = []
    for item in schedule:
        if isinstance(item, dict):
            date, principal = item["date"], item["principal"]
        else:
            date, principal = item
        items.append({"date": str(date)[:10], "principal": float(principal)})
    return json.dumps(items)


def update_info(df):
    """
    用 Wind SQL 风格的 DataFrame 批量更新本地债券信息(写入 bonds_info 映射缓存)。

    可选列 ``amortization``: 还本计划, 每行为 json 字符串
    ``[{"date": "2037-09-08", "principal": 10.0}, ...]`` 或 ``List[Struct{date, principal}]``,
    principal 为每 100 元原始面值偿还的本金, 计划需完整(含已偿还部分), 合计 100;
    ``[]`` 为子弹券; 空值为未知(读取时自动从 Wind 补全, 已缓存的计划不会被覆盖)。
    不带这一列也没关系: 地方债等可能分期还本的券会在第一次计算时自动从 Wind 补全还本计划。
    """
    import polars as pl

    if type(df).__module__.split(".")[0] == "pandas":
        df = pl.from_pandas(df)
    df.columns = [x.lower() for x in df.columns]
    schema = df.schema
    if schema.get("b_info_carrydate") != pl.String:
        df = df.with_columns(pl.col("b_info_carrydate").dt.strftime("%Y%m%d"))
    if schema.get("b_info_maturitydate") != pl.String:
        df = df.with_columns(pl.col("b_info_maturitydate").dt.strftime("%Y%m%d"))
    # 还本计划(可选): List[Struct{date, principal}] 转成 json 字符串交给 rust 侧
    if "amortization" in schema and schema["amortization"] != pl.String:
        df = df.with_columns(
            pl.col("amortization").map_elements(_amortization_to_json, return_dtype=pl.String)
        )

    return update_info_from_wind_sql_df(df)


class TfEvaluator(_TfEvaluatorRS):
    def __new__(cls, future, bond, *args, **kwargs):
        if not isinstance(bond, Bond):
            # 便于直接从Wind下载债券基础数据
            bond = Bond(bond)
        return super().__new__(cls, future, bond, *args, **kwargs)


__all__ = ["Bond", "Future", "Ib", "Sse", "TfEvaluator", "__version__"]
