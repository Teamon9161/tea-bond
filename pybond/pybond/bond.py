from __future__ import annotations

import os
import sys
from importlib.util import find_spec
from pathlib import Path
from typing import TYPE_CHECKING

from .pybond import Bond as _BondRS
from .pybond import Future, download_bond, reload_bond_json

if TYPE_CHECKING:
    from datetime import date


WIND_AVAILABLE = find_spec("WindPy") is not None
# Windows / Linux 上 rust 侧内置了 Wind 下载（拿得到发行价等字段），
# 所以不必再走 WindPy；公开接口回退已移除，rust 侧失败会直接报错
RUST_WIND_AVAILABLE = sys.platform in ("win32", "linux")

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
        if isinstance(data, str):
            import json

            data = json.loads(data)
        bond = Bond()
        # 还本计划要在起息日 / 到期日之后设置, 设置时会做校验
        amortization = data.get("amortization")
        for k, v in data.items():
            if k != "amortization":
                setattr(bond, k, v)
        if amortization is not None:
            bond.amortization = amortization
        return bond

    @staticmethod
    def download(
        code: str, path: str | None = None, source: str | None = None, save=True
    ):
        """
        Download bond information from a specified source.

        This method downloads bond information for a given bond code from either Wind or Rust.
        If no source is specified, it defaults to Rust on Windows / Linux, where the Rust layer
        talks to the local Wind terminal itself; on other platforms it defaults to Wind when the
        WindPy module is available and falls back to Rust otherwise.

        If the source is 'rust', the Rust layer downloads from the local Wind terminal on
        Windows / Linux. If that fails, the error is printed and, when WindPy is available,
        this falls back to downloading via WindPy instead of raising immediately.

        Args:
            code (str): The bond code in the format 'XXXXXX.YY'. The code must include a dot.
            path (str | None): The directory path where the downloaded bond information should be saved.
                              If None, the default path is used.
            source (str | None): The source from which to download the bond information. Valid options are
                                'wind' or 'rust'. If None, the source is automatically determined.
            save (bool): Whether to save the downloaded bond information to the specified path.
                        Defaults to True.

        Returns:
            Bond: The downloaded bond object if the source is 'rust' and save is False.
                  Otherwise, returns None.

        Raises:
            AssertionError: If the code is not in the correct format or if the source is invalid.
        """
        if source is None:
            # Windows / Linux 交给 rust 侧（直接走 Wind，失败了且装了 WindPy 才退回 WindPy），
            # 其余平台 rust 侧连不上 Wind，有 WindPy 就先用 WindPy
            if RUST_WIND_AVAILABLE:
                source = "rust"
            else:
                source = "wind" if WIND_AVAILABLE else "rust"
        assert "." in code, "code should be in the format of XXXXXX.YY"
        assert source in ("wind", "rust")
        if source == "rust":
            # let rust side handle the download; Bond::download() already
            # announces the attempt, no need to print it again here
            try:
                bond = download_bond(code)
            except Exception as e:
                if not WIND_AVAILABLE:
                    raise
                print(f"Rust download failed for {code}: {e}")
                print(f"Falling back to WindPy for {code}")
                source = "wind"
            else:
                if save:
                    bond.save(path)
                return bond

        # source == "wind", either requested directly or as a fallback above
        from .download import fetch_symbols, login

        print(f"Start downloading bond info for {code} from Wind")
        login()
        if save:
            # fetch_symbols 默认存到当前目录下的 bonds_info，与 rust 侧默认路径不一致
            path = bonds_info_path if path is None else Path(path)
        fetch_symbols([code], save=save, save_folder=path)
        if save:
            # fetch_symbols 只写了 json，还要把它刷进 bonds_info.map，
            # 否则新进程会先读到 map 里的旧数据
            reload_bond_json(code, path)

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
