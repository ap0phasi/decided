# Microgrid example with checked proof obligations

*Draft, 28 December 2026.*

## Purpose

Two connected deliverables in this repository:

1. Add a thin **proof-obligation layer** to Decided so claims that must always be
   true are attached to the same notes, graph, status, ledger, and build gate as
   SQL checks and accepted decisions — without building a prover into Decided.
2. Build a self-contained worked example under `examples/microgrid/`: a
   deterministic islanded solar microgrid controller, simulator, evidence, wiki
   notes, SQL checks, open decisions, derived values, and proof harnesses.

The existing IMU/tank example, tests, and public behavior must keep working.

## Part A — Proof obligations in Decided

The verifier stays external. Decided owns only the contract, freshness, status,
ledger, and Beads integration. A proof command can wrap Kani, Verus, a Lean
check, or a self-contained checker; none of those tools may become a build
dependency of the default `cargo test --workspace`.

### PR-1 Note proof blocks

Extend the wiki note format (alongside `sql check=` and `sql ready=` fences) with
named proof blocks:

````markdown
```proof check=dispatch-never-sheds-critical
component = microgrid_controller::dispatch
harness = dispatch_never_sheds_critical
sources = crates/controller/src/lib.rs, crates/proofs/src/lib.rs
command = cargo run -q -p microgrid-proofs -- dispatch_never_sheds_critical
```
````

- `check=<name>` is unique per note. Required keys: `component`, `harness`,
  `sources`, `command`. Unknown keys or malformed blocks fail wiki loading.
- `sources` is a comma-separated list of paths (files or directories) relative
  to the root that contains the wiki directory (the example root).
- The block is a trusted declaration like `sources.sql`; changing a proof block
  or proof command requires human review.
- A note may mix prose, `sql` blocks, and `proof` blocks. A note with proof
  blocks is a verified-claim note; it is not required to have a `decided!` site.

### PR-2 Admissible ranges live in Rust, not at call sites

- Add a small range mechanism to `decided`, e.g.
  `pub trait Admissible { const MIN: f64; const MAX: f64; }` for numeric unit
  types. The microgrid unit types (`Percent`, `Kw`, `Kwh`, `Celsius`, `Kva`,
  `Cr`, `Hours`) implement it. Proof harnesses read the same constants; no wiki
  note, macro call, or proof block restates them.
- Extend the source scanner so it extracts `impl Admissible for <Unit>` bounds.
- `wiki check` validates every manifest value whose unit declares an admissible
  range and fails with a clear message when the value is outside it. Values
  inside the range, including `open!` assumptions, need no new proof run because
  proofs quantify over the whole admissible range.

### PR-3 Proof records, staleness, and `wiki prove`

- New command:
  `wiki prove [--json] [--wiki-dir <dir>] [--ledger <path>] [--lock-file <path>] [check-name...]`
  (no names = all proof blocks). It runs each proof command from the root that
  contains the wiki directory, captures exit status and duration, and appends one
  row per proof run to a DuckDB table `decided_proof_ledger` (run id, timestamp,
  note id, check name, harness, component, command, result, detail, duration ms,
  git commit, input hashes). It updates a `proof-locks.json` state file beside
  the acceptance lock file with the latest result and input hashes.
- Input hashes cover the proof block declaration plus the hashed contents of
  every `sources` file (directories hash all `.rs` files beneath them, sorted).
- `wiki prove` exits `0` when all selected proofs pass, `1` on any failure/error.
- `wiki check` never executes proof commands. It computes freshness from the
  stored records: `PASS` (stored pass and hashes match), `FAIL` (stored command
  failure), `STALE` (hashes changed), or `MISSING` (never run).
- `wiki prove` supports any command; tool-specific metadata is optional prose.
  No Kani/Verus/Z3 dependency may be added to the default workspace.

### PR-4 Status, build gate, and Beads integration

- `wiki check` includes proof results in its JSON and human reports and ledger
  rows. Any proof on a note that is not `PASS` makes that note `FAIL` and makes
  `wiki check` exit `1` in both draft and release modes. Decisions that rest on
  a `FAIL` note via `![[ ]]` become `SUSPECT` through the existing propagation.
- Proof summary counts appear in the report (proved, failed, stale, missing).
- `wiki beads sync` creates/updates a `failed-proof` work item for each note/check
  whose proof is not `PASS`, deduplicated by note id + issue kind + check name,
  without auto-accepting or loosening anything.

### PR-5 Proof resolution in nested examples

Proc-macro note resolution must work for nested examples built from the repo
root as well as from the example directory. Resolution order: `DECIDED_WIKI_DIR`
if set, else the nearest `wiki/` directory walking up from `CARGO_MANIFEST_DIR`,
else cwd-based `wiki/`. `examples/worked` resolves its own
`examples/worked/wiki/` (nearest `wiki/` walking up from its manifest).
Add a test for a nested example resolving its own wiki.

## Part B — `examples/microgrid/` worked example

Add the microgrid crates as members of the root Cargo workspace (sharing the
root target/offline cache) while keeping the example's wiki, evidence, and
`README.md` self-contained under `examples/microgrid/`.

### Required layout

- `examples/microgrid/crates/controller` — library: range-typed units,
  `ControllerConfig`, `Observation`, `State`, pure `dispatch()`, and tests.
- `examples/microgrid/crates/sim` — binary `microgrid-sim`: deterministic seeded
  generator for evidence CSVs and scenario traces.
- `examples/microgrid/crates/proofs` — binary `microgrid-proofs`: self-contained
  exhaustive checker for the controller invariants; exits non-zero with a
  counterexample witness on violation.
- `examples/microgrid/wiki/` — wiki notes (below).
- `examples/microgrid/sources.sql`, `examples/microgrid/evidence/` — DuckDB views
  and small deterministic seed-42 CSVs (headers present even for empty pilot
  tables).
- `examples/microgrid/scripts/drill.sh` (or equivalent Rust test) — propagation
  drills that work on a temporary copy.
- `examples/microgrid/README.md` — exact commands to generate evidence, prove,
  check draft/release, accept, sync beads (dry-run), and run drills from
  `examples/microgrid`.

### Controller and proven invariants

`dispatch(state, observation, config) -> Command` is pure and deterministic.
Config is built from `Decided<T>` values. Admissible ranges are declared on the
unit types and used by the proof harness; call sites do not restate them.

Baseline decisions (values may be adjusted only if all notes, checks, proofs,
and tests stay coherent and documented):

| ID | Value | Kind |
| --- | --- | --- |
| `battery_chemistry` | LFP | decided |
| `battery_capacity_kwh` | 20.0 Kwh | decided |
| `battery_reserve_floor` | 20 Percent | decided |
| `charge_rate_limit` | 0.3 Cr | decided |
| `discharge_rate_limit` | 0.5 Cr | decided |
| `inverter_efficiency` | 0.92 | decided |
| `wiring_efficiency` | 0.95 | decided |
| `inverter_margin` | 1.25 | decided |
| `peak_load_kw` | 5.0 Kw | decided |
| `nightly_load_kwh` | 4.5 Kwh | decided |
| `max_expected_outage_hours` | 48 Hours | decided |
| `winter_yield_floor` | 2.5 KwhPerKwp | decided |
| `generator_start_soc` | 25 Percent | decided |
| `generator_min_runtime_min` | 30 Minutes | decided |
| `generator_min_off_time_min` | 30 Minutes | decided |
| `pv_sizing_margin` | 1.2 | decided |
| `logging_interval` | 60 Seconds | decided (low-consequence example) |
| `critical_load_kw` | 0.8 Kw assumed | open (ready query) |
| `site_solar_yield` | 4.2 KwhPerKwp assumed | open (ready query) |

Derived decisions: `usable_battery_kwh` = capacity × (1 − reserve/100) × inverter
efficiency × wiring efficiency; `autonomy_days` = usable / nightly load;
`max_charge_kw` = capacity × charge rate; `max_discharge_kw` = capacity ×
discharge rate; `required_inverter_kva` = peak load × margin;
`required_pv_kwp` = nightly load / solar yield × pv sizing margin.

Proof notes (one per invariant, each with a `proof` block and `![[ ]]` links to
the decisions/component it relies on) must prove, for all admissible inputs and
configs:

1. **Critical loads never shed:** when `load_kw <= critical_load_kw`, shed stage
   is 0; overload is surfaced as an alarm instead of shedding critical load.
2. **Power limits:** commanded charge/discharge power stays within
   `max_charge_kw` / `max_discharge_kw` and the inverter rating.
3. **SOC bounds:** commands never drive SOC below the reserve floor except a
   defined emergency path that serves only critical load; SOC stays 0–100.
4. **Generator hysteresis:** the generator starts only at/below
   `generator_start_soc`, runs at least `generator_min_runtime_min`, stays off
   at least `generator_min_off_time_min`, and never starts and stops in one step.
5. **Shed order:** noncritical shed stages follow the declared priority order
   and never shed a more critical class while a less critical class remains on.

The `microgrid-proofs` checker must exhaustively abstract the real-valued input
space into threshold regions (comparisons against config thresholds) plus
finite timer/state abstractions, so the proof covers the full admissible ranges
rather than sampled points. Include negative tests proving the checker rejects a
deliberately broken controller/threshold for each invariant.

### Evidence, SQL, open decisions, and drills

- `sources.sql` defines views over the generated CSVs: loads, solar, outages,
  battery temperatures, plus empty-until-populated `critical_load_audit` and
  `pilot_irradiance` views.
- SQL checks (at least): peak demand against `$peak_load_kw`; nightly energy
  against `$nightly_load_kwh`; longest outage against
  `$max_expected_outage_hours`; winter daily solar yield against
  `$winter_yield_floor`; battery charging temperature outside 0–45 °C. A
  missing/empty source must fail the check, not pass silently.
- Open decisions: `critical_load_audit` (expected 2027-02-01) and
  `site_solar_yield` (expected 2027-04-01) have ready queries returning rows when
  their CSVs contain enough data; empty means `WAITING`. Downstream derived
  values are `PROVISIONAL`; draft passes, release rejects.
- `scripts/drill.sh` (temp-copy) must demonstrate and assert:
  1. Baseline draft passes; release rejects provisional decisions.
  2. Extending an outage past the expected limit makes the outage note
     `UNACCEPTED`/`FAIL` and downstream decisions `SUSPECT`.
  3. Changing `battery_chemistry`/capacity reopens dependent notes and locks.
  4. A load spike makes `site_load_profile` `FAIL` and dependents `SUSPECT`;
     `wiki beads sync --dry-run` proposes one failed-check item and reruns
     deduplicate.
  5. Populating a pilot CSV flips a ready query to `READY`; `open!` → `decided!`
     plus explicit `wiki accept` clears `PROVISIONAL` and release then passes.
  6. Editing a proof `sources` file makes the proof `STALE`; `wiki check` fails;
     `wiki prove` refreshes to `PASS`; a deliberately violated invariant makes
     the proof `FAIL` and `wiki beads sync --dry-run` proposes one failed-proof
     item.
  7. A decided value outside its unit's admissible range fails `wiki check`.

## Non-goals

No real hardware/I/O, no cloud or external services, no Kani/Verus/Lean
dependency in the default build (the checker is in-repo), no production UI or
Gantt/schedule engine, no unbounded proofs, no external graph/sign-off or
provenance tools, no auto-acceptance or agent-acceptance policy changes, and no
general evaluation of `derive!` expressions (derived manifest values remain
expression text; SQL checks must not depend on substituting derived values).

## Acceptance criteria

| ID | Criterion |
| --- | --- |
| REQ-001 | Proof blocks parse/validate with uniqueness and required keys; malformed/duplicate blocks fail cleanly. |
| REQ-002 | `Admissible` unit ranges are scanned once from Rust; out-of-range manifest values fail `wiki check`; call sites restate no range. |
| REQ-003 | `wiki prove` runs commands, appends proof ledger rows, and writes/refreshes `proof-locks.json`. |
| REQ-004 | `wiki check` reports PASS/FAIL/STALE/MISSING without executing commands, maps non-PASS proofs to note FAIL and exits 1, and propagates `SUSPECT`. |
| REQ-005 | `wiki beads sync` creates deduplicated `failed-proof` items for non-PASS proofs and never accepts decisions. |
| REQ-006 | Nested example wiki resolution works from repo root and example dir; existing `examples/worked` and `examples/microgrid` examples pass. |
| REQ-007 | Microgrid controller exposes pure `dispatch`, range-typed units, config from `Decided<T>`, and deterministic behavior. |
| REQ-008 | All five invariants are proved by `microgrid-proofs` over full admissible ranges via threshold/timer abstraction, with counterexample witnesses and negative tests. |
| REQ-009 | Simulator produces deterministic seed-42 evidence CSVs for load/solar/outage/temperature; scenarios exist for spike, long outage, heatwave, pilot-ready. |
| REQ-010 | Wiki has coherent notes for all baseline decisions, both open decisions, all derived values, five proof claims, and evidence notes; `decided!` uniqueness and graph acyclicity hold. |
| REQ-011 | SQL checks cover load peak, nightly energy, outage duration, winter solar yield, and battery temperature; missing/empty data fails. |
| REQ-012 | Ready queries report WAITING on empty pilot CSVs and READY when populated; draft passes and release rejects provisional downstream values. |
| REQ-013 | `scripts/drill.sh` (temp copy) demonstrates all seven drills with explicit status/exit/Beads assertions. |
| REQ-014 | `README.md` documents exact commands from `examples/microgrid` and how proof obligations, ranges, freshness, and status work. |
| REQ-015 | Existing features/tests unchanged; `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --offline -- -D warnings`, `cargo test --workspace --offline`, proof checker, and drill all pass. |
| REQ-016 | `wiki graph`/`manifest` include proof notes/obligations and revealed ranges without breaking existing schemas or tests. |
