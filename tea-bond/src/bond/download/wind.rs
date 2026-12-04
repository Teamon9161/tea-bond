//! 通过本机 Wind 终端下载债券信息（Windows / Linux）。
//!
//! 相比爬取公开网页，Wind 的字段更全，且银行间和交易所走同一套接口，
//! 发行价（`issue_issueprice`）也只有这条路径能拿到。

use crate::bond::{Amortization, Bond};
use super::super::wind_info::{WIND_FIELDS, WSS_CHUNK};
use anyhow::{Result, anyhow, bail, ensure};
use std::collections::HashMap;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use wind_rs::{Data, Wind};

/// Wind 查不到的债券，在这段时间内直接返回上次的错误，不再重复请求
const BOND_FAILURE_TTL: Duration = Duration::from_secs(600);

/// 会话线程上的状态
#[derive(Default)]
struct WorkerState {
    session: Option<Wind>,
    /// 最近一次连接失败的时间和原因，冷却期内不再尝试连接
    connect_failure: Option<(Instant, String)>,
}

type Job = Box<dyn FnOnce(&mut WorkerState) + Send>;

/// Wind 的底层库是进程级单例，Windows 的 COM 组件还要求在创建它的线程上调用，
/// 所以会话固定住在一个专属线程里，所有请求排队送过去。
fn worker() -> &'static Sender<Job> {
    static WORKER: OnceLock<Sender<Job>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        std::thread::Builder::new()
            .name("tea-bond-wind".into())
            .spawn(move || {
                let mut state = WorkerState::default();
                loop {
                    #[cfg(target_os = "windows")]
                    let job = if state.session.is_some() {
                        // Wind 的 COM 组件是带窗口的 ActiveX 控件，所在的单线程套间必须
                        // 持续泵消息：否则它的窗口不响应，其他程序向所有顶层窗口
                        // 群发 SendMessage（如资源管理器双击打开文件时的 DDE 广播）
                        // 会被一直挂住，表现为整机卡死。
                        use std::sync::mpsc::RecvTimeoutError;
                        match rx.recv_timeout(Duration::from_millis(20)) {
                            Ok(job) => job,
                            Err(RecvTimeoutError::Timeout) => {
                                pump_messages();
                                continue;
                            }
                            Err(RecvTimeoutError::Disconnected) => break,
                        }
                    } else {
                        match rx.recv() {
                            Ok(job) => job,
                            Err(_) => break,
                        }
                    };
                    #[cfg(not(target_os = "windows"))]
                    let Ok(job) = rx.recv() else { break };
                    job(&mut state);
                }
            })
            .expect("Failed to spawn wind worker thread");
        tx
    })
}

/// 处理本线程消息队列里积压的窗口消息
#[cfg(target_os = "windows")]
fn pump_messages() {
    use std::ffi::c_void;

    #[repr(C)]
    struct Msg {
        hwnd: *mut c_void,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt: [i32; 2],
        private: u32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn PeekMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32, remove: u32)
        -> i32;
        fn TranslateMessage(msg: *const Msg) -> i32;
        fn DispatchMessageW(msg: *const Msg) -> isize;
    }
    const PM_REMOVE: u32 = 1;

    unsafe {
        let mut msg = std::mem::zeroed::<Msg>();
        while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// 连接失败后的冷却时间，默认 60 秒
///
/// Excel 等宿主会对每个单元格各发一次请求；终端未启动或未登录时，如果每次都重新
/// 等满连接超时，几百个单元格就要排队等几个小时。冷却期内直接返回上次的错误。
fn retry_cooldown() -> Duration {
    let secs = std::env::var("WIND_RETRY_COOLDOWN")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(60);
    Duration::from_secs(secs)
}

/// Wind 查不到的债券代码及其失败时间、原因
fn failed_bonds() -> &'static Mutex<HashMap<String, (Instant, String)>> {
    static FAILED: OnceLock<Mutex<HashMap<String, (Instant, String)>>> = OnceLock::new();
    FAILED.get_or_init(Default::default)
}

/// 该代码最近是否已在 Wind 查询失败过，是则返回当时的错误
fn recent_bond_failure(code: &str) -> Option<anyhow::Error> {
    let failed = failed_bonds().lock().unwrap_or_else(|p| p.into_inner());
    failed
        .get(code)
        .filter(|(at, _)| at.elapsed() < BOND_FAILURE_TTL)
        .map(|(_, msg)| anyhow!("{msg}"))
}

fn remember_bond_failure(code: &str, err: &anyhow::Error) {
    failed_bonds()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(code.to_string(), (Instant::now(), format!("{err:#}")));
}

/// 连接超时，默认 20 秒（WindPy 默认 120 秒，对下载来说太久）
fn connect_timeout() -> Duration {
    let secs = std::env::var("WIND_CONNECT_TIMEOUT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(20);
    Duration::from_secs(secs)
}

/// 在 Wind 会话线程上执行一次请求，会话按需建立并复用
fn with_wind<T, F>(f: F) -> Result<T>
where
    F: FnOnce(&Wind) -> Result<T> + Send + 'static,
    T: Send + 'static,
{
    let (tx, rx) = channel();
    worker()
        .send(Box::new(move |state: &mut WorkerState| {
            let res = (|| -> Result<T> {
                if state.session.is_none() {
                    if let Some((at, msg)) = &state.connect_failure {
                        let cooldown = retry_cooldown();
                        if at.elapsed() < cooldown {
                            bail!(
                                "{msg} (Wind connect failed {}s ago, retry after {}s cooldown)",
                                at.elapsed().as_secs(),
                                cooldown.as_secs()
                            );
                        }
                    }
                    match Wind::builder().timeout(connect_timeout()).connect() {
                        Ok(wind) => {
                            state.session = Some(wind);
                            state.connect_failure = None;
                        }
                        Err(e) => {
                            state.connect_failure = Some((Instant::now(), e.to_string()));
                            return Err(e.into());
                        }
                    }
                }
                f(state.session.as_ref().unwrap())
            })();
            // 终端退出或断线时丢弃会话，下次请求重连
            if res.is_err() && state.session.as_ref().is_some_and(|w| !w.is_connected()) {
                state.session = None;
            }
            let _ = tx.send(res);
        }))
        .map_err(|_| anyhow!("Wind worker thread is down"))?;
    rx.recv()
        .map_err(|_| anyhow!("Wind worker thread panicked"))?
}

/// 是否带提前还本（分期还本）条款：wss `prepaymethod` 有值（如“减面额”）即是，子弹券为空
fn has_prepayment_clause(data: &Data, code: &str) -> bool {
    data.at(0, code, "prepaymethod")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.trim().is_empty())
}

/// 从 Wind 现金流数据集取一只券的还本计划
///
/// `wset("cashflow", "windcode=...")` 给出完整生命周期的现金流（含已支付部分，与估值日无关），
/// `accrued_principal_per_cny100par` 是每 100 元原始面值在该日偿还的本金，日期为名义付息日。
/// 只取本金这一列：利息由 `Bond::cash_flows` 按还本计划自己算（已逐期核对与 Wind 一致）。
/// 到期一次还清的计划由共享校验层归一为子弹券。
fn fetch_amortization(wind: &Wind, code: &str) -> Result<Vec<Amortization>> {
    let data = wind.wset("cashflow", format!("windcode={code}"))?;
    let (rows, fields) = (data.codes().len(), data.fields().len());
    ensure!(rows > 0 && fields > 0, "Wind returns no cash flow for bond {code}");
    let col = |name: &str| {
        data.field_index(name)
            .ok_or_else(|| anyhow!("Wind cash flow of {code} has no field {name}"))
    };
    let (date_col, principal_col) = (col("cash_flows_date")?, col("accrued_principal_per_cny100par")?);
    let mut schedule = Vec::new();
    for row in 0..rows {
        let principal = data.get(0, row, principal_col).and_then(|v| v.as_f64()).unwrap_or(0.);
        if principal == 0. {
            continue;
        }
        let date = data.get(0, row, date_col).and_then(|v| {
            v.as_date()
                .or_else(|| v.as_str().and_then(|s| chrono::NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok()))
        });
        let date = date.ok_or_else(|| anyhow!("Invalid cash flow date of bond {code} in row {row}"))?;
        schedule.push(Amortization::new(date, principal));
    }
    Ok(schedule)
}

fn parse_bond(data: &Data, code: &str) -> Result<Bond> {
    let fields = super::super::wind_info::WIND_FIELDS
        .split(',')
        .map(|field| {
            let value = data
                .at(0, code, field)
                .map(|v| match v {
                    wind_rs::Value::Empty => serde_json::Value::Null,
                    wind_rs::Value::Str(s) => serde_json::Value::String(s.clone()),
                    wind_rs::Value::Date(_) => {
                        serde_json::json!(v.as_date().map(|d| d.to_string()))
                    }
                    _ => serde_json::json!(v.as_f64()),
                })
                .unwrap_or(serde_json::Value::Null);
            (field.to_string(), value)
        })
        .collect();
    super::super::wind_info::parse_bond(&fields, code)
}

impl Bond {
    /// 从本机 Wind 终端下载单只债券的信息
    ///
    /// `code` 需带市场后缀，如 `240012.IB` / `019733.SH`
    pub fn wind_download(code: &str) -> Result<Bond> {
        let mut bonds = Self::wind_download_batch(&[code])?;
        bonds.pop().unwrap()
    }

    /// 批量下载多只债券的信息，逐只返回结果
    ///
    /// wss 支持多代码多字段，一次请求就能取回整批（不是逐只循环）。
    /// 实测单次请求上限在 5000~10000 只之间，超限会直接报错而不是静默截断，
    /// 所以按 [`WSS_CHUNK`] 分批，留足余量。
    pub(super) fn wind_download_batch_native(codes: &[&str]) -> Result<Vec<Result<Bond>>> {
        let options = format!(
            "tradeDate={}",
            chrono::Local::now().date_naive().format("%Y%m%d")
        );
        // 最近查不到的代码直接复用上次的错误，只请求其余的
        let mut bonds: Vec<Option<Result<Bond>>> = codes
            .iter()
            .map(|code| recent_bond_failure(code).map(Err))
            .collect();
        let pending: Vec<usize> = (0..codes.len()).filter(|&i| bonds[i].is_none()).collect();
        for chunk in pending.chunks(WSS_CHUNK) {
            let query: Vec<String> = chunk.iter().map(|&i| codes[i].to_string()).collect();
            let request = query.clone();
            let options = options.clone();
            let data = with_wind(move |wind| Ok(wind.wss(request, WIND_FIELDS, options)?))?;
            for (&i, code) in chunk.iter().zip(&query) {
                let bond = parse_bond(&data, code);
                if let Err(e) = &bond {
                    remember_bond_failure(code, e);
                }
                bonds[i] = Some(bond);
            }
        }
        // 带提前还本条款的券(一般只占少数)再逐只取还本计划; 取不到时保持未知, 不影响下载本身
        let pending: Vec<(usize, String)> = bonds
            .iter()
            .enumerate()
            .filter_map(|(i, b)| match b {
                Some(Ok(b)) if b.amortization.is_none() => {
                    Some((i, codes[i].to_string()))
                }
                _ => None,
            })
            .collect();
        if !pending.is_empty() {
            let request: Vec<String> = pending.iter().map(|(_, c)| c.clone()).collect();
            match with_wind(move |wind| Ok(fetch_amortization_many(wind, &request))) {
                Ok(schedules) => {
                    for ((i, code), schedule) in pending.iter().zip(schedules) {
                        if let Some(Ok(bond)) = &mut bonds[*i] {
                            set_amortization(bond, code, schedule);
                        }
                    }
                }
                // 基础信息已经取到, 还本计划保持未知, 下次读取时会再补
                Err(e) => eprintln!("Warning: failed to load amortization schedules from Wind: {e:#}"),
            }
        }
        Ok(bonds.into_iter().map(Option::unwrap).collect())
    }

    /// 查询一批债券的还本计划，结果与 `codes`(Wind 代码) 一一对应：
    /// `Some(vec![])` 为子弹券，`Some(计划)` 为分期还本券，`None` 为 Wind 查不到该券。
    ///
    /// 先用一次 wss 取 `prepaymethod` 筛出带提前还本条款的券（按 [`WSS_CHUNK`] 分批），
    /// 只对这些券逐只查 wset 现金流。Wind 连接 / wss 请求失败时返回 `Err`。
    pub(crate) fn wind_amortization_batch(codes: &[String]) -> Result<Vec<Option<Vec<Amortization>>>> {
        let mut out: Vec<Option<Vec<Amortization>>> = vec![None; codes.len()];
        let mut pending: Vec<usize> = Vec::new();
        for (chunk_idx, chunk) in codes.chunks(WSS_CHUNK).enumerate() {
            let request: Vec<String> = chunk.to_vec();
            let data = with_wind(move |wind| {
                Ok(wind.wss(request, "sec_name,prepaymethod", ())?)
            })?;
            for (j, code) in chunk.iter().enumerate() {
                let i = chunk_idx * WSS_CHUNK + j;
                // Wind 查不到的代码整行为空: 保持未知
                if data.at(0, code, "sec_name").is_none_or(|v| v.is_empty()) {
                    continue;
                }
                if has_prepayment_clause(&data, code) {
                    pending.push(i);
                } else {
                    out[i] = Some(Vec::new());
                }
            }
            if !pending.is_empty() {
                let request: Vec<String> = pending.iter().map(|&i| codes[i].clone()).collect();
                let schedules = with_wind(move |wind| Ok(fetch_amortization_many(wind, &request)))?;
                for (&i, schedule) in pending.iter().zip(schedules) {
                    out[i] = schedule.ok();
                }
                pending.clear();
            }
        }
        Ok(out)
    }
}

/// 在 Wind 会话线程上逐只取还本计划（wset 不支持一次查多只）
fn fetch_amortization_many(
    wind: &Wind,
    request: &[String],
) -> Vec<Result<Vec<Amortization>>> {
    request
        .iter()
        .map(|code| fetch_amortization(wind, code))
        .collect()
}

/// 校验后写入还本计划；取不到或校验不过时保持未知（按子弹券计算）并提示
fn set_amortization(bond: &mut Bond, code: &str, schedule: Result<Vec<Amortization>>) {
    let result = schedule.and_then(|schedule| super::super::wind_info::set_amortization(bond, schedule));
    match result {
        Ok(()) => (),
        Err(e) => eprintln!(
            "Warning: Bond {code} has a prepayment clause but its amortization schedule \
             could not be loaded from Wind ({e:#}); it is priced as a bullet bond for now"
        ),
    }
}
