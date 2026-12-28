# Microgrid proof-obligation example

This nested example shows Decided's proof-obligation layer, admissible ranges,
evidence checks, open decisions, status propagation, locks, Beads integration,
and drills on a deterministic islanded solar microgrid.

The example is self-contained under `examples/microgrid/` (its own `wiki/`,
`sources.sql`, evidence, and lock files) while its controller, simulator, and
proof-checker crates are members of the root Cargo workspace so they share the
root target cache and offline dependencies.

## Layout

- `crates/controller/` — pure deterministic `dispatch()`, range-typed units with
  `impl Admissible`, `ControllerConfig`, wiki-backed `decided!`/`open!`/`derive!`
  call sites, and unit tests.
- `crates/sim/` — `microgrid-sim`, deterministic seed-42 evidence generator with
  `baseline`, `spike`, `long-outage`, `heatwave`, and `pilot-ready` scenarios.
- `crates/proofs/` — `microgrid-proofs`, a self-contained exhaustive checker for
  the five controller invariants over threshold/timer and configuration-region
  abstractions, with counterexample witnesses and negative tests.
- `wiki/` — baseline decisions, open decisions with ready queries, derived
  values, evidence notes with SQL checks, and five proof-claim notes.
- `sources.sql` — DuckDB views over `evidence/*.csv`.
- `evidence/` — checked-in deterministic seed-42 CSVs; the two pilot tables are
  header-only until populated.
- `plans/decided-mvp/build/` — checked-in baseline acceptance and proof locks.
- `scripts/drill.sh` — all seven propagation drills against a temporary copy.

## Commands from `examples/microgrid`

All commands below are run from `examples/microgrid/` and use the root Cargo
workspace. Add `--json` to `wiki check`, `wiki prove`, `wiki accept`, or
`wiki beads sync` for machine-readable output.

### Generate evidence

```bash
# Regenerate the checked-in deterministic baseline evidence (seed 42):
cargo run -q -p microgrid-sim

# Write another deterministic scenario to a temporary directory instead:
cargo run -q -p microgrid-sim -- --scenario spike --out /tmp/microgrid-spike
cargo run -q -p microgrid-sim -- --scenario long-outage --out /tmp/microgrid-long-outage
cargo run -q -p microgrid-sim -- --scenario heatwave --out /tmp/microgrid-heatwave
cargo run -q -p microgrid-sim -- --scenario pilot-ready --out /tmp/microgrid-pilot-ready
```

### Run proofs

The proof commands in the wiki notes run from this example root and read the
same `Admissible` range constants as the controller:

```bash
cargo run -q -p microgrid-proofs
cargo run -q -p microgrid-proofs -- dispatch_never_sheds_critical
cargo run -q -p microgrid-proofs -- dispatch_power_within_limits
cargo run -q -p microgrid-proofs -- dispatch_soc_bounds
cargo run -q -p microgrid-proofs -- generator_hysteresis
cargo run -q -p microgrid-proofs -- shed_order

# Execute all declared proof blocks, record proof ledger rows, and refresh
# plans/decided-mvp/build/proof-locks.json:
cargo run -q -p decided-cli -- wiki prove
cargo run -q -p decided-cli -- wiki prove --json
# Or select named checks only:
cargo run -q -p decided-cli -- wiki prove dispatch-never-sheds-critical
```

### Draft, release, and explicit acceptance

```bash
# Draft passes and reports five PASS proofs plus WAITING ready queries:
cargo run -q -p decided-cli -- wiki check --draft --json
# Release rejects the seven provisional baseline notes:
cargo run -q -p decided-cli -- wiki check --release --json

# Explicit acceptance records the current note/value/dependency hashes in
# plans/decided-mvp/build/acceptance-locks.json (only `wiki accept` writes it):
cargo run -q -p decided-cli -- wiki accept <note-id>
```

Baseline draft exits `0` with five `PASS` proofs and ready queries `WAITING`.
Baseline release exits `1` because the provisional baseline notes
(`critical_load_audit`, `critical_load_kw`, `site_solar_yield`,
`required_pv_kwp`, and three proof notes) are rejected.

To close the two open decisions explicitly:

1. Populate `evidence/critical_load_audit.csv` and
   `evidence/pilot_irradiance.csv`.
2. Confirm the ready queries report `READY` with `wiki check --draft --json`.
3. Edit `crates/controller/src/lib.rs` to change the `open!` call sites for
   `critical_load_kw` and `site_solar_yield` to `decided!` (and carry the values
   as `Decided<T>`), remove the resolved `sql ready=` blocks from the two notes,
   and update the note prose if needed.
4. Refresh proofs after any controller source edit with `wiki prove`.
5. Explicitly accept each affected note, for example:

   ```bash
   cargo run -q -p decided-cli -- wiki accept critical_load_kw
   cargo run -q -p decided-cli -- wiki accept site_solar_yield
   cargo run -q -p decided-cli -- wiki accept critical_load_audit
   cargo run -q -p decided-cli -- wiki accept required_pv_kwp
   ```

6. Re-run `wiki check --release --json`; it exits `0` once no note is
   `PROVISIONAL` and all checks/proofs pass.

### Beads sync dry-run

```bash
# Show the work items sync would create/update/reopen without mutating Beads:
cargo run -q -p decided-cli -- wiki beads sync --dry-run --json
```

`wiki beads sync` computes the same status/proof report as `wiki check` and
maps failed checks to `failed-check`, non-`PASS` proofs to `failed-proof`,
`SUSPECT` notes to `suspect-decision`, open decisions to `open-decision`, and
`READY` queries to `ready-query` items. Items are deduplicated by
`(note_id, issue_kind)` (with check name for `failed-proof`). Passing `--bd
<path>` or setting `DECIDED_BD_BIN` selects another `bd` binary; the drill uses
an isolated stub in a temporary state file so it never touches the real Beads
store.

### Drills

```bash
bash scripts/drill.sh
```

`drill.sh` copies the current working tree to a temporary directory and runs
every mutation, `wiki check`/`wiki prove`/`wiki accept`/`wiki beads sync`
command there. Checked-in wiki notes, evidence CSVs, acceptance/proof locks,
and ledgers are never mutated. It asserts explicit exit codes, note/proof/query
statuses, acceptance lock behavior, and Beads issue counts/actions for all
seven drills:

1. **Baseline:** draft exits `0` with `proved=5`, all queries `WAITING`, and no
   check/proof failures; release exits `1` and rejects exactly the provisional
   notes.
2. **Long outage:** extending `evidence/outage.csv` past
   `max_expected_outage_hours` makes `outage_profile` `FAIL` (check failure
   wins over lock staleness) and marks downstream `max_expected_outage_hours`
   `SUSPECT`; `wiki check` exits `1`.
3. **Chemistry/capacity change:** editing the `battery_chemistry` note and the
   `battery_capacity_kwh` decided value (20 → 25 kWh) reports both
   `UNACCEPTED` and their dependents (`charge_rate_limit`,
   `discharge_rate_limit`, `usable_battery_kwh`, `max_charge_kw`,
   `max_discharge_kw`, `autonomy_days`) `SUSPECT`; acceptance locks are not
   modified automatically.
4. **Load spike:** adding a 9.5 kW load row makes `site_load_profile` `FAIL`
   and `peak_load_kw`/`nightly_load_kwh` `SUSPECT`. A Beads dry-run proposes
   exactly one `failed-check` item (`would_create`); applying to the isolated
   stub and rerunning dry-run reports it `unchanged` with one stored dedup key.
5. **Pilot ready and acceptance:** populating both pilot CSVs flips both ready
   queries to `READY` while still `PROVISIONAL`. Converting both `open!` call
   sites to `decided!`, removing the resolved ready blocks, refreshing proofs
   with `wiki prove`, and explicitly accepting the affected notes clears every
   `PROVISIONAL` status; release then exits `0` with all notes `OK`.
6. **Proof freshness and failure:** appending a comment to a proof source file
   makes proofs `STALE` and `wiki check` exit `1`; `wiki prove` refreshes all
   five proofs to `PASS` and check exits `0`. Deliberately breaking generator
   minimum-runtime hysteresis makes `generator_hysteresis` `FAIL` while the
   other four pass; Beads dry-run proposes exactly one `failed-proof` item.
7. **Admissible range:** setting `battery_capacity_kwh` to 150 kWh (outside
   the scanned `Kwh` range `[0, 100]`) makes `wiki check` exit `1` with the
   `outside admissible range` diagnostic before any query runs.

## How the obligations work

### Proof blocks

Each proof note has one trusted fenced declaration, for example:

````markdown
```proof check=dispatch-never-sheds-critical
component = microgrid_controller::dispatch
harness = dispatch_never_sheds_critical
sources = crates/controller/src/lib.rs, crates/proofs/src/lib.rs, crates/proofs/src/main.rs
command = cargo run -q -p microgrid-proofs -- dispatch_never_sheds_critical
```
````

`check=<name>` is unique per note and `component`, `harness`, `sources`, and
`command` are required. `sources` are relative to the example root (the
directory containing `wiki/`); directories hash all `.rs` files beneath them in
sorted order. `wiki prove` hashes the canonical proof declaration plus those
source inputs, executes each command with `sh -c` from the example root,
appends one row per run to `decided_proof_ledger`, and atomically updates
`plans/decided-mvp/build/proof-locks.json` (`decided.proof-locks.v1`).

`wiki check` never executes proof commands. It compares stored records to
current input hashes and reports `PASS`, `FAIL` (stored command failure),
`STALE` (previously passed, inputs changed or unreadable), or `MISSING` (never
run). Any non-`PASS` proof makes its note `FAIL` and makes `wiki check` exit
`1` in draft and release modes; dependents of that note become `SUSPECT`.

### Admissible ranges

The numeric unit types implement the shared `decided::Admissible` trait once;
the controller re-exports it (`pub use decided::Admissible;`) so example callers
keep importing `microgrid_controller::Admissible`:

```rust
// crates/decided/src/admissible.rs (re-exported by microgrid-controller)
pub trait Admissible {
    const MIN: f64;
    const MAX: f64;
}

impl Admissible for Kwh {
    const MIN: f64 = 0.0;
    const MAX: f64 = 100.0;
}
```

The source scanner extracts `impl Admissible for <Unit>` bounds into the graph
and manifest `admissible_ranges`. `wiki check` rejects decided/open values
outside their unit range before executing SQL. Macro call sites, wiki notes,
and the proof harnesses never restate the bounds; `microgrid-proofs` reads the
same constants.

### Locks and status propagation

Acceptance locks (`plans/decided-mvp/build/acceptance-locks.json`,
`decided.acceptance-locks.v1`) hash note content, canonical code value, and
sorted dependency lock hashes. Proof locks (`proof-locks.json`) record the
latest proof result and input hash. Only `wiki accept` writes acceptance locks
and only `wiki prove` writes proof locks/ledger rows.

Status precedence is: non-`PASS` proof → `FAIL`; open/`ready` decision or
provisional dependency → `PROVISIONAL`; SQL check failure → `FAIL`; changed
note/value → `UNACCEPTED`; non-`OK` dependency → `SUSPECT`; stale dependency
hash or never accepted → `UNACCEPTED`; otherwise `OK`. Draft mode permits
provisional values; release rejects any note whose computed status is
`PROVISIONAL`. Beads sync mirrors these states as derived work items and never
accepts decisions or loosens checks.

## Root workspace commands

From the repository root, run the full gates that cover this example and the
rest of the workspace:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --offline -- -D warnings
cargo test --workspace --offline
bash examples/microgrid/scripts/drill.sh

# Optional root-level CLI equivalents. Point --ledger at the example's lock
# directory so the example's acceptance-locks.json and proof-locks.json are used:
EX_LEDGER=examples/microgrid/plans/decided-mvp/build/ledger.duckdb
cargo run -q -p decided-cli -- wiki prove --wiki-dir examples/microgrid/wiki --ledger "$EX_LEDGER"
cargo run -q -p decided-cli -- wiki check --draft --wiki-dir examples/microgrid/wiki --sources examples/microgrid/sources.sql --ledger "$EX_LEDGER"
cargo run -q -p decided-cli -- wiki check --release --wiki-dir examples/microgrid/wiki --sources examples/microgrid/sources.sql --ledger "$EX_LEDGER"
cargo run -q -p decided-cli -- wiki beads sync --dry-run --wiki-dir examples/microgrid/wiki --sources examples/microgrid/sources.sql --ledger "$EX_LEDGER"
```

