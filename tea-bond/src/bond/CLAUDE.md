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
- `download/wind.rs` (feature `wind`, Windows/Linux only) is the native metadata transport. `download/mod.rs` can use a registered host fallback (WindPy in pybond) on native failure or when the host prefers it; other platforms require that fallback or return an error. Public web fetchers (`china_money.rs`, `sse.rs`) are kept on disk but are not `mod`-included. Native Wind and WindPy use the same field parser, including `issue_price`, and a failed fallback preserves the native error too.
- The Wind session is a process singleton pinned to one worker thread (`with_wind`); never construct `wind_rs::Wind` elsewhere. `wind_download_batch` sends one wss request per `WSS_CHUNK` codes — never loop per code.
- The Wind worker must stay cheap to call per Excel cell (xl_bond calls it from every recalculating cell, on many threads): after a connect failure it returns the cached error for `WIND_RETRY_COOLDOWN` seconds (default 60) instead of waiting out another connect timeout, and codes Wind returned no data for are cached as failures for 10 minutes. While a session is alive the worker thread pumps window messages (Windows) — `WindMatlab.ocx` is an in-process ActiveX control on an STA, and leaving it unpumped can hang other processes' broadcast `SendMessage` calls (whole-machine freeze). Don't revert to a plain blocking `recv()` while a session exists.
- `par_value` means **current outstanding principal**, not issue face value: Wind `latestpar`, wind_sql `b_info_curpar` (falling back to `b_info_par`). Both download paths must stay on this convention. It only drives pricing for bullet bonds; once `amortization` is set, outstanding principal comes from the schedule and `par_value` is ignored.
- `cash_flow.rs` owns the future-cash-flow generator. Public `cash_flows` returns only nominal payments strictly after the valuation date (empty at/after maturity or full repayment); bullet `wal` returns `remain_year` directly. Amortizing `wal` uses dated flows. Keep these public boundaries separate from the legacy pricing schedule; pricing (dirty/ytm/duration) uses `pricing_schedule`, whose `PricingFlows::Bullet { n, coupon, principal }` is an allocation-free fast path that skips date generation — keep bullet pricing on it (dated flows cost +50% on clean price/duration). `Bullet.n` is deliberately not clamped to 1: `n = 0` (coupon-date stepping past maturity) must keep the pre-amortization result. Amortization `principal` is per 100 **original** face, the schedule must be complete (past + final repayment, sum 100), and all prices are per 100 original face (CNBD convention). Multi-period prices keep the pre-amortization float operation order: coupons and principal are discounted in separate folds (coupon fold, then principal fold, then `principal + coupon`) to keep the original float operation order — don't merge them into one `amount()` fold. `get_coupon()` is bullet-only (futures rely on it; PnL switches to `cash_flows` for amortizing bonds, see `pnl/mod.rs`).
- `amortization` is three-state: `None` = unknown (legacy map, Wind SQL / duckdb / hand-written json), `Some([])` = confirmed bullet, `Some(schedule)` = amortizing. `Bond::read` = `read_raw` + `resolve::resolve_one`, which fills unknowns automatically: `surely_bullet()` (non-coupon, or abbr contains 国债/国开/进出/农发) → `[]` without Wind; others → Wind (`wss prepaymethod` filter, then `wset("cashflow", "windcode=…")` principal column per bond — it is single-code only, ~0.1–0.4 s each), persisted to the map. `ensure_cached` batch-resolves with `read_raw` first — never call `Bond::read` in a loop there or each unknown bond hits Wind separately. If Wind fails once, `WIND_UNAVAILABLE` stops all further attempts in the process and warns once; codes Wind can't resolve go to `UNRESOLVED` so they're not re-queried per read. `save_disk` never lets a `None` overwrite a known schedule. Test bonds loaded through `Bond::read` must carry `"amortization": []` (or be treasury/zero-coupon) or unit tests will try to reach Wind.
- Coupon dates are anchored: k-th coupon date = `carry_date + k × period months` (`nth_cp_date` / `cp_dates_from`), last-year days anchor on `maturity_date`. Never step `cp_date + offset` iteratively — chrono clamps to month end (05-31 + 6M = 11-30) and the clamp then sticks (→ 05-30), which broke accrued interest for 195/1205 month-end semiannual bonds vs CNBD; anchored dates match CNBD exactly. Bonds whose coupon day never clamps are bit-for-bit unchanged.
- The bincode bond map is position-encoded, so any change to `Bond`'s fields needs a new map file name in `io/persist.rs::map_path` (currently `bonds_info.v2.map`) plus a frozen struct for the previous layout (`BondV1`) that `load_legacy` migrates from. Never write the legacy file — un-upgraded binaries (Excel xl_bond) still read/write it.
- Amortizing PnL caches dated flows per coupon-period valuation base, preserving per-period outstanding-principal summation order. Principal enters cash and reduces funding cost from the day after the adjusted payment date; sparse intervals must correct funding for each intervening repayment. Leave bullet funding and arithmetic order unchanged.
- Raw pointer ownership helpers in `cached_bond.rs` are used across FFI boundaries, so preserve allocation and free semantics when editing them.
- The Wind terminal must already be logged in on the machine before the first `wind_download` call (`wind_rs`'s documented precondition). On one Windows machine, calling before login (Wind then shows its own QR-login popup) once crashed the whole process with `STATUS_STACK_BUFFER_OVERRUN` instead of returning an `Err`; this looked like instability inside Wind's native client during unauthenticated first-connect, not a bug in `wind.rs`/`wind_rs` — but login is a one-shot per-machine/session state, so it's hard to reproduce deliberately. If a download crashes the process outright, check whether the Wind terminal needs a fresh login (scan the QR code) before digging further.

- Wind / WindPy transport responses share `wind_info.rs` field mapping and amortization validation. pybond registers a lazy fallback; native Rust/FFI consumers keep no Python dependency. New bonds include `prepaymethod` in the metadata wss; cached unknown bonds request only clause fields, then per-bond wset for full principal schedules.

- Last-period exception to historical bullet bit compatibility (user-approved 2026-12-04): exactly one remaining priced flow before its nominal payment date uses `last_payment_years`: SSE following payment date for all Chinese markets, Actual/365 even when the coupon year has 366 days. Price = CF/(1+y*t), inverse yield uses the same t, Macaulay duration = t, modified duration = t/(1+y*t). Amortizing bonds use the final remaining flow's date, which may precede contractual maturity. `duration_from_flows` builds no second schedule and performs one payment-date lookup. Multi-period pricing arithmetic, zero-coupon early-return formulas, public nominal cash-flow boundaries and the legacy Bullet.n=0 pricing convention remain unchanged. Do not change IB's trading calendar to impose this payment convention. CNBD's 2027 Spring Festival dates still disagree with the current calendars for six reconciled bonds; do not hardcode those individual exceptions.

- Multi-period duration exception (user-approved 2026-12-04): for more than one remaining flow, time = `(w+i)/inst_freq`, where `w = remain_days/current_coupon_period_days`. This makes modified duration equal `-dP/dy/P` for the existing periodic-compounding price. Keep price folds and legacy n=0/one-flow fallback timing unchanged. Annual leap coupon years and 181–184-day half years need finite-difference checks. Do not restore `remain_days/365+i/inst_freq` for multi-period duration. 1705146.IB's short residual-life holiday-payment behavior is a separate pricing-model observation, recorded in `.memory/inbox.md`, not a per-code exception in pricing.

- CNBD June 2026 methodology review: regular amortizing bonds explicitly use periodic compounding. Its last-period denominator is current interest-year actual days TY, so the implemented fixed-365 behavior above is an empirical reconciliation choice, not a quoted universal methodology rule. See `.memory/inbox.md` for the unresolved version/day-count discrepancy and the legacy zero-coupon price/yield/duration inconsistency; this document review did not change production pricing.

<!-- zr:files -->
- `bond_ytm.rs` — pub BondYtm, new, try_new, with_ytm, ytm (~270 tok)
- `cached_bond.rs` — pub CachedBond, new, into_raw, as_mut_ptr, from_raw (~931 tok)
- `cash_flow.rs` — pub Amortization, CashFlow, AMORTIZATION_TOTAL; Bond::cash_flows, wal, remain_principal, validate_amortization (~6000 tok)
- `last_period_tests.rs` — CNBD bullet/amortizing/leap-year fixtures; SSE payment dates, finite-difference duration, early full repayment and legacy pricing boundaries
- `duration_tests.rs` — multi-period price-sensitivity checks across coupon frequencies, leap years, month ends and amortization; CNBD fixture
- `wind_info.rs` — shared Wind fields, metadata parsing, repayment normalization, optional host transport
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
