# Design decisions

Durable decisions outside pricing conventions (those live in `valuation.md`). Newest context first within each section; replace an entry when it changes instead of appending a contradicting one.

## Amortizing bonds

- **Quotes are per 100 original face.** All prices, accrued interest and cash-flow amounts are per 100 original face; never rescale by remaining principal. Evidence (CNBD 2026-12-03): 2171394.IB with 40 remaining has dirty 41.09, 173503.IB with 20 remaining has 20.50; 1246 amortizing local-government bonds priced from the CNBD yield match clean price within 0.01 (max 0.0057), modified duration within 1% for 1245.
- **Schedule format**: `principal` = amount repaid per 100 original face on that date; the schedule is complete (past repayments and the final one, sum 100, checked by `Bond::validate_amortization`). Remaining principal on a date = sum of repayments after that date; a repayment date counts as repaid.
- **`par_value`** stays Wind `latestpar` / `b_info_curpar` (outstanding face on the download day). It is ignored when a schedule exists; without one the bond is a bullet and results are bit-identical to before schedules existed.
- **Store the schedule, compute the cash flows.** `Bond::cash_flows` generates interest itself; Wind cash flows are only a cross-check (interest matches to 1e-6 on 2005930, 2171394, 2671117, 199465, 2205748). Storing Wind's cash flows would outsource the pricing convention and freeze valuation-date-dependent data (e.g. projected floater coupons) into the cache.
- **Three-state `amortization`**: `None` unknown / `Some([])` confirmed bullet / `Some(schedule)`. Legacy caches, Wind SQL, DuckDB and hand-written JSON are "unknown" and need no re-download: `Bond::read` resolves them (rules in `tea-bond/src/bond/CLAUDE.md`).
- **Wind source**: `wss prepaymethod` (non-empty, e.g. "减面额", means amortizing) then per-bond `wset("cashflow", "windcode=…")`, column `accrued_principal_per_cny100par` (nominal dates, per 100 original face, full life including paid flows; single code per call, ~70–430 ms). `wss prepaymentdate` / `prepayportion` return nothing for every parameter tried — don't use them. Fallback source if Wind is unavailable: the clause text in DolphinDB `dfs://ods_pkey_wind` / `cbondspecialconditions` (`B_INFO_PROVISIONTYPE='债券提前偿还条款'`, BLOB `B_INFO_CONTENT`); a regex over the most common templates covered 1246 CNBD local-government bonds and matched CNBD remaining principal for each.

## Treasury-futures deliverable bonds

Rules are reverse-engineered from the full CFFEX deliverable lists (Wind `CBondFSubjectCVF`, 147 contracts TF1312–TL2612, 1694 IB entries) against every IB treasury alive at each contract's delivery (reopening tranches and local-government bonds removed). Validated 2026-12-09 for all four products (TS1812–TS2612, TF1312–TF2612, T1509–T2612, TL2306–TL2612): `Future::is_deliverable(bond)` plus the two data-only conditions below reproduces every listed bond (0 missed) with 20 extra entries from 4 bonds; the previous term-only check missed 298 and added 158. `Future::is_deliverable` takes the bond (the coupon window needs its schedule) and is the only entry point; `TfEvaluator::is_deliverable` delegates to it.

- **Remaining term = actual days from the 1st of the delivery month to maturity / 365** (Wind `maturitydate`). Used only by the deliverable check; pricing and duration use `Bond`'s own year fractions and are unaffected. Year + month/12 + day/365 gets the boundary wrong: TF1806 / 160020.IB is 5.25 by months but 5.2548 by days and is not listed.
- **Historical term rules by contract month**: TF1312–TF1509 remaining 4–7 years, TF1512–TF1809 4–5.25 years, T1509–T1809 6.5–10.25 years, all with no issue-term limit (15- and 20-year bonds were listed). Current rules (issue term ≤ 7 / ≤ 10 years) apply from TF1812 / T1812; TS and TL have not changed.
- **Coupon window**: a bond paying a coupon from the 1st of the delivery month through the 11th **IB** business day after the last delivery day (inclusive) is not deliverable (custody transfer stops before coupon payment). The IB calendar (make-up weekends are business days) is required: with the exchange calendar TL2409 / 210005.IB (coupon Sat 2024-10-12, an IB make-up day) lands on day 11 and would be wrongly excluded. With the IB calendar the split is clean: day ≤ 11 never listed, day ≥ 12 always listed. A coupon on the 1st itself counts (T2303 / 220019.IB).
- **Last trading day** is the second Friday rolled forward over holidays (2013–2027 only 1606: 2016-06-10 → 06-13 and 1909: 2019-09-13 → 09-16). Delivery dates count trading days from it, so they are the same rolled or not.
- **Not checkable from `Bond`'s fields** (left to callers with listing data): listed on IB, SSE and SZSE (directed special bonds 1700001/1700002/2200001 and the 2007 special bonds trade only IB / BC) and listed by the last trading day (bonds issued in the delivery week, e.g. T1803 / 180005.IB); together these remove 63 entries. Remaining unexplained: 010007.IB and 030003.IB (2001 / 2003 issues, all three markets) are never listed although they qualify; 2400101.IB for T2409 and 2500101.IB for T2512 (IB-listed by the last trading day, exchange listing presumably later).

## PnL

- Bullet PnL keeps its original expressions and arithmetic order (`amortizing == false` path).
- Amortizing: each period's interest comes from `cash_flows` (on the period's opening principal) into `coupon_paid`; repaid principal goes to `principal_paid` and is deducted per unit from `pos_price` (cost recovery, not PnL). `pnl = pos×close + coupon_paid + principal_paid − amt − fee + capital`.
- Principal is booked, and funding switches, from the day after the adjusted payment date. Sparse records spanning a repayment keep the original funding expression and add back `repaid principal × days no longer funded`; bullets skip this correction.
- Cash flows are cached per coupon-period valuation base rather than generated once for the whole life, to keep the floating-point order of remaining-principal sums.
- Interest does not reduce `pos_price` (same as bullets): floating / realized PnL include received interest; add `coupon_paid` for total return.
- One-time-interest (利随本清) bonds book no periodic coupon; their interest is in the dirty price until maturity.

## Persistence

- **Upgrades need no user action.** A new release reads the previous map file and migrates it in memory; whatever the new code needs and the old cache lacks is filled on read (`bond/resolve.rs`): unknown amortization schedules, missing zero-coupon issue prices. Wind answers are batched and written to the new map; without Wind the process warns once and keeps working (bullet assumption; zero-coupon AI unavailable until Wind is reachable).

- The bincode map is position-encoded. Adding a field to `Bond` needs a new file name in `io/persist.rs::map_path` (currently `bonds_info.v2.map`) and a frozen struct of the previous layout to migrate from; the old file is read, never written, because un-upgraded hosts (Excel xl_bond) still use it.
- Python `Bond` setters write into the shared cached bond on purpose (user decision): changing a field of a bond code changes it for every `Bond` instance of that code, which matches "one bond, one set of terms". Only `Bond.from_json` builds an independent object. Caveat: `Bond()` with an empty code also shares one cached entry.
- `Bond.from_json` (pybond) builds a detached bond holding exactly the given fields: it neither returns an already-cached bond of the same code nor registers itself in the cache until `save` is called.

## Wind download

- `bond/wind_info.rs` is the only Wind field-mapping, rate-rounding and schedule-validation layer; WindPy only transports wss / wset responses. JSON writes `cp_rate` (still reads legacy `cp_rate_1st`). A single principal flow at maturity is validated (sum 100) and normalized to a bullet.
- pybond registers a lazy WindPy fallback used when native Wind fails or the platform lacks it, covering scalar, Polars batch and schedule resolution. Rust / C hosts without pybond have no Python dependency. `PYBOND_WIND_SOURCE=wind` skips native Wind.
- New bonds fetch basic fields and `prepaymethod` in one wss call; legacy caches only fetch `sec_name,prepaymethod`. Batches are de-duplicated and split into chunks of 1000; a failed wset never marks a bond as a confirmed bullet.
- Python has a single entry point, `Bond.download(code_or_list, ...)` (user decision): a str/int returns one bond, a list returns a list in input order (a one-element list still returns a list, `[]` returns `[]`). The internal PyO3 batch bridge is `_download_bonds`. Batch calls keep the input `.SSE` / `.SZE` cache keys (Wind is queried with `.SH` / `.SZ`).
