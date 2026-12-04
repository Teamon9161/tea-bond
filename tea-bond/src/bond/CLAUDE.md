# bond

## Purpose

Bond domain model, yield calculations, cached raw-pointer storage, metadata download, and persistence helpers.

## Stack

- `mod.rs` defines the main `Bond` API and exports bond-related types.
- `download/` contains market-specific metadata fetchers.
- `io/` contains local persistence and Wind/DuckDB row conversion.
- `cached_bond.rs` and `impl_convert.rs` support raw-pointer and ownership conversion for FFI/Python boundaries.

## Conventions

- Keep market-specific metadata download/read logic under `download/` and `io/`; core bond math stays in the main bond module files.
- `download/wind.rs` (feature `wind`, Windows/Linux only) is currently the *only* path `Bond::download` uses on those platforms — it no longer falls back to the public web fetchers (`china_money.rs`, `sse.rs`) on Wind failure; those two files are kept on disk but not `mod`-included, so a Wind error now propagates as a proper `Err` (with the underlying Wind error message) instead of being swallowed and silently degrading. On platforms without Wind (e.g. macOS) `Bond::download` always errors — there is no fallback there either. Only the Wind path ever filled `issue_price`, so restoring the web fetchers as a fallback would need to accept that field being unavailable.
- The Wind session is a process singleton pinned to one worker thread (`with_wind`); never construct `wind_rs::Wind` elsewhere. `wind_download_batch` sends one wss request per `WSS_CHUNK` codes — never loop per code.
- The Wind worker must stay cheap to call per Excel cell (xl_bond calls it from every recalculating cell, on many threads): after a connect failure it returns the cached error for `WIND_RETRY_COOLDOWN` seconds (default 60) instead of waiting out another connect timeout, and codes Wind returned no data for are cached as failures for 10 minutes. While a session is alive the worker thread pumps window messages (Windows) — `WindMatlab.ocx` is an in-process ActiveX control on an STA, and leaving it unpumped can hang other processes' broadcast `SendMessage` calls (whole-machine freeze). Don't revert to a plain blocking `recv()` while a session exists.
- `par_value` means **current outstanding principal**, not issue face value: Wind `latestpar`, wind_sql `b_info_curpar` (falling back to `b_info_par`). Both download paths must stay on this convention. It only drives pricing for bullet bonds; once `amortization` is set, outstanding principal comes from the schedule and `par_value` is ignored.
- `cash_flow.rs` owns the future-cash-flow generator. Public `cash_flows` / `wal` use `cash_flow_schedule` (dated flows); pricing (dirty/ytm/duration) uses `pricing_schedule`, whose `PricingFlows::Bullet { n, coupon, principal }` is an allocation-free fast path that skips date generation — keep bullet pricing on it (dated flows cost +50% on clean price/duration). `Bullet.n` is deliberately not clamped to 1: `n = 0` (coupon-date stepping past maturity) must keep the pre-amortization result. Amortization `principal` is per 100 **original** face, the schedule must be complete (past + final repayment, sum 100), and all prices are per 100 original face (CNBD convention). The bullet path must stay bit-for-bit identical to the pre-amortization formulas: coupons and principal are discounted in separate folds (coupon fold, then principal fold, then `principal + coupon`) to keep the original float operation order — don't merge them into one `amount()` fold. `get_coupon()` is bullet-only (futures rely on it; PnL switches to `cash_flows` for amortizing bonds, see `pnl/mod.rs`).
- `amortization` is three-state: `None` = unknown (legacy map, Wind SQL / duckdb / hand-written json), `Some([])` = confirmed bullet, `Some(schedule)` = amortizing. `Bond::read` = `read_raw` + `resolve::resolve_one`, which fills unknowns automatically: `surely_bullet()` (non-coupon, or abbr contains 国债/国开/进出/农发) → `[]` without Wind; others → Wind (`wss prepaymethod` filter, then `wset("cashflow", "windcode=…")` principal column per bond — it is single-code only, ~0.1–0.4 s each), persisted to the map. `ensure_cached` batch-resolves with `read_raw` first — never call `Bond::read` in a loop there or each unknown bond hits Wind separately. If Wind fails once, `WIND_UNAVAILABLE` stops all further attempts in the process and warns once; codes Wind can't resolve go to `UNRESOLVED` so they're not re-queried per read. `save_disk` never lets a `None` overwrite a known schedule. Test bonds loaded through `Bond::read` must carry `"amortization": []` (or be treasury/zero-coupon) or unit tests will try to reach Wind.
- Coupon dates are anchored: k-th coupon date = `carry_date + k × period months` (`nth_cp_date` / `cp_dates_from`), last-year days anchor on `maturity_date`. Never step `cp_date + offset` iteratively — chrono clamps to month end (05-31 + 6M = 11-30) and the clamp then sticks (→ 05-30), which broke accrued interest for 195/1205 month-end semiannual bonds vs CNBD; anchored dates match CNBD exactly. Bonds whose coupon day never clamps are bit-for-bit unchanged.
- The bincode bond map is position-encoded, so any change to `Bond`'s fields needs a new map file name in `io/persist.rs::map_path` (currently `bonds_info.v2.map`) plus a frozen struct for the previous layout (`BondV1`) that `load_legacy` migrates from. Never write the legacy file — un-upgraded binaries (Excel xl_bond) still read/write it.
- Raw pointer ownership helpers in `cached_bond.rs` are used across FFI boundaries, so preserve allocation and free semantics when editing them.
- The Wind terminal must already be logged in on the machine before the first `wind_download` call (`wind_rs`'s documented precondition). On one Windows machine, calling before login (Wind then shows its own QR-login popup) once crashed the whole process with `STATUS_STACK_BUFFER_OVERRUN` instead of returning an `Err`; this looked like instability inside Wind's native client during unauthenticated first-connect, not a bug in `wind.rs`/`wind_rs` — but login is a one-shot per-machine/session state, so it's hard to reproduce deliberately. If a download crashes the process outright, check whether the Wind terminal needs a fresh login (scan the QR code) before digging further.

- Last-period exception to historical bullet bit compatibility (user-approved 2026-12-04): exactly one remaining priced flow before its nominal payment date uses `last_payment_years`: SSE following payment date for all Chinese markets, Actual/365 even when the coupon year has 366 days. Price = CF/(1+y*t), inverse yield uses the same t, Macaulay duration = t, modified duration = t/(1+y*t). Amortizing bonds use the final remaining flow's date, which may precede contractual maturity. `duration_from_flows` builds no second schedule and performs one payment-date lookup. Multi-period arithmetic, zero-coupon early-return formulas, public nominal cash-flow boundaries and the legacy Bullet.n=0 pricing convention remain unchanged. Do not change IB's trading calendar to impose this payment convention. CNBD's 2027 Spring Festival dates still disagree with the current calendars for six reconciled bonds; do not hardcode those individual exceptions.

<!-- zr:files -->
- `bond_ytm.rs` — pub BondYtm, new, try_new, with_ytm, ytm (~270 tok)
- `cached_bond.rs` — pub CachedBond, new, into_raw, as_mut_ptr, from_raw (~931 tok)
- `cash_flow.rs` — pub Amortization, CashFlow, AMORTIZATION_TOTAL; Bond::cash_flows, wal, remain_principal, validate_amortization (~6000 tok)
- `last_period_tests.rs` — CNBD bullet/amortizing/leap-year fixtures; SSE payment dates, finite-difference duration, early full repayment and legacy pricing boundaries
- `resolve.rs` — Bond::amortization_known, surely_bullet; resolve_one, resolve_cached_amortization (~1500 tok)
- `download/`
  - `china_money.rs` — impl Bond (~1517 tok)
  - `mod.rs` — impl Bond (~330 tok)
  - `sse.rs` — impl Bond (~1388 tok)
  - `wind.rs` — pub wind_download, wind_download_batch (~1991 tok)
- `enums.rs` — pub CouponType, InterestType, Market, BondDayCount (~1053 tok)
- `impl_convert.rs` — impl CachedBond, BondYtm (~471 tok)
- `impl_traits.rs` — impl Bond (~389 tok)
- `io/`
  - `duck.rs` — pub read_duckdb (~936 tok)
  - `mod.rs` — pub free_bond_map, WindSqlRow, default_dir, get_json_save_path, read (~1309 tok)
  - `persist.rs` — pub BondMapType, free_bond_map, read_disk, save_disk (~862 tok)
  - `wind_sql_row.rs` — pub WindSqlRow (~1135 tok)
- `mod.rs` — pub BondYtm, CachedBond, Bond, code, bond_code (~6059 tok)
<!-- /zr:files -->
<!-- zr:routing -->
<!-- /zr:routing -->
