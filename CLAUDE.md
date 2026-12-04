# tea-bond

## Stack

Rust workspace (edition 2024), 4 crates:

| Crate | Role |
|-------|------|
| `tea-calendar` | Chinese market trading calendar (IB / SSE / CFFEX / SZE) |
| `tea-bond` | Core bond & futures pricing — YTM, duration, basis, IRR, PnL |
| `bond-ffi` | C FFI static lib wrapping tea-bond (consumed by pybond and Excel xl_bond) |
| `pybond` | PyO3 + Polars plugin Python package |

Dependencies flow: `tea-calendar` ← `tea-bond` ← `bond-ffi` ← `pybond`.

`tea-bond/src` layout:
- `bond/` — bond model, cash flows, valuation (`pricing.rs`), metadata download / persistence (see `bond/CLAUDE.md`).
- `future/` — treasury futures contracts and deliverability windows.
- `tf_evaluator/` — delivery basket metrics: basis, carry, IRR, reinvestment variants.
- `pnl/` — position signals / trades → bond PnL reports.

Keep generic pricing logic in `tea-bond`; FFI / Python conversion belongs in `bond-ffi` or `pybond`.

## Critical Rules

- Build Python `pybond` with `cd pybond && maturin develop --release`.
- Valuation conventions follow measured CNBD (中债估值) data, not just the published methodology. Read `doc/valuation.md` before changing any price / yield / duration / accrued-interest behavior, and record new conventions and their validation evidence there.

## Docs

- `doc/valuation.md` — valuation conventions, CNBD reconciliation results, open questions.
- `doc/decisions.md` — other durable design decisions (amortization data source, bond cache, Wind download, PnL).

When conventions change, update the CLAUDE.md of the affected directory; record durable decisions in `doc/`. Never record secrets, credentials or user data.
