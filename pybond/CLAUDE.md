# pybond

## Purpose

PyO3 crate that exposes `tea-bond` pricing, futures, calendars, persistence, and Polars plugin functions to Python.

## Stack

- `src/` implements the compiled Python extension and Polars plugin bindings in Rust.
- `pybond/` contains the Python package wrappers, FFI helpers, Numba integrations, and type stubs.
- `tests/` covers Python-facing behavior, including decimal handling.

## Conventions

- Keep Rust-facing Python APIs aligned with `pybond/pybond/pybond.pyi` and the wrapper modules under `pybond/pybond/`.
- Build this package from the repository root with `cd pybond && maturin develop --release`. If it fails with os error 32, a running Python (Jupyter kernel, uvicorn) has `pybond/pybond/pybond.pyd` loaded: rename/move the loaded `.pyd` aside (Windows allows renaming a loaded DLL) and rerun instead of killing the user's processes.
- Amortization (`Bond.amortization`, `cash_flows`, `wal`, `remain_principal`) is computed in `tea-bond`; vectorized paths (`pl.Bonds`, `pd.Bonds`, ctypes `ffi`) pick it up automatically. New FFI functions are additive only — existing `bond-ffi` C signatures are used by Excel's xl_bond and must not change.
- `src/wind.rs` registers the lazy WindPy fallback for core downloads and amortization resolution, including Polars. `PYBOND_WIND_SOURCE=wind` bypasses native Wind. All field interpretation and plan validation stays in `tea-bond::wind_info`.
- `pybond/pybond/` wrappers stay thin over the Rust extension and the FFI layer; shared expression / plugin helpers live in `polars_utils.py`. Update `pybond.pyi` when public Python-facing classes, methods or signatures change.
- Setters mutate the shared cached bond, so every instance of the same code sees the change — intended (see `doc/decisions.md`), don't "fix" it to copy-on-write.
- `Bond.from_json` goes through the Rust serde parser (same fields as the cached json files) into a detached `CachedBond` (never the cached bond of the same code, never registered until `save`) and returns an instance of the calling class; only `amortization` is applied afterwards through its setter so it accepts every supported format.
- Offline integration tests must set **both** `BONDS_INFO_PATH` (json directory) and `BONDS_INFO_MAP` (bincode map base path; the actual v2 file uses `.v2.map`) to temporary paths before importing the extension. Rust caches and the Wind fallback state are process-global: run mocked WindPy cases in a fresh subprocess so tests neither load/write user maps nor leak fake transports into other tests.
