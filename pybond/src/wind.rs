//! WindPy only transports Wind responses; field mapping stays in tea-bond.
use pyo3::prelude::*;
use tea_bond::wind_info;
use tea_bond::{Amortization, Bond};

pub struct WindPyFallback;
impl wind_info::WindFallback for WindPyFallback {
    fn preferred(&self) -> bool {
        std::env::var("PYBOND_WIND_SOURCE").is_ok_and(|s| s.eq_ignore_ascii_case("wind"))
    }
    fn download(&self, codes: &[&str]) -> anyhow::Result<Vec<anyhow::Result<Bond>>> {
        Python::attach(|py| -> PyResult<_> {
            let download = py.import("pybond.download")?;
            let data: String = download
                .getattr("_fetch_bonds_json")?
                .call1((codes.to_vec(),))?
                .extract()?;
            let bonds: Vec<Bond> = serde_json::from_str(&data)
                .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))?;
            Ok(bonds.into_iter().map(Ok).collect())
        })
        .map_err(Into::into)
    }
    fn amortization(&self, codes: &[String]) -> anyhow::Result<Vec<Option<Vec<Amortization>>>> {
        Python::attach(|py| -> PyResult<_> {
            let data: String = py
                .import("pybond.download")?
                .getattr("_fetch_amortizations_json")?
                .call1((codes.to_vec(),))?
                .extract()?;
            serde_json::from_str(&data)
                .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))
        })
        .map_err(Into::into)
    }
}

#[pyfunction]
#[pyo3(signature = (code, fields_json, schedule_json=None))]
pub fn _parse_wind_bond(
    code: &str,
    fields_json: &str,
    schedule_json: Option<&str>,
) -> PyResult<String> {
    let fields = serde_json::from_str(fields_json)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))?;
    let mut bond = wind_info::parse_bond(&fields, code)?;
    if let Some(json) = schedule_json {
        let schedule = serde_json::from_str(json)
            .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))?;
        wind_info::set_amortization(&mut bond, schedule)?;
    }
    serde_json::to_string(&bond).map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))
}

/// Replace cached data before constructing PyBond (which otherwise prefers stale entries).
#[pyfunction]
#[pyo3(signature = (data, path=None, save=true))]
pub fn _load_downloaded_bonds(
    data: &str,
    path: Option<std::path::PathBuf>,
    save: bool,
) -> PyResult<Vec<crate::bond::PyBond>> {
    let bonds: Vec<Bond> = serde_json::from_str(data)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))?;
    persist_downloads(bonds, path, save)
}

pub(crate) fn persist_downloads(
    bonds: Vec<Bond>,
    path: Option<std::path::PathBuf>,
    save: bool,
) -> PyResult<Vec<crate::bond::PyBond>> {
    for bond in &bonds {
        bond.validate_amortization()?;
    }
    for (i, bond) in bonds.iter().enumerate() {
        if save {
            bond.save_json(Bond::get_json_save_path(bond.bond_code(), path.as_deref()))?;
        }
        bond.save_disk(save && i + 1 == bonds.len())?;
    }
    Ok(bonds.into_iter().map(Into::into).collect())
}
