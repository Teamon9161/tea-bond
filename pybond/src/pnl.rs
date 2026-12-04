use pyo3_polars::derive::polars_expr;
use serde::Deserialize;
use std::path::PathBuf;
use tea_bond::pnl::{self, BondTradePnlOpt, Fee, PnlReport};
use tevec::export::arrow as polars_arrow;
use tevec::export::polars::prelude::*;
use tevec::prelude::{IsNone, Vec1Collect};

macro_rules! auto_cast {
    // for one expression
    ($arm: ident ($se: expr)) => {
        if let DataType::$arm = $se.dtype() {
            $se
        } else {
            &$se.cast(&DataType::$arm)?
        }
    };
    // for multiple expressions
    ($arm: ident ($($se: expr),*)) => {
        ($(
            if let DataType::$arm = $se.dtype() {
                $se
            } else {
                &$se.cast(&DataType::$arm)?
            }
        ),*)
    };
}

#[allow(clippy::useless_conversion)] // needed for support polars version below 0.43
pub fn pnl_report_vec_to_series(reports: &[PnlReport]) -> Series {
    use tevec::export::polars::prelude::*;
    let pos: Float64Chunked = reports
        .iter()
        .map(|t| t.pos.to_opt())
        .collect_trusted_vec1();
    let avg_price: Float64Chunked = reports
        .iter()
        .map(|t| t.avg_price.to_opt())
        .collect_trusted_vec1();
    let pnl: Float64Chunked = reports
        .iter()
        .map(|t| t.pnl.to_opt())
        .collect_trusted_vec1();
    let realized_pnl: Float64Chunked = reports
        .iter()
        .map(|t| t.realized_pnl.to_opt())
        .collect_trusted_vec1();
    let pos_price: Float64Chunked = reports
        .iter()
        .map(|t| t.pos_price.to_opt())
        .collect_trusted_vec1();
    let unrealized_pnl: Float64Chunked = reports
        .iter()
        .map(|t| t.unrealized_pnl.to_opt())
        .collect_trusted_vec1();
    let coupon_paid: Float64Chunked = reports
        .iter()
        .map(|t| t.coupon_paid.to_opt())
        .collect_trusted_vec1();
    let amt: Float64Chunked = reports
        .iter()
        .map(|t| t.amt.to_opt())
        .collect_trusted_vec1();
    let fee: Float64Chunked = reports
        .iter()
        .map(|t| t.fee.to_opt())
        .collect_trusted_vec1();
    let capital: Float64Chunked = reports
        .iter()
        .map(|t| t.capital.to_opt())
        .collect_trusted_vec1();
    let avg_capital_spread: Float64Chunked = reports
        .iter()
        .map(|t| t.avg_capital_spread.to_opt())
        .collect_trusted_vec1();
    let principal_paid: Float64Chunked = reports
        .iter()
        .map(|t| t.principal_paid.to_opt())
        .collect_trusted_vec1();
    let res: StructChunked = StructChunked::from_series(
        "pnl_report".into(),
        pos.len(),
        [
            pos.into_series().with_name("pos".into()),
            pnl.into_series().with_name("pnl".into()),
            avg_price.into_series().with_name("avg_price".into()),
            realized_pnl.into_series().with_name("realized_pnl".into()),
            pos_price.into_series().with_name("pos_price".into()),
            unrealized_pnl
                .into_series()
                .with_name("unrealized_pnl".into()),
            coupon_paid.into_series().with_name("coupon_paid".into()),
            amt.into_series().with_name("amt".into()),
            fee.into_series().with_name("fee".into()),
            capital.into_series().with_name("capital".into()),
            avg_capital_spread
                .into_series()
                .with_name("avg_capital_spread".into()),
            principal_paid
                .into_series()
                .with_name("principal_paid".into()),
        ]
        .iter(),
    )
    .unwrap();
    res.into_series()
}

fn get_pnl_output_type(_input_fields: &[Field]) -> PolarsResult<Field> {
    let dtype = DataType::Struct(vec![
        Field::new("pos".into(), DataType::Float64),
        Field::new("pnl".into(), DataType::Float64),
        Field::new("avg_price".into(), DataType::Float64),
        Field::new("realized_pnl".into(), DataType::Float64),
        Field::new("pos_price".into(), DataType::Float64),
        Field::new("unrealized_pnl".into(), DataType::Float64),
        Field::new("coupon_paid".into(), DataType::Float64),
        Field::new("amt".into(), DataType::Float64),
        Field::new("fee".into(), DataType::Float64),
        Field::new("capital".into(), DataType::Float64),
        Field::new("avg_capital_spread".into(), DataType::Float64),
        Field::new("principal_paid".into(), DataType::Float64),
    ]);
    Ok(Field::new("pnl_report".into(), dtype))
}

#[derive(Deserialize)]
pub struct PyBondTradePnlOpt {
    pub bond_info_path: Option<PathBuf>,
}

impl PyBondTradePnlOpt {
    fn into_rs_opt(self, begin_state: PnlReport, multiplier: f64, fee: Fee) -> BondTradePnlOpt {
        BondTradePnlOpt {
            bond_info_path: self.bond_info_path,
            multiplier,
            fee,
            begin_state,
        }
    }
}

#[polars_expr(output_type_func=get_pnl_output_type)]
fn calc_bond_trade_pnl(inputs: &[Series], kwargs: PyBondTradePnlOpt) -> PolarsResult<Series> {
    let (
        symbol,
        time,
        qty,
        clean_price,
        clean_close,
        state,
        multiplier,
        fee,
        capital_rate,
        capital_spread,
    ) = if inputs.len() == 10 {
        (
            &inputs[0],
            inputs[1].clone(),
            inputs[2].clone(),
            inputs[3].clone(),
            &inputs[4],
            &inputs[5],
            &inputs[6],
            &inputs[7],
            &inputs[8],
            &inputs[9],
        )
    } else {
        assert_eq!(inputs.len(), 8);
        let (symbol, trade, clean_close, state, multiplier, fee, capital_rate, capital_spread) = (
            &inputs[0], &inputs[1], &inputs[2], &inputs[3], &inputs[4], &inputs[5], &inputs[6],
            &inputs[7],
        );
        let time = trade.struct_()?.field_by_name("time")?;
        let qty = trade.struct_()?.field_by_name("qty")?;
        let clean_price = trade.struct_()?.field_by_name("price")?;
        (
            symbol,
            time,
            qty,
            clean_price,
            clean_close,
            state,
            multiplier,
            fee,
            capital_rate,
            capital_spread,
        )
    };
    let (symbol, fee) = auto_cast!(String(symbol, fee));
    let symbol = if let Some(s) = symbol.str()?.iter().next() {
        s
    } else {
        return Ok(pnl_report_vec_to_series(&[]));
    };
    let fee = fee
        .str()?
        .iter()
        .next()
        .flatten()
        .map(|f| serde_json::from_str(f).unwrap())
        .unwrap_or_default();
    let (qty, clean_price, clean_close, multiplier, capital_rate, capital_spread) =
        auto_cast!(Float64(
            &qty,
            &clean_price,
            clean_close,
            multiplier,
            capital_rate,
            capital_spread
        ));
    let multiplier = multiplier.f64()?.iter().next().flatten().unwrap_or(1.);
    let time = match time.dtype() {
        DataType::Date => time.clone(),
        _ => time.cast(&DataType::Date)?,
    };
    let state = state.struct_()?;
    let begin_state = PnlReport {
        pos: state
            .field_by_name("pos")?
            .cast(&DataType::Float64)?
            .f64()?
            .first()
            .unwrap_or(0.),
        avg_price: state
            .field_by_name("avg_price")?
            .cast(&DataType::Float64)?
            .f64()?
            .first()
            .unwrap_or(0.),
        pnl: state
            .field_by_name("pnl")?
            .cast(&DataType::Float64)?
            .f64()?
            .first()
            .unwrap_or(0.),
        realized_pnl: state
            .field_by_name("realized_pnl")?
            .cast(&DataType::Float64)?
            .f64()?
            .first()
            .unwrap_or(0.),
        pos_price: state
            .field_by_name("pos_price")?
            .cast(&DataType::Float64)?
            .f64()?
            .first()
            .unwrap_or(0.),
        unrealized_pnl: state
            .field_by_name("unrealized_pnl")?
            .cast(&DataType::Float64)?
            .f64()?
            .first()
            .unwrap_or(0.),
        coupon_paid: state
            .field_by_name("coupon_paid")?
            .cast(&DataType::Float64)?
            .f64()?
            .first()
            .unwrap_or(0.),
        amt: state
            .field_by_name("amt")?
            .cast(&DataType::Float64)?
            .f64()?
            .first()
            .unwrap_or(0.),
        fee: state
            .field_by_name("fee")?
            .cast(&DataType::Float64)?
            .f64()?
            .first()
            .unwrap_or(0.),
        // added in 0.4.15 version, should be optional
        avg_capital_spread: if let Ok(s) = state.field_by_name("avg_capital_spread") {
            s.cast(&DataType::Float64)?.f64()?.first().unwrap_or(0.)
        } else {
            0.
        },
        // added in 0.4.15 version, should be optional
        capital: if let Ok(s) = state.field_by_name("capital") {
            s.cast(&DataType::Float64)?.f64()?.first().unwrap_or(0.)
        } else {
            0.
        },
        // 分期还本券收回的本金, 新增字段, 旧的 begin_state 没有
        principal_paid: if let Ok(s) = state.field_by_name("principal_paid") {
            s.cast(&DataType::Float64)?.f64()?.first().unwrap_or(0.)
        } else {
            0.
        },
    };
    let len = qty.len();
    let capital_rate: Option<std::borrow::Cow<Float64Chunked>> = if capital_rate.len() == 1 {
        let cr = capital_rate.f64()?.first();
        if let Some(cr) = cr {
            if cr.is_nan() || cr == 0. {
                None
            } else {
                Some(std::borrow::Cow::Owned(
                    std::iter::repeat_n(Some(cr), len).collect(),
                ))
            }
        } else {
            None
        }
    } else {
        Some(std::borrow::Cow::Borrowed(capital_rate.f64()?))
    };
    let capital_spread: Option<std::borrow::Cow<Float64Chunked>> = if capital_spread.len() == 1 {
        let cs = capital_spread.f64()?.first();
        if let Some(cs) = cs {
            if cs.is_nan() || cs == 0. {
                None
            } else {
                Some(std::borrow::Cow::Owned(
                    std::iter::repeat_n(Some(cs), len).collect(),
                ))
            }
        } else {
            None
        }
    } else {
        Some(std::borrow::Cow::Borrowed(capital_spread.f64()?))
    };
    let profit_vec = pnl::calc_bond_trade_pnl(
        symbol,
        &time.date()?,
        qty.f64()?,
        clean_price.f64()?,
        clean_close.f64()?,
        capital_rate.as_deref(),
        capital_spread.as_deref(),
        &kwargs.into_rs_opt(begin_state, multiplier, fee),
    )
    .map_err(|e| PolarsError::ComputeError(e.to_string().into()))?;
    let out = pnl_report_vec_to_series(&profit_vec);
    Ok(out)
}

fn get_trading_output_type(input_fields: &[Field]) -> PolarsResult<Field> {
    let dtype = DataType::Struct(vec![
        Field::new("time".into(), input_fields[0].dtype().clone()),
        Field::new("price".into(), DataType::Float64),
        Field::new("qty".into(), DataType::Float64),
    ]);
    Ok(Field::new("pnl_report".into(), dtype))
}

#[polars_expr(output_type_func=get_trading_output_type)]
fn trading_from_pos(inputs: &[Series], mut kwargs: pnl::TradeFromPosOpt) -> PolarsResult<Series> {
    use pyo3_polars::export::polars_core::utils::CustomIterTools;
    use tevec::export::polars::prelude::*;
    let keep_shape = kwargs.keep_shape.unwrap_or_default();
    let (time, pos, open, finish_price, cash, multiplier, qty_tick) = (
        &inputs[0], &inputs[1], &inputs[2], &inputs[3], &inputs[4], &inputs[5], &inputs[6],
    );
    let (pos, open, finish_price, cash, multiplier, qty_tick) =
        auto_cast!(Float64(pos, open, finish_price, cash, multiplier, qty_tick));
    if let Some(p) = finish_price.f64()?.iter().next() {
        kwargs.finish_price = p
    };
    if let Some(m) = multiplier.f64()?.iter().next() {
        kwargs.multiplier = m.unwrap_or(1.)
    };
    if let Some(q) = qty_tick.f64()?.iter().next() {
        kwargs.qty_tick = q.unwrap_or(1.)
    };
    let res = match time.dtype() {
        DataType::Date => {
            let trade_vec = pnl::trading_from_pos(
                time.date()?.physical(),
                pos.f64()?,
                open.f64()?,
                cash.f64()?,
                &kwargs,
            );
            let time = if keep_shape {
                time.clone()
            } else {
                let time: Int32Chunked = trade_vec
                    .iter()
                    .map(|t| t.as_ref().and_then(|t| t.time))
                    .collect_trusted();
                time.into_date().into_series()
            };
            let price: Float64Chunked = trade_vec
                .iter()
                .map(|t| t.as_ref().map(|t| t.price))
                .collect_trusted();
            let price = price.into_series();
            let qty: Float64Chunked = trade_vec
                .iter()
                .map(|t| t.as_ref().map(|t| t.qty))
                .collect_trusted();
            StructChunked::from_series(
                "trade".into(),
                time.len(),
                [
                    time.with_name("time".into()),
                    price.into_series().with_name("price".into()),
                    qty.into_series().with_name("qty".into()),
                ]
                .iter(),
            )
            .unwrap()
            .into_series()
        }
        _ => {
            let time_ca = time.datetime()?;
            let trade_vec = pnl::trading_from_pos(
                time_ca.physical(),
                pos.f64()?,
                open.f64()?,
                cash.f64()?,
                &kwargs,
            );
            let time = if keep_shape {
                time.clone()
            } else {
                let time_unit = time_ca.time_unit();
                let time_zone = time_ca.time_zone();
                let time: Int64Chunked = trade_vec
                    .iter()
                    .map(|t| t.as_ref().and_then(|t| t.time))
                    .collect_trusted();
                time.into_datetime(time_unit, time_zone.clone())
                    .into_series()
            };
            let price: Float64Chunked = trade_vec
                .iter()
                .map(|t| t.as_ref().map(|t| t.price))
                .collect_trusted();
            let price = price.into_series();
            let qty: Float64Chunked = trade_vec
                .iter()
                .map(|t| t.as_ref().map(|t| t.qty))
                .collect_trusted();
            StructChunked::from_series(
                "trade".into(),
                time.len(),
                [
                    time.with_name("time".into()),
                    price.into_series().with_name("price".into()),
                    qty.into_series().with_name("qty".into()),
                ]
                .iter(),
            )
            .unwrap()
            .into_series()
        }
    };
    Ok(res)
}
