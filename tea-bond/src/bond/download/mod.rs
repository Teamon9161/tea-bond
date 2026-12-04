// china_money / sse public-web fallbacks are unused for now — Wind is the only
// download path. Left on disk (not `mod`-included) so they're easy to bring back.
#[cfg(all(feature = "wind", any(target_os = "linux", target_os = "windows")))]
mod wind;

use super::Bond;
use anyhow::{Result, bail};

/// 向 Wind 查询一批债券的还本计划，结果与 `bonds` 一一对应（含义见 `wind_amortization_batch`）
pub(crate) fn wind_amortization(bonds: &[&Bond]) -> Result<Vec<Option<Vec<super::Amortization>>>> {
    let codes: Vec<String> = bonds
        .iter()
        .map(|b| wind_code(b.bond_code()))
        .collect::<Result<_>>()?;
    let mut results = with_fallback(
        || {
            #[cfg(all(feature = "wind", any(target_os = "linux", target_os = "windows")))]
            let result = Bond::wind_amortization_batch(&codes);
            #[cfg(not(all(feature = "wind", any(target_os = "linux", target_os = "windows"))))]
            let result: Result<Vec<Option<Vec<super::Amortization>>>> =
                Err(anyhow::anyhow!("Wind is not available on this platform"));
            result
        },
        |fallback| fallback.amortization(&codes),
    )?;
    anyhow::ensure!(
        results.len() == bonds.len(),
        "Wind returned {} plans for {} bonds",
        results.len(),
        bonds.len()
    );
    for (bond, plan) in bonds.iter().zip(&mut results) {
        if let Some(schedule) = plan {
            if let Err(e) =
                super::wind_info::normalize_amortization(schedule, Some(bond.maturity_date))
            {
                eprintln!(
                    "Warning: invalid Wind amortization for {}: {e:#}",
                    bond.bond_code()
                );
                *plan = None;
            }
        }
    }
    Ok(results)
}

fn wind_code(code: &str) -> Result<String> {
    let (bare, market) = code.split_once('.').unwrap_or((code, "IB"));
    let suffix = match market.parse::<super::Market>()? {
        super::Market::IB => "IB",
        super::Market::SH | super::Market::SSE => "SH",
        super::Market::SZ | super::Market::SZE => "SZ",
    };
    Ok(format!("{bare}.{suffix}"))
}

fn with_fallback<T>(
    native: impl FnOnce() -> Result<T>,
    f: impl FnOnce(&dyn super::wind_info::WindFallback) -> Result<T>,
) -> Result<T> {
    run_with_fallback(native, super::wind_info::fallback(), f)
}

fn run_with_fallback<T>(
    native: impl FnOnce() -> Result<T>,
    fallback: Option<&dyn super::wind_info::WindFallback>,
    f: impl FnOnce(&dyn super::wind_info::WindFallback) -> Result<T>,
) -> Result<T> {
    if let Some(fallback) = fallback.filter(|f| f.preferred()) {
        return f(fallback);
    }
    native().or_else(|native_error| {
        let Some(fallback) = fallback else {
            return Err(native_error);
        };
        f(fallback)
            .map_err(|e| anyhow::anyhow!("Rust Wind: {native_error:#}; WindPy fallback: {e:#}"))
    })
}

impl Bond {
    pub async fn download(code: &str) -> Result<Bond> {
        let mut bonds = Self::download_batch(&[code])?;
        bonds.pop().unwrap()
    }

    /// Download fresh metadata, preserving input order and returning per-code errors.
    pub fn download_batch(codes: &[&str]) -> Result<Vec<Result<Bond>>> {
        let codes: Vec<String> = codes.iter().map(|c| wind_code(c)).collect::<Result<_>>()?;
        let refs: Vec<&str> = codes.iter().map(String::as_str).collect();
        Self::wind_download_batch(&refs)
    }

    pub fn wind_download_batch(codes: &[&str]) -> Result<Vec<Result<Bond>>> {
        if codes.is_empty() {
            return Ok(Vec::new());
        }
        let bonds = with_fallback(
            || {
                #[cfg(all(feature = "wind", any(target_os = "linux", target_os = "windows")))]
                let result = Self::wind_download_batch_native(codes);
                #[cfg(not(all(
                    feature = "wind",
                    any(target_os = "linux", target_os = "windows")
                )))]
                let result: Result<Vec<Result<Bond>>> = Err(anyhow::anyhow!(
                    "Native Wind download is not available on this platform"
                ));
                result
            },
            |fallback| fallback.download(codes),
        )?;
        anyhow::ensure!(
            bonds.len() == codes.len(),
            "Wind returned {} results for {} bonds",
            bonds.len(),
            codes.len()
        );
        Ok(bonds)
    }

    /// Make sure every bond `code` in `codes` is available in the local cache,
    /// deduplicating first and downloading whatever is missing from Wind in a
    /// single batch call. Errors (rather than silently degrading) if any code
    /// still can't be resolved afterwards — callers that vectorize over a bond
    /// column should call this once up front instead of tolerating missing
    /// bond info row by row.
    pub fn ensure_cached<'a>(codes: impl IntoIterator<Item = &'a str>) -> Result<()> {
        use std::collections::HashSet;

        let mut seen: HashSet<String> = HashSet::new();
        let mut missing: Vec<(String, super::Market)> = Vec::new();
        let mut bad_format: Vec<String> = Vec::new();
        let mut cached: Vec<std::sync::Arc<Bond>> = Vec::new();

        for code in codes {
            if code.is_empty() {
                continue;
            }
            let (bare, market_str) = code.split_once('.').unwrap_or((code, "IB"));
            let normalized = format!("{bare}.{market_str}");
            if !seen.insert(normalized.clone()) {
                continue;
            }
            if let Ok(bond) = Self::read_raw(&normalized, None, false) {
                cached.push(bond);
                continue;
            }
            match market_str.parse::<super::Market>() {
                Ok(market) => missing.push((normalized, market)),
                Err(_) => bad_format.push(normalized),
            }
        }

        if !bad_format.is_empty() {
            bail!(
                "Cannot resolve market for bond code(s): {}",
                bad_format.join(", ")
            );
        }
        // 已缓存但还本计划未知的券, 一次批量补全(不逐只查 Wind)
        super::resolve::resolve_cached_amortization(&cached)?;
        if missing.is_empty() {
            return Ok(());
        }

        println!(
            "Downloading {} bond(s) info from Wind: {}",
            missing.len(),
            missing
                .iter()
                .map(|(code, _)| code.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
        let code_refs: Vec<&str> = missing.iter().map(|(code, _)| code.as_str()).collect();
        let results = Self::download_batch(&code_refs)?;

        let mut ok_bonds: Vec<Bond> = Vec::with_capacity(missing.len());
        let mut failed: Vec<String> = Vec::new();
        for ((code, market), result) in missing.iter().zip(results) {
            match result {
                Ok(mut bond) => {
                    // Keep alias keys (SSE/SZE) readable by the subsequent row evaluation.
                    bond.bond_code = code.clone().into();
                    bond.mkt = *market;
                    ok_bonds.push(bond);
                }
                Err(e) => failed.push(format!("{code}: {e}")),
            }
        }
        // Persist to the in-memory cache immediately, flush to disk once at the end.
        for bond in &ok_bonds {
            bond.save_disk(false)?;
        }
        if let Some(last) = ok_bonds.last() {
            last.save_disk(true)?;
        }

        if !failed.is_empty() {
            bail!(
                "Failed to download {} bond(s) info from Wind:\n{}",
                failed.len(),
                failed.join("\n")
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::wind_info::WindFallback;
    use super::*;

    struct MockFallback {
        preferred: bool,
    }
    impl WindFallback for MockFallback {
        fn preferred(&self) -> bool {
            self.preferred
        }
        fn download(&self, _: &[&str]) -> Result<Vec<Result<Bond>>> {
            unreachable!()
        }
        fn amortization(
            &self,
            _: &[String],
        ) -> Result<Vec<Option<Vec<super::super::Amortization>>>> {
            unreachable!()
        }
    }

    #[test]
    fn fallback_dispatch_preserves_native_success_and_both_errors() {
        let fallback = MockFallback { preferred: false };
        let result = run_with_fallback(
            || Ok(42),
            Some(&fallback),
            |_| -> Result<i32> { panic!("must use native success") },
        );
        assert_eq!(result.unwrap(), 42);
        let result = run_with_fallback(
            || anyhow::bail!("native offline"),
            Some(&fallback),
            |_| Ok(43),
        );
        assert_eq!(result.unwrap(), 43);
        let result: Result<i32> = run_with_fallback(
            || anyhow::bail!("native offline"),
            Some(&fallback),
            |_| anyhow::bail!("python offline"),
        );
        let message = result.unwrap_err().to_string();
        assert!(message.contains("native offline") && message.contains("python offline"));
        let preferred = MockFallback { preferred: true };
        let result = run_with_fallback(
            || -> Result<i32> { panic!("must not start native Wind") },
            Some(&preferred),
            |_| Ok(44),
        );
        assert_eq!(result.unwrap(), 44);
        let native_only: Result<i32> =
            run_with_fallback(|| anyhow::bail!("native only"), None, |_| unreachable!());
        assert_eq!(native_only.unwrap_err().to_string(), "native only");
    }

    #[test]
    fn batch_empty_and_market_normalization_do_not_contact_wind() {
        assert!(Bond::download_batch(&[]).unwrap().is_empty());
        assert_eq!(wind_code("123456").unwrap(), "123456.IB");
        assert_eq!(wind_code("123456.SSE").unwrap(), "123456.SH");
        assert_eq!(wind_code("123456.SZE").unwrap(), "123456.SZ");
        assert!(wind_code("123456.invalid").is_err());
    }
}
