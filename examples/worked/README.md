# Worked example (Rust)

A self-contained Rust worked example for Decided. It is a member of the root
Cargo workspace (`decided-worked-examples`) and carries its own `wiki/`,
`evidence/`, and `sources.sql`. See the repository [`README.md`](../../README.md)
for the full CLI and contract documentation.

## Layout

- `Cargo.toml`, `src/lib.rs` — worked Rust call sites:
  - `imu_pipeline` uses `decided!("imu_cutoff", Hertz(40.0))` and
    `decided!("overload_drop_oldest", Overload::DropOldest)`.
  - `planning_values` uses `decided!("peak_flow", LitresPerSec(100.0))`,
    `open!("contact_time", assume: Minutes(30.0))`,
    `decided!("baffle_factor", 0.5)`, and
    `derive!("tank_volume", |flow, time, baffle| contact_volume(flow, time, baffle))`.
- `wiki/` — one Markdown note per ID:
  - `imu_sample_rate` — fact note with `sql check=rate-holds`.
  - `imu_cutoff` — `{{imu_cutoff}}`, rests on `imu_sample_rate`, mentions
    `overload_drop_oldest`, with `sql check=below-nyquist` and
    `sql check=noise-tolerable`.
  - `overload_drop_oldest`, `peak_flow`, `tank_layout`, `baffle_factor` (rests
    on `tank_layout`), and `tank_volume` — prose notes.
  - `contact_time` — open decision with `sql ready=pilot-results`.
- `evidence/imu.csv` — deterministic IMU sample rows with far-future
  timestamps so the rolling-window SQL checks stay stable.
- `sources.sql` — DuckDB views `imu` over `evidence/imu.csv` and an empty
  `pilot_runs` view that keeps the `pilot-results` ready query `WAITING`.

This Rust example has no artifact note; the Blood worked example
([`../blood/worked/README.md`](../blood/worked/README.md)) demonstrates
`artifact name=` provenance with `evidence_pilot_chart`.

## Running

Run the CLI from `examples/worked`. The default `wiki` and `sources.sql` paths
resolve to this example, and generated files go under
`examples/worked/plans/decided-mvp/build/`:

```bash
cd examples/worked

# Draft allows the provisional open decision; release rejects it and exits 1.
cargo run -p decided-cli -- wiki check --draft
cargo run -p decided-cli -- wiki check --release

# Write graph.json and manifest.json under plans/decided-mvp/build/.
cargo run -p decided-cli -- wiki graph
cargo run -p decided-cli -- wiki manifest

# Accept decisions explicitly (dependency order matters).
cargo run -p decided-cli -- wiki accept imu_sample_rate
cargo run -p decided-cli -- wiki accept imu_cutoff
cargo run -p decided-cli -- wiki accept overload_drop_oldest

# Inspect derived Beads work items without mutating Beads.
cargo run -p decided-cli -- wiki beads sync --dry-run
```

From the repository root, pass `--wiki-dir examples/worked/wiki --sources
examples/worked/sources.sql` (and put `--ledger`, `--lock-file`, and
`--artifact-root` under `examples/worked/plans/decided-mvp/build/` to keep
generated files in this example). Run `cargo test --workspace` from the
repository root.

## Generated files

`wiki check` appends to `ledger.duckdb` (`decided_ledger`);
`wiki accept` is the only path that writes `acceptance-locks.json`;
`wiki graph` and `wiki manifest` write `graph.json` and `manifest.json`. These
files live under `examples/worked/plans/decided-mvp/build/` and are generated
through the CLI/accept path; never hand-edit locks or ledgers.
