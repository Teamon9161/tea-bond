from __future__ import annotations

import json
import math
import os
import threading
import warnings
from datetime import date, datetime
from numbers import Real
from pathlib import Path

from WindPy import w

from .pybond import _WIND_FIELDS, _WSS_CHUNK, _parse_wind_bond
from .bond import bonds_info_path

default_save_folder = bonds_info_path

_LOCK = threading.RLock()


def login():
    with _LOCK:
        if not w.isconnected():
            result = w.start(waitTime=int(os.environ.get("WIND_CONNECT_TIMEOUT", "20")))
            _check(result, "login")


def _check(result, operation):
    if result.ErrorCode:
        raise RuntimeError(f"Wind {operation} failed ({result.ErrorCode}): {result.Data}")


def _value(value):
    if isinstance(value, datetime):
        return value.date().isoformat()
    if isinstance(value, date):
        return value.isoformat()
    if isinstance(value, Real) and not math.isfinite(value):
        return None
    return value


def _date(value):
    value = _value(value)
    if isinstance(value, str):
        return datetime.fromisoformat(value.strip()).date().isoformat()
    raise ValueError(f"Invalid Wind cash flow date: {value!r}")


def _wss_rows(codes, fields):
    result = w.wss(codes, fields, f"tradeDate={date.today():%Y%m%d}")
    _check(result, f"wss {','.join(codes)}")
    names = [name.lower() for name in result.Fields]
    columns = dict(zip(names, result.Data))
    positions = {code.upper(): i for i, code in enumerate(result.Codes)}
    rows = []
    for code in codes:
        i = positions.get(code.upper())
        if i is None or any(i >= len(column) for column in columns.values()):
            raise ValueError(f"Wind returns no complete row for bond {code}")
        rows.append({name: _value(column[i]) for name, column in columns.items()})
    return rows


def _wset_schedule(code):
    result = w.wset("cashflow", f"windcode={code}")
    _check(result, f"cashflow {code}")
    columns = {name.lower(): column for name, column in zip(result.Fields, result.Data)}
    dates = columns.get("cash_flows_date")
    principal = columns.get("accrued_principal_per_cny100par")
    if dates is None or principal is None or not dates or len(dates) != len(principal):
        raise ValueError(f"Wind returns no complete cash flow for bond {code}")
    return [
        {"date": _date(d), "principal": float(p)}
        for d, p in zip(dates, principal)
        if p is not None and float(p) != 0
    ]


def fetch_symbols(symbols: list[str], *, save=True, skip=True, save_folder=None):
    """Batch wss metadata; only prepay bonds need one extra wset each.

    Returns Rust-normalized metadata dictionaries. With save=True, writes JSON
    and refreshes the memory/map cache once for the batch. skip=False forces refresh.
    """
    from .bond import _normalize_bond_code, bonds_info_path
    from .pybond import _load_downloaded_bonds

    folder = Path(save_folder) if save_folder is not None else default_save_folder
    symbols = list(dict.fromkeys(_normalize_bond_code(s) for s in symbols))
    if save and skip:
        symbols = [s for s in symbols if not (folder / f"{s}.json").exists()]
    if not symbols:
        return []
    returns, errors = [], []
    with _LOCK:
        login()
        for start in range(0, len(symbols), _WSS_CHUNK):
            codes = symbols[start : start + _WSS_CHUNK]
            for code, fields in zip(codes, _wss_rows(codes, _WIND_FIELDS)):
                try:
                    fields_json = json.dumps(fields, allow_nan=False)
                    bond = json.loads(_parse_wind_bond(code, fields_json))
                    if bond["amortization"] is None:
                        try:
                            schedule = _wset_schedule(code)
                            bond = json.loads(_parse_wind_bond(code, fields_json, json.dumps(schedule, allow_nan=False)))
                        except Exception as error:
                            warnings.warn(f"Bond {code}: could not load amortization ({error}); priced as a bullet for now", RuntimeWarning, stacklevel=2)
                    returns.append(bond)
                except Exception as error:
                    errors.append(f"{code}: {error}")
    if save and returns:
        _load_downloaded_bonds(json.dumps(returns, allow_nan=False), folder, True)
    if errors:
        raise ValueError("Failed to download bond info:\n" + "\n".join(errors))
    return returns


def _fetch_bonds_json(codes):
    from .bond import _normalize_bond_code

    data = fetch_symbols(codes, save=False, skip=False)
    by_code = {bond["bond_code"]: bond for bond in data}
    return json.dumps([by_code[_normalize_bond_code(code)] for code in codes], allow_nan=False)


def _fetch_amortizations_json(codes):
    # Existing cached bonds only need the clause/plan, not a second metadata download.
    plans = []
    with _LOCK:
        login()
        for start in range(0, len(codes), _WSS_CHUNK):
            chunk = codes[start : start + _WSS_CHUNK]
            for code, fields in zip(chunk, _wss_rows(chunk, "sec_name,prepaymethod")):
                if not fields.get("sec_name"):
                    plans.append(None)
                elif not (fields.get("prepaymethod") or "").strip():
                    plans.append([])
                else:
                    try:
                        schedule = _wset_schedule(code)
                        plans.append(schedule)
                    except Exception as error:
                        warnings.warn(f"Bond {code}: could not load amortization ({error})", RuntimeWarning, stacklevel=2)
                        plans.append(None)
    return json.dumps(plans, allow_nan=False)


# Legacy helpers retained for callers importing them directly.
def save_json(path: Path | str, data: dict) -> None:
    """
    Save data into json file in temp path.
    """
    path = Path(path)
    with path.open(mode="w+", encoding="UTF-8") as f:
        json.dump(data, f, indent=4, ensure_ascii=False)


def get_interest_type(typ: str):
    if typ == "固定利率":
        return "Fixed"
    elif typ == "浮动利率":
        return "Floating"
    elif typ == "累进利率":
        return "Progressive"
    elif typ == "零息":
        return "Zero"
    else:
        msg = f"Unknown interest type: {typ}"
        raise ValueError(msg)


def get_payment_type(typ: str):
    if typ == "附息":
        return "Coupon_Bear"
    elif typ == "到期一次还本付息":
        return "One_Time"
    elif typ == "贴现":
        return "Zero_Coupon"
    else:
        msg = f"Unknown payment type: {typ}"
        raise ValueError(msg)


def get_all_symbols():
    sector_ids = (
        # "a101010101000000",  # 国债银行间
        # "a101010104000000",  # 政策性银行债
        "a101010201000000",  # 上交所国债
    )
    res = []
    names = []
    for sector_id in sector_ids:
        all_symbols = w.wset(
            "sectorconstituent", f"sectorid={sector_id};field=wind_code,sec_name"
        ).Data
        res.extend(all_symbols[0])
        names.extend(all_symbols[1])
    print("共有", len(res), "只债券")
    return res
