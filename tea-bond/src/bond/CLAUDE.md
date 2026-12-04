# bond

Bond domain model, cash flows, valuation, cached raw-pointer storage, metadata download and persistence.

## Layout

- `mod.rs` — `Bond` struct, coupon-date schedule (`get_nearest_cp_date`, `remain_cp_num`, …).
- `pricing.rs` — all valuation: accrued interest, dirty / clean price, YTM, Macaulay / modified duration.
- `cash_flow.rs` — future cash flows, amortization schedule, `pricing_schedule` for coupon bonds, WAL.
- `resolve.rs` — fills missing info on read: amortization schedule, zero-coupon issue price.
- `wind_info.rs` — Wind field mapping and repayment validation shared by native Wind and WindPy.
- `download/` — Wind transport (`wind.rs`); `china_money.rs` / `sse.rs` are kept on disk but not `mod`-included.
- `io/` — json / bincode map persistence, Wind SQL and DuckDB row conversion.
- `cached_bond.rs`, `impl_convert.rs` — raw-pointer ownership across FFI / Python; preserve allocation and free semantics.
- Tests: `last_period_tests.rs` (single-flow CNBD fixtures and boundaries), `duration_tests.rs` (multi-period price sensitivity).

## Valuation (`pricing.rs`, rationale and evidence in `doc/valuation.md`)

- Every metric goes through `Bond::discount` → `Discount`, so price, YTM and duration share one time convention and modified duration equals `-dP/dy / P`:
  - `Discount::Single` — exactly one remaining flow: coupon bonds in their last period, zero-coupon, one-time interest (利随本清). `t = Bond::payment_years`: payment = nominal date rolled with the **IB calendar** (make-up working weekends are business days) for every market; days `[date, payment)` minus Feb 29s / 365, except zero-coupon: actual days / length of the current interest year (`carry_year`). Simple interest `A/(1+y·t)`; zero-coupon / one-time bonds with `t > 1` compound annually `A/(1+y)^t`. On/after the payment date `t = 0` (price = amount, YTM NaN).
  - `Discount::Periodic` — more than one flow: `CF_i/(1+y/f)^(w+i)`, `w = remain_days / current period days` (both without Feb 29), duration time `(w+i)/f`.
- The Feb 29 rules differ by bond type on purpose — each is what CNBD data shows (`doc/valuation.md`). Do not reintroduce SSE payment dates, a 366-day denominator for coupon / one-time bonds, or per-code holiday exceptions.
- Accrued interest: IB coupon `C/f · t/TS` with Feb 29 excluded from both t and TS (CNBD data, `days_excluding_leap`); exchange coupon `C · (t+1)/365`; zero-coupon `(par − issue_price) · t/T` (missing `issue_price` is an error, never 0); one-time `C · par · interest_years(date)` (Act/Act: whole years K + t/TY, Feb 29 excluded from t and TY), the same function gives the interest paid at maturity.
- PnL treats one-time bonds as accruing only (no periodic coupon booking).

## Cash flows and amortization

- Coupon dates are anchored: k-th coupon date = `carry_date + k × period months` (`nth_cp_date` / `cp_dates_from`). Never step `cp_date + offset` iteratively — chrono clamps month ends (05-31 + 6M = 11-30) and the clamp sticks.
- `par_value` is **current outstanding principal** (Wind `latestpar`, wind_sql `b_info_curpar` falling back to `b_info_par`). It only drives bullet pricing; with an amortization schedule the outstanding principal comes from the schedule.
- Amortization `principal` is per 100 **original** face; the schedule is complete (past + final repayment, sum 100) and all prices are per 100 original face (CNBD convention).
- Public `cash_flows(d)` returns only flows strictly after `d` (empty at/after maturity or full repayment). Pricing uses `pricing_schedule`, whose `PricingFlows::Bullet { n, coupon, principal }` is an allocation-free fast path — keep bullet pricing on it (dated flows cost +50%). `n = 0` (valued on/after nominal maturity) is priced as the final flow.
- Multi-period folds discount coupons and principal separately (coupon fold, principal fold, then `principal + coupon`) to keep the float operation order; don't merge them into one `amount()` fold.
- `get_coupon()` is bullet-only (futures rely on it; amortizing PnL uses `cash_flows`).
- `amortization` is three-state: `None` = unknown, `Some([])` = confirmed bullet, `Some(schedule)`. `Bond::read` = `read_raw` + `resolve::resolve_one`: `surely_bullet()` (non-coupon, or abbr contains 国债/国开/进出/农发) → `[]` without Wind; others → Wind (`wss prepaymethod` filter, then per-bond `wset("cashflow", …)` principal column), persisted to the map. `ensure_cached` batch-resolves with `read_raw` — never call `Bond::read` in a loop there. If Wind fails once, `WIND_UNAVAILABLE` stops further attempts and warns once; unresolvable codes go to `UNRESOLVED`. `save_disk` never lets `None` overwrite a known schedule. The same pass fetches a missing zero-coupon `issue_price` from Wind (batched, persisted) so old caches never need a manual re-download. Test bonds loaded through `Bond::read` must carry `"amortization": []` (or be treasury / zero-coupon) or tests will try to reach Wind.
- Amortizing PnL caches dated flows per coupon-period valuation base; principal enters cash and reduces funding from the day after the adjusted payment date; sparse intervals correct funding for each intervening repayment. Bullet funding and arithmetic order stay unchanged.

## Persistence and Wind

- The bincode map is position-encoded: any change to `Bond`'s fields needs a new map file name in `io/persist.rs::map_path` (currently `bonds_info.v2.map`) plus a frozen struct for the previous layout (`BondV1`) that `load_legacy` migrates from. Never write the legacy file — un-upgraded binaries (Excel xl_bond) still use it.
- `download/wind.rs` (feature `wind`, Windows / Linux) is the native transport; `download/mod.rs` falls back to a registered host transport (WindPy in pybond) on failure or when the host prefers it. Native Wind and WindPy share `wind_info.rs` parsing, including `issue_price`; a failed fallback preserves the native error too.
- The Wind session is a process singleton pinned to one worker thread (`with_wind`); never construct `wind_rs::Wind` elsewhere. `wind_download_batch` sends one wss request per `WSS_CHUNK` codes — never loop per code.
- The Wind worker must stay cheap per Excel cell (xl_bond calls it from every recalculating cell, on many threads): after a connect failure it returns the cached error for `WIND_RETRY_COOLDOWN` seconds (default 60), and codes Wind returned no data for are cached as failures for 10 minutes. While a session is alive the worker pumps window messages (Windows) — `WindMatlab.ocx` is an STA ActiveX control and leaving it unpumped can hang other processes' broadcast `SendMessage` (whole-machine freeze). Don't revert to a plain blocking `recv()`.
- The Wind terminal must already be logged in before the first `wind_download`. Calling before login once crashed the process with `STATUS_STACK_BUFFER_OVERRUN` (Wind's own QR-login popup); if a download kills the process, check whether the terminal needs a fresh login first.
