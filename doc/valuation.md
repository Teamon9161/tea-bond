# Valuation conventions

Target: reproduce CNBD (中债估值) dirty price, YTM and duration from CNBD's own YTM. Where CNBD's published methodology and its data disagree, the data wins and the gap is recorded here. Code: `tea-bond/src/bond/pricing.rs` (summary in `tea-bond/src/bond/CLAUDE.md`).

References:
- 《中债收益率曲线及估值指标基本计算方法》, CNBD, 2026-06 (P020260611345324696905.pdf).
- 《中债价格指标产品基本计算方法（2013年版）》, reprinted in 中国基金估值标准（2017）附件二, pp. 145–148: https://fg.amac.org.cn/governmentrules_3854/zcgz_zlgz/jjtgjfw/zlgz_jjfw_gzyw/202408/P020240828618877115329.pdf
- Wind 债券计算器规则说明 (2024-02-28). Wind's own conventions (annual compounding for every bond ≤ 1 year, duration `D/(1+y)`) differ from CNBD; they are not a target.

## Conventions

### One discount model for every metric

`Bond::discount(date)` returns a `Discount`; price, YTM, Macaulay and modified duration all come from it, so modified duration is exactly `-P'(y)/P`.

| Case | Formula | Time |
|------|---------|------|
| Coupon bond, more than one flow left | `Σ CF_i / (1+y/f)^(w+i)` | `w` = days to next nominal coupon date / days in current period, **both excluding Feb 29**; duration time `(w+i)/f` |
| Exactly one flow left: coupon bond in its last period, zero-coupon (贴现), one-time interest (利随本清) | `A / (1+y·t)`; modified duration `t/(1+y·t)` | `t` below |
| Zero-coupon / one-time with `t > 1` | `A / (1+y)^t`; modified duration `t/(1+y)` | `t` below |

`payment` = nominal date (maturity, or the last scheduled flow of an amortizing bond) rolled forward with the **interbank (IB) calendar** for every market; IB make-up working weekends (调休, e.g. 2024-04-07, 2025-09-28) are business days. Days are counted over `[date, payment)`. On or after the payment date `t = 0`: price = amount, YTM = NaN.

- Coupon bond in its last period, one-time interest: `t = (days − Feb 29s) / 365`.
- Zero-coupon (贴现): `t = days / TY`, TY = actual length of the interest year `[carry + k years, carry + k+1 years)` containing `date` (366 when it contains a Feb 29, even if the remaining interval does not).

The three rules (single flow without Feb 29, zero-coupon `D/TY`, Feb-29-free `w` and AI) look inconsistent but each is what CNBD's numbers show; the 2026 document's literal "TY = current interest year" holds only for zero-coupon bonds.

Amounts `A`: coupon bond = final coupon + principal; zero-coupon = 100; one-time = `par + C·par·interest_years(maturity)` (Act/Act: whole years from carry date + remaining fraction / that year's days; fixed bases: days / basis).

Do not reintroduce SSE payment dates, a 366-day year for coupon / one-time bonds, or per-code holiday exceptions.

### Accrued interest

- IB coupon bond: `C/f · t/TS`, t = days in `[last coupon date, date)` and TS = days in the coupon period, **both excluding Feb 29** (so Feb 29 and Mar 1 carry the same accrued interest). The 2026 CNBD document writes plain actual days; the data says otherwise.
- Exchange coupon bond: `C · (t+1)/365`.
- Zero-coupon: `(100 − issue_price) · t/T` (T = carry to maturity days). A missing `issue_price` is an error, never treated as 0 or 100.
- One-time interest: `C · par · interest_years(date)`; at maturity this equals the interest paid. Act/Act = whole interest years K + t/TY with Feb 29 dropped from both t and TY (Feb 29 never accrues, even as the carry date).

### Coupon schedule

k-th coupon date = carry date + k × period months (anchored). Iterated `+ months` clamps month ends permanently (05-31 → 11-30 → 05-30). Evidence: CNBD 2026-12-03, 1205 semiannual bonds with carry day 29–31: AI error > 0.001 went from 195 bonds to 0 (max 5e-5).

## Evidence

Method unless stated: IB treasury / policy-bank / local-government bonds, fixed rate, no early repayment; price from the CNBD YTM and compare with the CNBD dirty price; tolerance 1e-4 (CNBD prints 4 decimals).

### Single-flow time `t`

- **Leap day excluded.** Valuations on 2024-02-01 and 02-28 with payment after Feb 29 (776 obs): actual/365 matched 0, TY = 366 matched 1, "actual minus Feb 29 / 365" matched about 94% (the rest were calendar cases). 2024-03-05 (interest year contains Feb 29, remaining interval doesn't) is still /365.
- **Half-open interval.** Valued on 2024-02-29, CNBD does not count that day (380/386 match).
- **IB calendar.** 2024 three dates: IB roll + leap rule gives p99 error 0.00006. 2025 three dates: IB 1466/1466, SSE roll misses 19 (make-up working weekends).
- **Fixtures** in `last_period_tests.rs`: 140215.IB 2024-02-01 (131 days after dropping Feb 29), 2005965.IB 2025-09-01 (pays on IB working Sunday 2025-09-28), 2005030.IB, 260401.IB (one-time), 259960.IB (zero-coupon).

### Zero-coupon vs one-time single-flow time

Same 13 valuation dates, remaining ≤ 1 year, price within 1.01e-4:

| Kind | Interest year has Feb 29 | Obs | Feb 29 dropped, /365 | days / TY | days / 365 |
|---|---|---|---|---|---|
| Zero-coupon | no | 273 | 272 | 272 | 272 |
| Zero-coupon | yes | 65 | 6 | **65** | 10 |
| One-time | no | 255 | 254 | 254 | 254 |
| One-time | yes | 76 | **67** | 3 | 36 |

Fixture: 239977.IB 2024-02-01 (carry 2023-12-04, 32 days): `100/(1+0.016838·32/366) = 99.8530` = CNBD. Implied CNBD days for the misses under /365 were exactly `D·365/366` (123 → 122.66, 32 → 31.91). Bonds issued after 2024-02-29 (249911, 249912) use 365. Remaining one-time misses: 240002, 809133, 809184 (unexplained, ~0.004).

### Multi-period fraction `w`

Coupon bonds with ≥ 2 flows, current period containing 2024-02-29. Tolerance scales with duration because CNBD prints YTM to 1e-4 %: `5e-5 + years · 105 · 0.5e-6`.

| Freq | Date | Obs | `d/TS` actual | `d/TS` without Feb 29 |
|---|---|---|---|---|
| annual | 2024-02-01 | 165 | 11 | **159** |
| annual | 2024-02-28 | 181 | 14 | **175** |
| annual | 2024-03-05 | 176 | 9 | **170** |
| annual | 2024-11-01 | 63 | 10 | **59** |
| annual | 2025-04-01 (no leap) | 189 | 184 | 184 |
| semiannual | 2024-02-01 / 02-28 / 03-05 | 107 / 128 / 126 | 26 / 30 / 36 | 31 / 25 / 25 |
| semiannual | 2025-04-01 / 2026-06-01 (no leap) | 143 / 155 | 51 / 152 | 51 / 152 |

Annual bonds settle it. Semiannual bonds miss on 2024 *and* 2025-04-01 under either formula (median bias: actual −0.004, Feb-29-free ≈ 0), so their gap has another cause — see open questions. The Feb-29-free rule is applied to every frequency, the same day count as the AI, which is verified for semiannual bonds. Fixture: 140217.IB 2024-02-01, `w = 153/365`, dirty 117.0817.

### 2024-01 → 2026-12 cross-section (13 valuation dates)

Final code; amortizing bonds excluded; dirty tolerance `5e-5 + duration · 105 · 0.5e-6` (CNBD YTM rounding), AI tolerance 1.01e-4 (difference of two 4-decimal prices). In brackets: before this round of fixes.

| Kind | Obs | Dirty | AI |
|------|-----|-------|----|
| Coupon, last period | 8734 | 8643 | 8718 (6269) |
| One-time interest | 334 | 323 | 260 → all 2024 misses fixed afterwards (below) |
| Zero-coupon | 338 | 337 (277) | 338 |

One-time AI was fixed after this run: on 2024-02-01 … 2025-01-06 / 2025-09-01, `K + t_noleap/TY_noleap` matched every observation (e.g. 18/18, 18/18, 12/12 on 2024-02-01 / 03-05 / 07-01 for interest years containing Feb 29), the old `K + t/TY` matched 0–1 per date. Remaining one-time dirty misses: 240002, 809133, 809184 (~0.004, unexplained).

YTM round trip (price → YTM) error < 1e-13 everywhere.

Coupon misses: almost all are payment dates in a year whose official holiday schedule was not yet published on the valuation date. CNBD rolls with the calendar it had at the time; we use the final calendar. E.g. 2025-05-31 / 06-01 valued 2024-07 / 2024-11 (2025 Dragon Boat unknown; CNBD paid 06-02, we 06-03); 2025-09-27 / 28 valued 2024-11-01 (make-up Sunday 09-28 unknown); all 2027 payments valued in 2026 (CNBD's 2027 calendar has weekends plus statutory holiday days only: Spring Festival only to 02-08, no Labour Day bridge, 09-26 / 10-09 not working days). Six quarterly floaters (210213, 2102002, 210409, 220214, 240213, 240214; interest type 501001000) are off by 0.06–0.11 because the validation used their current coupon; floaters are out of scope. 090011.IB (2024 dates) is the only unexplained fixed-rate miss.

### IB coupon accrued interest

CNBD AI = dirty − clean, coupon bonds valued 2024-02-01 … 2025-04-01 (tolerance 1.01e-4):

| Coupon period | Freq | Obs | `t/TS` actual | Feb 29 excluded from t and TS | `C·t_noleap/365` |
|---|---|---|---|---|---|
| no Feb 29 | annual | 1692 | 1692 | 1692 | 1692 |
| no Feb 29 | semiannual | 217 | 217 | 217 | 4 |
| contains Feb 29 | annual | 2441 | 26 | **2441** | 2441 |
| contains Feb 29 | semiannual | 32 | 0 | **32** | 0 |

From 2025 on the old formula already matched (no leap periods). Fixtures: 140215.IB (3.1414 on 2024-02-01, 3.5173 on both 02-29 and 03-01) in `last_period_tests.rs`; 230026.IB 2024-02-20 = 0.6417 in the futures tests. CFFEX delivery accrued interest (`tf_evaluator`, invoice price) keeps actual days per the exchange rule.

### Multi-period duration

Time weight `(w+i)/f` (was `remaining days/365 + i/f`, inconsistent with the price's compounding). 17 multi-period amortizing bonds on 2026-12-03: mean absolute duration error 0.00183886 → 0.0000222742, max 0.00393264 → 0.0000503897. Against `b_anal_vobp_cnbd` (`duration · dirty / 10000`): mean error 0.0000238 → 0.0000202. 646 reference bonds unchanged in price bit for bit.

## Open questions

- **As-of holiday calendar.** CNBD uses the calendar known on the valuation date (provisional for unpublished years). Matching that would need calendar versions with publication dates; not implemented. Recheck 2027 payments once CNBD loads the full 2027 schedule (expected early 2027): they should then match the IB calendar.
- **One-year, multi-flow bonds with a rolled payment date.** 1705146.IB (2026-11-23 … 12-03) and others match annual compounding on actual payment dates `Σ CF/(1+y)^t` instead of the periodic formula, starting the day the remaining life drops to 365 days. Earlier classification used SSE rolls and explained 135/141; it must be redone with the IB calendar and the as-of calendar effect before any rule is adopted. 17 multi-period amortizing bonds get much worse under annual compounding, so it is not a global rule.
- **Semiannual multi-period bonds before mid-2025.** On 2024 dates and 2025-04-01 only about a third of semiannual coupon bonds match CNBD under any `w` tried (e.g. 230026.IB 2024-04-23 misses by 0.007), while 2026-06-01 matches 152/155. Possibly a CNBD method change in 2025; not investigated.
- **Exchange AI and Feb 29.** Exchange conventions skip Feb 29 for accrual; `C·(t+1)/365` does not yet.
- **Coupon allocation.** The 2026 document distinguishes equal-per-period vs actual-day coupon allocation for AI; the code chooses by market only.
- **YTM bracket.** Multi-period YTM is solved by bisection in [1e-4, 0.3]; a true yield outside it silently converges to the nearest bound (negative yields are reported as 0.0001).
- **Not implemented.** Convexity (`P''/P`), floater rate-duration / spread-duration from the CNBD document.
