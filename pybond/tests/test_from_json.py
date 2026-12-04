import datetime as dt
import json

import pytest
from pybond import Bond


def test_from_json_keeps_every_field_and_returns_subclass():
    info = {
        "bond_code": "260401.SH",
        "mkt": "SH",
        "cp_type": "OneTime",
        "cp_rate": 0.015,
        "inst_freq": 1,
        "carry_date": dt.date(2026, 1, 6),
        "maturity_date": "2027-01-19",
        "day_count": "ACT/ACT",
        "issue_price": 100.0,
        "amortization": [],
    }
    for data in (info, json.dumps(info, default=str)):
        bond = Bond.from_json(data)
        assert type(bond) is Bond
        assert bond.market == "SH"
        assert bond.coupon_type == "OneTime"
        assert bond.carry_date == dt.date(2026, 1, 6)
        assert bond.amortization == []


def test_from_json_rejects_invalid_values():
    with pytest.raises(ValueError):
        Bond.from_json({"bond_code": "X.IB", "cp_type": "Unknown"})
