# Inbox — Uncertain Inferences

<!-- Items here are NOT authoritative. Promote to decisions.md or patterns.md only after user confirmation. -->

## 2026-12-04 还本计划的 Wind 数据来源（未核实）

- 用户在 Wind 多维数据“含权债要素”里手工查到的字段：`prepaymentdate`（提前还本日，参数 0）、`prepayportion`（提前还本比例，参数 0）、
  `prepaymethod`（提前还本方式）、`clause` / `clauseabbr`（特殊条款全文 / 缩写）、`clauseitem`（指定条款文字，参数如“赎回”）。
  推测 `prepaymentdate` / `prepayportion` 的参数是还本序号（0 或 1 起），逐笔取回即可组成结构化还本计划——**未实测**，序号起点、
  空值表现、比例是“占发行额”还是“占剩余额”都要先用 2671117.IB（第 11～20 年每年 10%）和 2171394.IB（已还 60%）验证。
- Wind AI 给的 `clause_amortization`、`cshflow` 指标名同样未核实。
- Wind 底库镜像（DolphinDB `dfs://ods_pkey_wind` / `cbondspecialconditions`，`B_INFO_PROVISIONTYPE='债券提前偿还条款'`，正文在 BLOB `B_INFO_CONTENT`）
  有条款原文，15322 条；中债估值表里的 1587 只地方债约 500 种文本模板，正则解析前几类模板覆盖 1246 只，且与中债剩余本金逐只吻合。可作为兜底来源。

## 2026-12-04 Wind 还本计划来源实测结果（WindPy，已登录终端）

- `wss prepaymethod`：分期还本券有值（如“减面额”），子弹券为空 —— 可在主批量 wss 里顺带识别。`clauseabbr` 为 `Pr`、`clause` 为“债券提前偿还”。
- `wss prepaymentdate / prepayportion`：试了无参数、N=0/1/2、index/rank/no/number/sn/nth/period/seq/tradeDate 等，全部返回空（1899-12-30 / None），参数名未知，**不可用**。
- `wset("cashflow", "windcode=<code>")`：**可用**。返回完整生命周期现金流（含已付部分，加 startdate 结果不变），列为
  `cash_flows_date, accrued_interest_per_cny100par, accrued_principal_per_cny100par, cash_flows_per_cny100_par, cf_type, coupon_rate`；
  日期为名义日（不顺延），本金按每 100 元原始面值、合计 100。只支持单只代码，每次约 70～430ms。
  取 principal>0 的行即为还本计划；用它算出的 `Bond::cash_flows` 与 Wind 的逐期利息/本金对 2005930、2171394、2671117、199465、2205748 逐期一致（利息差 < 1e-6）。
- 月末付息日漂移：2026-12-03 中债估值中月末（29～31 日）起息的半年付券 1205 只（不含未识别的分期还本券），现算法应计利息偏差 > 0.001 的 195 只；
  改为“起息日 + 6k 个月”的锚点算法后 0 只（最大 5e-5，即中债四位小数舍入）。
