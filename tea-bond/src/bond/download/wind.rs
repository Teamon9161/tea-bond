//! 通过本机 Wind 终端下载债券信息（Windows / Linux）。
//!
//! 相比爬取公开网页，Wind 的字段更全，且银行间和交易所走同一套接口，
//! 发行价（`issue_issueprice`）也只有这条路径能拿到。

use crate::SmallStr;
use crate::bond::{Bond, BondDayCount, CouponType, InterestType, Market};
use anyhow::{Result, anyhow, bail};
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use wind_rs::{Data, Wind};

const WIND_FIELDS: &str = "sec_name,carrydate,maturitydate,interesttype,couponrate,\
     actualbenchmark,coupon,interestfrequency,latestpar,issue_issueprice";

/// 单次 wss 请求的代码数上限
const WSS_CHUNK: usize = 1000;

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

/// Wind 代码的市场后缀
pub(super) fn market_suffix(market: Market) -> &'static str {
    match market {
        Market::IB => "IB",
        Market::SH | Market::SSE => "SH",
        Market::SZ | Market::SZE => "SZ",
    }
}

fn get_coupon_type(typ: &str) -> Result<CouponType> {
    match typ {
        "附息" => Ok(CouponType::CouponBear),
        "到期一次还本付息" => Ok(CouponType::OneTime),
        "贴现" => Ok(CouponType::ZeroCoupon),
        typ => bail!("Cannot infer coupon type from Wind: {}", typ),
    }
}

fn get_interest_type(typ: &str) -> Result<InterestType> {
    match typ {
        "固定利率" => Ok(InterestType::Fixed),
        "浮动利率" => Ok(InterestType::Floating),
        "累进利率" => Ok(InterestType::Progressive),
        "零息" => Ok(InterestType::Zero),
        typ => bail!("Cannot infer interest type from Wind: {}", typ),
    }
}

#[inline]
fn round(f: f64, precision: i32) -> f64 {
    let factor = 10f64.powi(precision);
    (f * factor).round() / factor
}

fn parse_bond(data: &Data, code: &str) -> Result<Bond> {
    // Wind 对查不到的代码不报错，整行返回空值
    let get = |field: &str| data.at(0, code, field).filter(|v| !v.is_empty());
    let field = |name: &'static str| {
        get(name).ok_or_else(|| anyhow!("Wind returns no {} for bond {}", name, code))
    };

    let cp_type = get_coupon_type(field("coupon")?.as_str().unwrap_or_default())?;
    // Wind 把贴现债的利率类型也标成"固定利率"，与 china_money / wind_sql 的口径对齐成零息
    let interest_type = if let CouponType::ZeroCoupon = cp_type {
        InterestType::Zero
    } else {
        get_interest_type(field("interesttype")?.as_str().unwrap_or_default())?
    };
    let (base_rate, rate_spread) = if let InterestType::Floating = interest_type {
        bail!("Get base rate & rate spread for floating bond from Wind is not implemented yet");
    } else {
        (None, None)
    };
    let inst_freq = match cp_type {
        CouponType::CouponBear => field("interestfrequency")?
            .as_i64()
            .ok_or_else(|| anyhow!("Invalid interest frequency for bond {}", code))?
            as i32,
        CouponType::OneTime => 1,
        CouponType::ZeroCoupon => 0,
    };
    let day_count = get("actualbenchmark")
        .and_then(|v| v.as_str())
        .map(|s| {
            BondDayCount::from_str(s).unwrap_or_else(|_| {
                eprintln!("Unknown day count {s} for bond {code}, use default");
                BondDayCount::default()
            })
        })
        .unwrap_or_default();
    let market = code
        .split_once('.')
        .and_then(|(_, m)| m.parse::<Market>().ok())
        .unwrap_or_default();

    Ok(Bond {
        bond_code: SmallStr::new(code),
        mkt: market,
        abbr: field("sec_name")?.to_string().into(),
        par_value: get("latestpar").and_then(|v| v.as_f64()).unwrap_or(100.),
        cp_type,
        interest_type,
        // Wind 的票面利率是百分数
        cp_rate: round(
            field("couponrate")?
                .as_f64()
                .ok_or_else(|| anyhow!("Invalid coupon rate for bond {}", code))?
                * 0.01,
            8,
        ),
        base_rate,
        rate_spread,
        inst_freq,
        carry_date: field("carrydate")?
            .as_date()
            .ok_or_else(|| anyhow!("Invalid carry date for bond {}", code))?,
        maturity_date: field("maturitydate")?
            .as_date()
            .ok_or_else(|| anyhow!("Invalid maturity date for bond {}", code))?,
        day_count,
        issue_price: get("issue_issueprice").and_then(|v| v.as_f64()),
    })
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
    pub fn wind_download_batch(codes: &[&str]) -> Result<Vec<Result<Bond>>> {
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
        Ok(bonds.into_iter().map(Option::unwrap).collect())
    }
}
