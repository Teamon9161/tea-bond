# Reusable Code Patterns

<!-- Add patterns here. Reference from subdirectory CLAUDE.md files instead of duplicating. -->

- Offline pybond integration tests must set **both** `BONDS_INFO_PATH` (JSON directory) and `BONDS_INFO_MAP` (bincode map base path, actual v2 file uses `.v2.map`) to temporary paths before importing/using the extension. Rust caches and Wind fallback state are process-global: run mocked WindPy cases in a fresh subprocess, so collected tests neither load/write user maps nor leak fake transports into unrelated tests.
