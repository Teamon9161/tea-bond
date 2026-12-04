from __future__ import annotations

import os
from pathlib import Path
from typing import TYPE_CHECKING

from .pybond import Bond as _BondRS
from .pybond import Future, _download_bonds, _load_downloaded_bonds

if TYPE_CHECKING:
    from datetime import date


def _normalize_bond_code(code):
    bare, _, market = str(code).partition(".")
    market = market.upper() if market else "IB"
    market = {"SSE": "SH", "SZE": "SZ"}.get(market, market)
    if not bare or market not in ("IB", "SH", "SZ"):
        raise ValueError(f"Invalid bond code: {code}")
    return f"{bare}.{market}"


if os.environ.get("BONDS_INFO_PATH") is not None:
    bonds_info_environ_flag = True
    bonds_info_path = Path(os.environ.get("BONDS_INFO_PATH"))
else:
    bonds_info_environ_flag = False
    old_default_path = Path(__file__).parent / "data" / "bonds_info"
    bonds_info_path = Path.home() / "tea-bond" / "bonds_info"
    if old_default_path.exists() and not bonds_info_path.exists():
        import shutil

        shutil.move(str(old_default_path), str(bonds_info_path))
    if not bonds_info_path.exists():
        bonds_info_path.mkdir(parents=True)
    os.environ["BONDS_INFO_PATH"] = str(bonds_info_path)

if not bonds_info_path.exists():
    bonds_info_path.mkdir(parents=True)


class Bond(_BondRS):
    def __new__(
        cls,
        code: str | int = "",
        path: str | Path | None = None,
        *,
        download: bool = True,
    ):
        """
        Create a new Bond instance.

        Args:
            code (str | int): The bond code. If no extension is provided, '.IB' will be appended.
            path (str | Path | None): Path to the bond info file. If None, uses default bonds_info_path.
            download (bool): Whether to automatically download the bond info if it doesn't exist.

        Returns:
            Bond: A new Bond instance, either loaded from existing JSON file or downloaded.

        Note:
            If a JSON file for the bond code doesn't exist at the specified path,
            the bond info will be downloaded automatically.
        """
        code = str(code)
        if code == "":
            return super().__new__(cls, "", path)
        if "." not in code:
            code = code + ".IB"
        try:
            return super().__new__(cls, code, path)
        except ValueError as e:
            if download:
                path = bonds_info_path if path is None else Path(path)
                cls.download(code, path)
                return super().__new__(cls, code, path)
            else:
                raise ValueError from e

    @classmethod
    def from_json(cls, data: str | dict) -> Bond:
        """由债券信息构造债券, 字段与本地缓存的 json 文件相同(如 mkt、cp_type、day_count)。

        dict 中的 ``amortization`` 还可以用 ``Bond.amortization`` 支持的任意格式。
        """
        if isinstance(data, str):
            return super().from_json(data)
        import json

        data = dict(data)
        amortization = data.pop("amortization", None)
        bond = super().from_json(json.dumps(data, default=str))
        # 还本计划要在起息日 / 到期日之后设置, 设置时会做校验
        if amortization is not None:
            bond.amortization = amortization
        return bond

    @staticmethod
    def download(
        code: str | int | list[str | int],
        path: str | Path | None = None,
        source: str | None = None,
        save: bool = True,
    ) -> _BondRS | list[_BondRS]:
        """Download fresh metadata, returning one bond or a list matching the input.

        A list uses batched wss requests (up to 1000 unique codes each), preserving
        input order and duplicates; an empty list returns []. Native Wind falls
        back to WindPy. source="wind" forces WindPy; PYBOND_WIND_SOURCE=wind also
        applies to automatic downloads, including Polars. save=False updates only
        the process cache. Prepayment clauses trigger a per-bond cashflow wset.
        """
        import json

        if source not in (None, "rust", "wind"):
            raise ValueError("source must be 'rust', 'wind', or None")
        single = isinstance(code, (str, int))
        if not single and not isinstance(code, list):
            raise TypeError("code must be a bond code or a list of bond codes")
        codes = [code] if single else code
        # Normalize without importing WindPy on the successful native path.
        normalized = [_normalize_bond_code(item) for item in codes]
        unique = list(dict.fromkeys(normalized))
        if not unique:
            return []
        if source == "wind":
            from .download import fetch_symbols

            data = fetch_symbols(unique, save=False, skip=False)
            bonds = _load_downloaded_bonds(json.dumps(data, allow_nan=False), path, save)
        else:
            bonds = _download_bonds(unique, path=path, save=save)
        by_code = {bond.full_code: bond for bond in bonds}
        result = [by_code[item] for item in normalized]
        return result[0] if single else result

    def accrued_interest(
        self, date: date, cp_dates: tuple[date, date] | None = None
    ) -> float:
        """
        计算应计利息

        银行间和交易所的计算规则不同,银行间是算头不算尾,而交易所是算头又算尾
        """
        return self.calc_accrued_interest(date, cp_dates=cp_dates)

    def dirty_price(
        self,
        ytm: float,
        date: date,
        cp_dates: tuple[date, date] | None = None,
        remain_cp_num: int | None = None,
    ) -> float:
        """通过ytm计算债券全价"""
        return self.calc_dirty_price_with_ytm(
            ytm, date, cp_dates=cp_dates, remain_cp_num=remain_cp_num
        )

    def clean_price(
        self,
        ytm: float,
        date: date,
        cp_dates: tuple[date, date] | None = None,
        remain_cp_num: int | None = None,
    ) -> float:
        """通过ytm计算债券净价"""
        return self.calc_clean_price_with_ytm(
            ytm, date, cp_dates=cp_dates, remain_cp_num=remain_cp_num
        )

    def macaulay_duration(
        self,
        ytm: float,
        date: date,
        cp_dates: tuple[date, date] | None = None,
        remain_cp_num: int | None = None,
    ) -> float:
        """计算麦考利久期"""
        return self.calc_macaulay_duration(
            ytm, date, cp_dates=cp_dates, remain_cp_num=remain_cp_num
        )

    def duration(
        self,
        ytm: float,
        date: date,
        cp_dates: tuple[date, date] | None = None,
        remain_cp_num: int | None = None,
    ) -> float:
        """计算修正久期"""
        return self.calc_duration(
            ytm, date, cp_dates=cp_dates, remain_cp_num=remain_cp_num
        )

    def cf(self, future: str | Future) -> float:
        """计算转换因子"""
        from .pybond import TfEvaluator

        return TfEvaluator(future, self).cf

    def calc_ytm_with_clean_price(
        self,
        clean_price: float,
        date: date,
        cp_dates: tuple[date, date] | None = None,
        remain_cp_num: int | None = None,
    ) -> float:
        """通过净价计算债券ytm"""
        dirty_price = clean_price + self.accrued_interest(date, cp_dates=cp_dates)
        return self.calc_ytm_with_price(
            dirty_price, date, cp_dates=cp_dates, remain_cp_num=remain_cp_num
        )
