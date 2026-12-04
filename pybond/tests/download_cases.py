"""Offline integration tests: a fake WindPy transports real Rust metadata/parsing."""
import importlib.machinery
import json
import os
import subprocess
import sys
import tempfile
import types
import unittest
import warnings
from datetime import date, datetime
from pathlib import Path

_FOLDER = tempfile.TemporaryDirectory()
_PREVIOUS_MAP = os.environ.get("BONDS_INFO_MAP")
_PREVIOUS_PATH = os.environ.get("BONDS_INFO_PATH")
_PREVIOUS_SOURCE = os.environ.get("PYBOND_WIND_SOURCE")
os.environ["BONDS_INFO_PATH"] = _FOLDER.name
os.environ["BONDS_INFO_MAP"] = str(Path(_FOLDER.name) / "test.map")
os.environ["PYBOND_WIND_SOURCE"] = "wind"


class FakeWind:
    def __init__(self):
        self.reset()

    def reset(self):
        self.calls = []
        self.rows = {}
        self.plans = {}
        self.error = 0

    def isconnected(self):
        return True

    def row(self, code):
        result = dict(sec_name="测试债", carrydate=datetime(2024, 6, 15),
                      maturitydate=datetime(2030, 6, 15), interesttype="固定利率",
                      couponrate=2.3456789, actualbenchmark="A/365F", coupon="附息",
                      interestfrequency=1, latestpar=100., issue_issueprice=99.8,
                      prepaymethod=None)
        result.update(self.rows.get(code, {}))
        return result

    def wss(self, codes, fields, options):
        self.calls.append(("wss", list(codes), fields))
        # Deliberately reorder codes and fields, as consumers must use names.
        codes = list(reversed(codes))
        names = list(reversed(fields.split(",")))
        return types.SimpleNamespace(ErrorCode=self.error, Codes=codes,
            Fields=[f.upper() for f in names],
            Data=[[self.row(c).get(f) for c in codes] for f in names])

    def wset(self, dataset, options):
        code = options.split("=", 1)[1]
        self.calls.append(("wset", code, dataset))
        plan = self.plans.get(code, [(date(2028, 6, 15), 50), (date(2030, 6, 15), 50)])
        return types.SimpleNamespace(ErrorCode=self.error,
            Fields=["ACCRUED_PRINCIPAL_PER_CNY100PAR", "CASH_FLOWS_DATE"],
            Data=[[p for d, p in plan], [d for d, p in plan]])


_WIND = FakeWind()
_MODULE = types.ModuleType("WindPy")
_MODULE.__spec__ = importlib.machinery.ModuleSpec("WindPy", loader=None)
_MODULE.w = _WIND
_PREVIOUS_WIND = sys.modules.get("WindPy")
sys.modules["WindPy"] = _MODULE
from pybond import Bond
from pybond.download import fetch_symbols
from pybond.pybond import _load_downloaded_bonds, _parse_wind_bond


def tearDownModule():
    for key, value in [("BONDS_INFO_MAP", _PREVIOUS_MAP), ("BONDS_INFO_PATH", _PREVIOUS_PATH), ("PYBOND_WIND_SOURCE", _PREVIOUS_SOURCE)]:
        if value is None:
            os.environ.pop(key, None)
        else:
            os.environ[key] = value
    if _PREVIOUS_WIND is None:
        sys.modules.pop("WindPy", None)
    else:
        sys.modules["WindPy"] = _PREVIOUS_WIND
    _FOLDER.cleanup()


class DownloadTests(unittest.TestCase):
    def setUp(self):
        _WIND.reset()

    def test_metadata_and_plan_use_shared_parser(self):
        _WIND.rows["META2.IB"] = dict(prepaymethod="减面额", latestpar=40.)
        _WIND.rows["ZERO.IB"] = dict(coupon="贴现", couponrate=0., interestfrequency=None)
        data = fetch_symbols(["META1", "META2.IB", "ZERO.IB", "META2.IB"], save=False)
        self.assertEqual([d["bond_code"] for d in data], ["META1.IB", "META2.IB", "ZERO.IB"])
        self.assertEqual(data[0]["abbr"], "测试债")
        self.assertEqual(data[0]["cp_rate"], 0.02345679)
        self.assertNotIn("cp_rate_1st", data[0])
        self.assertEqual(data[0]["issue_price"], 99.8)
        self.assertEqual(data[0]["amortization"], [])
        self.assertEqual(sum(p["principal"] for p in data[1]["amortization"]), 100.)
        self.assertEqual(data[2]["interest_type"], "Zero")
        self.assertEqual(data[2]["inst_freq"], 0)
        self.assertEqual([c[0] for c in _WIND.calls], ["wss", "wset"])

    def test_force_refresh_and_no_save_return_objects(self):
        bond = Bond.download("REFRESH.IB", source="wind", save=True)
        self.assertEqual(bond.coupon_rate, 0.02345679)
        path = Path(_FOLDER.name) / "REFRESH.IB.json"
        self.assertTrue(path.exists())
        _WIND.rows["REFRESH.IB"] = dict(couponrate=3.25)
        fresh = Bond.download("REFRESH.IB", source="wind", save=True)
        self.assertEqual(fresh.coupon_rate, 0.0325)
        self.assertEqual(Bond("REFRESH.IB").coupon_rate, 0.0325)
        self.assertEqual(json.loads(path.read_text(encoding="utf-8"))["cp_rate"], 0.0325)
        child = subprocess.run([sys.executable, "-c",
            "from pybond import Bond; assert Bond('REFRESH.IB').coupon_rate == 0.0325"],
            capture_output=True, text=True, check=True)
        self.assertEqual(child.returncode, 0)
        disk_map = Path(_FOLDER.name) / "test.v2.map"
        before = disk_map.read_bytes()
        dry = Bond.download("NOSAVE.IB", source="wind", save=False)
        self.assertEqual(dry.coupon_rate, 0.02345679)
        self.assertFalse((Path(_FOLDER.name) / "NOSAVE.IB.json").exists())
        self.assertEqual(Bond("NOSAVE.IB").coupon_rate, dry.coupon_rate)
        self.assertEqual(disk_map.read_bytes(), before)

    def test_download_returns_shape_of_input(self):
        self.assertFalse(hasattr(Bond, "download_batch"))
        for source in (None, "wind"):
            with self.subTest(source=source):
                single = Bond.download("SCALAR.IB", source=source, save=False)
                self.assertNotIsInstance(single, list)
                self.assertEqual(single.full_code, "SCALAR.IB")
                singleton = Bond.download(["SCALAR.IB"], source=source, save=False)
                self.assertIsInstance(singleton, list)
                self.assertEqual([b.full_code for b in singleton], ["SCALAR.IB"])
                integer = Bond.download(123456, source=source, save=False)
                self.assertEqual(integer.full_code, "123456.IB")
                self.assertEqual([b.full_code for b in Bond.download([123456], source=source, save=False)], ["123456.IB"])
                self.assertEqual(Bond.download([], source=source, save=False), [])

    def test_batch_chunking_empty_and_input_order(self):
        self.assertEqual(fetch_symbols([], save=False), [])
        self.assertEqual(Bond.download([]), [])
        self.assertEqual(_WIND.calls, [])
        data = Bond.download([f"BATCH{i}.IB" for i in range(1001)], save=False)
        self.assertEqual(len(data), 1001)
        self.assertEqual([len(c[1]) for c in _WIND.calls], [1000, 1])
        _WIND.calls.clear()
        bonds = Bond.download(["ORDER.SSE", "ORDER2", "ORDER.SSE"], save=False)
        self.assertEqual([b.full_code for b in bonds], ["ORDER.SH", "ORDER2.IB", "ORDER.SH"])
        self.assertEqual(len(_WIND.calls), 1)
        self.assertEqual(len(_WIND.calls[0][1]), 2)

    def test_failed_plan_stays_unknown_and_errors_identify_code(self):
        _WIND.rows["BADPLAN.IB"] = dict(prepaymethod="减面额")
        _WIND.plans["BADPLAN.IB"] = [(date(2030, 6, 15), 40)]
        with warnings.catch_warnings(record=True) as caught:
            warnings.simplefilter("always")
            data = fetch_symbols(["BADPLAN.IB"], save=False)
        self.assertIsNone(data[0]["amortization"])
        self.assertTrue(any("BADPLAN.IB" in str(w.message) for w in caught))
        _WIND.rows["MISSING.IB"] = dict(carrydate=None)
        with self.assertRaisesRegex(ValueError, "MISSING.IB"):
            fetch_symbols(["MISSING.IB"], save=False)
        _WIND.error = -1
        with self.assertRaisesRegex(RuntimeError, "WSSERR.IB"):
            fetch_symbols(["WSSERR.IB"], save=False)

    def test_polars_automatic_download_uses_windpy_in_one_batch(self):
        import polars as pl
        from pybond.pl import Bonds

        _WIND.rows["POLARS2.IB"] = dict(prepaymethod="减面额")
        df = pl.DataFrame({"symbol": ["POLARS1.IB", "POLARS2.IB", "POLARS1.IB"],
                           "date": [date(2026, 7, 1)] * 3})
        result = df.select(wal=Bonds().wal("date"))
        self.assertEqual(result.height, 3)
        self.assertLess(result["wal"][1], result["wal"][0])
        flags = df.select(f=Bonds().is_amortizing())["f"].to_list()
        self.assertEqual(flags, [False, True, False])
        principal = df.select(p=Bonds().remain_principal(date(2029, 7, 1)))["p"]
        self.assertEqual(principal.to_list(), [100., 50., 100.])
        self.assertEqual([c[0] for c in _WIND.calls], ["wss", "wset"])
        self.assertEqual(len(_WIND.calls[0][1]), 2)
        # Already cached: the second computation must not query either API.
        df.select(wal=Bonds().wal("date"))
        self.assertEqual(len(_WIND.calls), 2)

    def test_polars_market_alias_cache_and_fallback_duplicate_order(self):
        import polars as pl
        from pybond.download import _fetch_bonds_json
        from pybond.pl import Bonds

        data = json.loads(_fetch_bonds_json(["DUP.IB", "DUP.IB"]))
        self.assertEqual([d["bond_code"] for d in data], ["DUP.IB", "DUP.IB"])
        self.assertEqual(len(_WIND.calls), 1)
        self.assertEqual(len(_WIND.calls[0][1]), 1)
        _WIND.calls.clear()
        df = pl.DataFrame({"symbol": ["ALIAS.SSE", "ALIAS2.SZE"]})
        result = df.select(wal=Bonds().wal(date(2026, 7, 1)))
        self.assertEqual(result["wal"].to_list(), [Bond("ALIAS.SSE").wal(date(2026, 7, 1)),
                                                Bond("ALIAS2.SZE").wal(date(2026, 7, 1))])
        self.assertTrue(all(v > 3 for v in result["wal"]))
        self.assertEqual(len(_WIND.calls), 1)
        self.assertEqual(_WIND.calls[0][1], ["ALIAS.SH", "ALIAS2.SZ"])

    def test_unknown_cache_backfill_is_batched_and_normalized_in_rust(self):
        import polars as pl
        from pybond.pl import Bonds

        data = []
        for code in ["BACK1.IB", "BACK2.IB", "BACK3.IB"]:
            _WIND.rows[code] = dict(prepaymethod="减面额")
            fields = {k: v.date().isoformat() if isinstance(v, datetime) else v
                      for k, v in _WIND.row(code).items()}
            data.append(json.loads(_parse_wind_bond(code, json.dumps(fields))))
        _WIND.plans["BACK2.IB"] = [(date(2030, 6, 15), 100.)]
        _WIND.plans["BACK3.IB"] = [(date(2030, 6, 15), 40.)]
        _load_downloaded_bonds(json.dumps(data), save=False)
        pl.DataFrame({"symbol": [d["bond_code"] for d in data]}).select(
            Bonds().wal(date(2026, 7, 1)))
        self.assertEqual([c[0] for c in _WIND.calls], ["wss", "wset", "wset", "wset"])
        self.assertEqual(len(_WIND.calls[0][1]), 3)
        self.assertNotIn("couponrate", _WIND.calls[0][2])
        self.assertEqual(len(Bond("BACK1.IB").amortization), 2)
        self.assertEqual(Bond("BACK2.IB").amortization, [])
        self.assertIsNone(Bond("BACK3.IB").amortization)


if __name__ == "__main__":
    unittest.main()
