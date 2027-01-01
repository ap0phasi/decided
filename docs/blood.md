# Blood implementation and port guide

The Blood implementation of Decided lives beside Rust in the same repository:
the `decided` core package, `decided-cli`, `decided-tui`, `decided-ui`, and
`examples/blood/worked/`. It shares the note grammar, lock/status contract, and
repository layout with Rust, while differing in call-site mechanics, SQL
dialect, ledger storage, and some optional features. See
[`philosophy.md`](philosophy.md) for the design review and
[`SPEC.md`](../SPEC.md) for the contract.

## Monorepo layout

From the repository root:

- `workspace.blood`, `package.lock` — Blood workspace members/grants and pinned
  external packages.
- `blood/packages/decided/` — core library (following section).
- `blood/packages/decided-cli/` — `decided` CLI (`check`, `accept`,
  `artifact record`, `manifest`, `graph`).
- `blood/packages/decided-tui/` — terminal UI built on `tui`.
- `blood/packages/decided-ui/` — native desktop UI built on `ui`.
- `examples/blood/worked/` — worked example with wiki, SQLite `sources.sql`,
  evidence, an evidence note with artifact provenance, and generated artifacts.
- `examples/worked/` — self-contained Rust worked example with `Cargo.toml`,
  `src/lib.rs` call sites, `wiki/`, `evidence/`, and `sources.sql`.
- `docs/philosophy.md`, `docs/blood.md`, `blood/README.md` — documentation.

The Rust side also includes `crates/`, `examples/worked/`,
`examples/microgrid/`, and `tests/fixtures/`. Run Blood commands from the
repository root; pass arguments after `--` with `blood run <entry> -- <args>`.

## Blood workspace and external packages

[`workspace.blood`](../workspace.blood) declares members
`["blood/packages/*", "examples/blood/*"]` and the grant
`Grant { via: ["sql.sqlite", "bsqlite"], caps: [.Clock, .Fs, .Stdio] }`.
[`package.lock`](../package.lock) pins external packages from the Blood
repository at a fixed commit, with `sql`, `sql.sqlite`, `tui`, `terminal`,
`ui`, and `ui.tokens` tracking a version tag.

| Package | Role |
| --- | --- |
| `sql`, `sql.sqlite`, `bsqlite` | SQL interfaces, SQLite backend, bundled SQLite binding. `sql.sqlite.Memory` backs in-memory checks. |
| `tui`, `terminal`, `ansi`, `ui.tokens`, `fuzzy`, `ui.doc` | Terminal UI runtime, terminal host calls (FFI), styling, and input helpers. |
| `ui`, `abi`, `color`, `gpu`, `motion`, `ui.authority`, `ui.doc`, `ui.handoff`, `ui.render_plan`, `ui.tokens` | Native GPU desktop UI runtime, rendering, and layout handoff. |

## Packages

| Package | Entry | Responsibility | Tests / docs |
| --- | --- | --- | --- |
| `decided` (core) | library | Carriers, wiki/graph, scanner, locks, status, proof freshness, artifact provenance/freshness, sources, SQLite SQL, JSONL ledgers, check/accept, manifest/graph artifacts. | `*_tests.blood`; [README](../blood/packages/decided/README.md) |
| `decided-cli` | `decided_cli.main` | CLI: `check`, `accept`, `artifact record`, `manifest`, `graph`, help/version. | `main_tests.blood`; [README](../blood/packages/decided-cli/README.md) |
| `decided-tui` | `decided_tui.main` | Terminal UI: status list, note detail with proof/artifact freshness, explicit Reload/Accept/Quit. | `TestApp` tests; [README](../blood/packages/decided-tui/README.md) |
| `decided-ui` | `decided_ui.main` | Desktop UI: status badges, note detail with proof/artifact freshness, explicit Reload/Accept/Quit. | `Window.headless` tests; [README](../blood/packages/decided-ui/README.md) |
| `examples/blood/worked` | `worked.main` | Worked call sites, wiki notes, evidence note/artifact provenance, SQLite `sources.sql`, evidence, artifacts. | `main_tests.blood`; [README](../examples/blood/worked/README.md) |

### Core modules

All core files use `namespace decided`; call sites spell constructors as
`decided.decided(...)`, `decided.open(...)`, and `decided.derive(...)`.

| Module | Responsibility | Representative public API |
| --- | --- | --- |
| `value` | Judgment carriers and constructors. | `Decided<T>`, `Open<T>`, `Decided.new`, `Open.assume`, `Open.decide`, `decided`, `open`, `derive` |
| `model` | Types, errors, statuses, scalar values, JSON helpers. | `Error`, `Status`, `BuildMode`, `Note`, `ArtifactBlock`, `Wiki`, `ScalarValue`, `render_pretty` |
| `wiki` | Note parsing and wiki loading. | `validate_note_id`, `parse_note`, `load_wiki`, `Wiki.load` |
| `graph` | Link, cycle, call-site, and lock-value validation; dependencies. | `validate_links`, `validate_justification_cycles`, `validate_wiki`, `validate_sites`, `justification_dependencies`, `data_flow_dependencies`, `lock_values` |
| `scan` | Lexical scan of `.blood` sources for call sites and admissible ranges. | `scan_sources`, `ScannedSite`, `AdmissibleRange`, `Scan` |
| `lock` | Lock framing and JSON (`decided.acceptance-locks.v1`), diffs. | `AcceptanceLock.compute`, `AcceptanceLock.matches`, `LockFile`, `load_lock_file_or_default`, `save_lock_file`, `default_lock_path` |
| `status` | Status precedence and dependency propagation. | `DecisionStatusInput`, `compute_status`, `StatusGraph.compute_all`, `provisional_decisions`, `release_rejected`, `BuildMode.enforce` |
| `proof` | Proof lock JSON (`decided.proof-locks.v1`), hashing, freshness. | `ProofLockFile`, `ProofLockRecord`, `ProofLockFile.freshness`, `compute_proof_input_hash`, `proof_lock_path` |
| `artifact` | Artifact lock JSON (`decided.artifact-locks.v1`), input hashing, freshness, recording. | `ArtifactLockFile`, `ArtifactRecord`, `ArtifactResult`, `compute_artifact_input_hash`, `freshness_with_detail`, `record_artifacts`, `RecordOptions` |
| `sources` | Parse limited `sources.sql`, load CSV views into SQLite, data snapshot. | `load_sources`, `compute_data_snapshot` |
| `sql` | Placeholder substitution and check/ready execution on `sql.Db`. | `substitute_sql`, `execute_check`, `execute_ready` |
| `ledger` | Append-only JSONL ledger and artifact ledger. | `LedgerRow`, `ArtifactLedgerRow`, `append_ledger`, `read_ledger`, `append_artifact_ledger`, `read_artifact_ledger`, `DEFAULT_LEDGER_FILE`, `DEFAULT_ARTIFACT_LEDGER_FILE` |
| `check` | Check/accept orchestration and human/JSON reports. | `CheckOptions`, `check`, `compute_current_locks`, `CheckReport.exit_code`, `AcceptOptions`, `accept`, `AcceptReport` |
| `artifacts` | Generated manifest and graph JSON. | `manifest_json`, `graph_json` |

Sibling `*_tests.blood` files cover values, parsing, graph/scanner rules,
admissible ranges, lock hash vectors, status propagation, proof
hashing/freshness, artifact hashing/freshness/recording, SQLite
loading/substitution, JSONL ledgers, check/accept, and artifacts.

### `decided-cli`

```sh
blood run decided_cli.main -- --help
blood build decided_cli.main -o target/decided-cli.exe
```

```text
decided check [--draft|--release] [--json] [--root <dir>] [--wiki-dir <dir>]
              [--sources <path>] [--ledger <path>] [--lock-file <path>]
              [--artifact-lock-file <path>] [--scan <dir>] [--as-of <timestamp>]
decided accept <note-id> [--json] [--root <dir>] [--wiki-dir <dir>]
               [--sources <path>] [--scan <dir>] [--lock-file <path>]
               [--as-of <timestamp>] [--accepted-by <name>]
decided artifact record <note-id> [--name <name>] [--json] [--root <dir>]
                         [--wiki-dir <dir>] [--ledger <path>]
                         [--lock-file <path>] [--artifact-lock-file <path>]
                         [--recorded-by <name>]
decided manifest [--root <dir>] [--wiki-dir <dir>] [--sources <path>]
                 [--scan <dir>] [--output <path>] [--artifact-root <dir>]
decided graph    [same options as manifest]
decided --help | -h | help
decided --version
```

Options accept `--flag value` or `--flag=value` in any order. Paths resolve
relative to `--root` (default `.`): `--wiki-dir` defaults to `wiki`, `--sources`
to `sources.sql`, `--scan` to the root, `--ledger` to
`plans/decided-mvp/build/ledger.jsonl`, and `--lock-file` to
`plans/decided-mvp/build/acceptance-locks.json`; `--artifact-lock-file`
defaults to `artifact-locks.json` beside the acceptance lock file; `--as-of`
fixes SQL `$as_of`. `artifact record` records all artifact blocks on the note
unless `--name` selects one, resolves the artifact ledger to
`artifact-ledger.jsonl` beside `ledger.jsonl`, uses `--recorded-by` (else
`USER`/`USERNAME`, else `"decided artifact record"`), and never executes the
declared command or writes acceptance locks.
`manifest`/`graph` write under `--artifact-root` (default
`plans/decided-mvp/build`); `--sources` is accepted for parity and ignored by
`accept`, `manifest`, and `graph`. Exit codes: `0` success, `1` check failure,
release-rejected provisional decision, or core error, `2` usage error. `accept`
is the only Blood path that writes acceptance locks; `artifact record` is the
only Blood path that writes artifact locks and `artifact-ledger.jsonl`.

### `decided-tui`

```sh
blood run decided_tui.main
blood run decided_tui.main -- --help
blood build decided_tui.main -o target/decided-tui.exe
```

Options are `--root <dir>`, `--wiki-dir <dir>`, `--sources <path>`,
`--scan <dir>`, `--lock-file <path>`, `--ledger <path>`, `--release`/`--draft`,
and `--help`/`-h`. With the default path options, load time searches upward
from the current directory for an ancestor containing `examples/blood/worked/wiki`
(or an ancestor with `wiki/` and `sources.sql` for the standard layout); explicit
path options or `--root` skip that resolution, and with `--root` and no path
override, paths use the standard root-relative layout. The header shows
mode, root, counts, and `Reload`, `Accept`, `Quit`; the left panel lists
`STATUS id` rows and the right shows the selected note's prose, links, SQL
results, proof freshness, and artifact freshness (`artifact <name>: CURRENT`,
`STALE`, or `UNRECORDED`, with detail). Artifact lines are attention only and do
not change the note's status or exit code. Key handling is stateful: `Up`/`k`
and `Down`/`j` move the selection to the previous/next note, `Home`/`End` jump
to the first/last note, and `PageUp`/`PageDown` move by 10 notes, with the
selection clamped to the available notes. `Tab`/`Shift-Tab`, `Enter`/`Space`,
and mouse clicks also work for focus, selection, and actions. `r` reloads, `a`
accepts the selected note, and `q`/`Esc` quit (`Ctrl-C` also quits through the
runtime). `Reload` reruns `decided.check` (appending ledger rows) and preserves
selection; `Accept` is an explicit press calling `decided.accept` with
`accepted_by: "decided-tui"` then reloads, reports `accepted <id> sha256:...`,
and updates the selected note's status. Feedback appears in a colored
`tui.kit.toast` row between the summary and main panels and in the colored
footer status along with key hints: `.Ok` on accept, `.Danger` on errors,
`.Warn` when no note is selected, and `.Info` on reload. The TUI never writes
locks directly. Tests are headless via `tui.TestApp<Msg>` with temp fixtures.

### `decided-ui`

```sh
blood build decided_ui.main -o decided-ui.exe
./decided-ui.exe --help
./decided-ui.exe --version
```

A native 960x640 dark-window desktop UI with the TUI's option set plus
`--version`/`-V`, using the same upward search from the current directory for
`examples/blood/worked` by default (or the standard `wiki/` + `sources.sql`
layout). The note detail
shows an `Artifacts` section with freshness badges (`CURRENT`/`STALE`/
`UNRECORDED`) and detail lines; artifact freshness is attention only and does
not alter status or exit code. `Reload` runs
`decided.check`; `Accept` calls `decided.accept` with `accepted_by: "decided-ui"`
for the selected note and reloads; `Quit` closes the window. Clicking selects a
row, selection clamps when empty, and load errors leave the UI usable with the
error shown. `main_tests.blood` covers parsing/defaults, headless
drawing/selection via `ui.Scene` and `ui.Window.headless`, accept/reload, and
error/empty states.

### `examples/blood/worked`

`main.blood` contains the call sites in `demo()`:
`decided.decided("imu_cutoff", Hertz { value: 40.0 })`,
`decided.decided("overload_drop_oldest", Overload.DropOldest)`,
`decided.decided("peak_flow", LitresPerSec { value: 100.0 })`,
`decided.open("contact_time", Minutes { value: 30.0 })`,
`decided.decided("baffle_factor", 0.5)`, and
`decided.derive("tank_volume", contact_volume(flow.value, time.value, baffle.value))`.
The scanner recovers `tank_volume`'s upstream IDs from the `let` bindings. Wiki
notes use SQLite-compatible SQL: `imu_sample_rate` has `rate-holds`;
`imu_cutoff` has `below-nyquist` and `noise-tolerable`, rests on
`imu_sample_rate`, and mentions `overload_drop_oldest`; `contact_time` is open
with `sql ready=pilot-results` and rests on `![[evidence_pilot_chart]]`;
`evidence_pilot_chart` is an evidence note with an `artifact name=pilot-chart`
block pointing at `analysis/pilot_chart.py` and `evidence/imu.csv`, and
`analysis/pilot_chart.py` is the descriptive chart script (never executed by
checks or recording). `sources.sql` declares `imu` with
`read_csv_auto('evidence/imu.csv')` and empty `pilot_runs` with `WHERE FALSE`,
keeping the ready query `WAITING`.

Generated files live under `examples/blood/worked/plans/decided-mvp/build/`:
`acceptance-locks.json` (only by `decided accept`), `ledger.jsonl` (appended by
`decided check`), `artifact-locks.json` and `artifact-ledger.jsonl` (only by
`decided artifact record`), and `manifest.json`/`graph.json` (by
`manifest`/`graph`, with graph nodes carrying additive `artifacts` metadata).
Record artifact provenance explicitly:

```sh
blood run decided_cli.main -- artifact record evidence_pilot_chart --root examples/blood/worked --wiki-dir wiki
```

Accept in dependency order (or re-run checks until statuses settle):

```sh
for id in imu_sample_rate imu_cutoff overload_drop_oldest peak_flow tank_layout baffle_factor evidence_pilot_chart contact_time tank_volume; do
  blood run decided_cli.main -- accept "$id" --root examples/blood/worked --wiki-dir wiki --sources sources.sql
done
```

With the recorded artifact, `evidence_pilot_chart`, `imu_sample_rate`,
`imu_cutoff`, `overload_drop_oldest`, `peak_flow`, `tank_layout`, and
`baffle_factor` are `OK`; `contact_time` and `tank_volume` are `PROVISIONAL`
(the latter depends on `contact_time`); artifact `pilot-chart` is `CURRENT`. Draft check exits `0`; release exits `1` and
reports `release rejected provisional decisions: contact_time, tank_volume`.
Do not hand-edit lock, artifact-lock, or ledger files; regenerate them through
the CLI/accept/record path.

## Shared contract vs binding differences

Shared: note grammar, IDs, `[[x]]`/`![[x]]` links, `{{id}}` substitutions, SQL
`check=`/`ready=`, `proof check=`, and `artifact name=` headers; acceptance lock
schema `decided.acceptance-locks.v1` and hash framing
(`name=u64_be(len):value\n`, dependencies sorted by ID, two-space pretty JSON
with trailing newline); status names/precedence (`FAIL` for proof failure,
`PROVISIONAL`, `FAIL` for SQL checks, `UNACCEPTED`, `SUSPECT`, `OK`); proof
input hash framing (`decided.proof-input-hash.v1`) and
`decided.proof-locks.v1`; artifact lock schema `decided.artifact-locks.v1` and
input hash framing (`decided.artifact-input-hash.v1`); manifest/graph schemas
`decided.manifest.v1`/`decided.graph.v1` with additive graph `artifacts`
metadata (`name`, `command`, `sources`, `line`).

| Area | Rust | Blood |
| --- | --- | --- |
| Call sites | `decided!`/`open!`/`derive!` macros fail the build on a missing note. | Pure functions `decided.decided`/`decided.open`/`decided.derive`; `decided check`/source scan/TUI/UI enforce note existence at check time. |
| Source scanning | `syn` over Rust sources; skips hidden dirs, `target`, `worktrees`, `plans`, `vendor`, `dist`, `node_modules`, symlinks, `tests/fixtures`, and nested example dirs with their own `wiki/` unless that wiki is active or explicitly scanned. | Lexical `.blood` scanner; skips hidden dirs, `target`, `worktrees`, `plans`, `vendor`, `node_modules`, `dist`, `out`, top-level `blood/` relative to the scan root, symlinks, and `*_tests.blood`. |
| SQL engine | DuckDB with locked configuration; supports `median`, `quantile_cont`, `INTERVAL`. | SQLite (`sql.sqlite`/`bsqlite`) in memory. `$as_of` supports `::TIMESTAMP` and `- INTERVAL N DAY`/`HOUR`/`MINUTE` rewrites; DuckDB-only functions are unavailable. |
| `sources.sql` | Single `CREATE VIEW` statements run by DuckDB; external access limited to declared paths. | Loader supports `read_csv_auto('<path>')`, `read_csv` with `header`/`columns`, `SELECT ... WHERE FALSE` empty views, and other `CREATE VIEW` statements through SQLite; CSV types are inferred or mapped. |
| SQL validation | Single read-only statement; forbidden keywords checked after `WITH`; external-access functions rejected. | Single read-only statement; forbidden keywords checked across the whole statement; external-access function calls rejected, but DuckDB replacement scans such as `FROM 'file.csv'` are not yet rejected. |
| Ledger | Append-only DuckDB `decided_ledger` table plus proof ledger table. | Append-only JSONL `ledger.jsonl` with matching logical fields; `read_ledger`/TUI/UI use JSONL. Append is read-modify-write without cross-process locking. |
| Proof execution | `wiki prove` runs commands with `sh -c` and updates `proof-locks.json`. | Read-only hashing/freshness; commands not executed; directory input hashing includes `.rs` and `.blood` (Rust directories hash `.rs`). |
| Artifact provenance | `wiki artifact record` writes `artifact-locks.json` (`decided.artifact-locks.v1`) and appends DuckDB `decided_artifact_ledger` rows; same input-hash framing. Never executes `command`, stores no output bytes/hashes; freshness is attention only. | `decided artifact record` writes the same `artifact-locks.json` schema/hash framing and appends JSONL `artifact-ledger.jsonl` beside `ledger.jsonl`; never executes `command`, stores no output bytes/hashes; freshness is attention only. |
| Admissible ranges | Scanned from `impl Admissible`; enforced in `wiki check`. | Scanned from `type Unit = base where self >= min && self <= max` into `admissible_ranges`; enforcement in `decided check` is a follow-up. |
| Git commit | Recorded in ledger/report metadata when available. | Currently `git_commit: "unknown"` in check/ledger output. |
| Beads | `wiki beads sync` runner. | Not ported. |

## Commands

From the repository root:

```sh
blood pkg lock
blood check
blood test

blood run decided_cli.main -- check --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- accept imu_sample_rate --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- artifact record evidence_pilot_chart --root examples/blood/worked --wiki-dir wiki
blood run decided_cli.main -- check --release --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- manifest --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- graph --root examples/blood/worked --wiki-dir wiki --sources sources.sql

blood run decided_tui.main -- --help
blood build decided_tui.main -o target/decided-tui.exe
blood build decided_ui.main -o decided-ui.exe
```

`blood pkg lock` refreshes the lock after manifest changes, `blood check`
type-checks, and `blood test` runs package tests. Rust gates remain in
[`../README.md`](../README.md) and [`../AGENTS.md`](../AGENTS.md); the example
program runs with `blood run worked.main`.

## Performance notes and limitations

Blood builds to a single native binary with in-process SQLite (`bsqlite`),
`std.crypto.sha256`, and `std.json`, with no web stack or server process,
avoiding DuckDB's startup/process weight in exchange for a smaller SQL dialect.
The heavy work is scanning, checks over data, and hashing evidence/proof inputs,
so parallelization and incremental scanning matter more than hash
micro-optimization. Blood checks are serial, ledger append rewrites the file,
and proof and artifact freshness are read-only; `std.tasks` is the expected
parallel vehicle. Artifact provenance stored by `decided artifact record` is
read-only during `decided check`: commands are never executed, no output bytes
or hashes are stored or checked, and artifact freshness is attention only (no
status or exit-code impact). SQLite lacks the DuckDB functions used by the
Rust worked example (`examples/worked/wiki`); the `sources.sql` loader is
small; proof commands and Beads are not ported; admissible enforcement and
`git_commit` detection are follow-ups.

## Troubleshooting and notes

- Run `blood pkg lock` after editing a `package.blood` or `workspace.blood`
  manifest, and first if package resolution fails.
- `--root` defaults to `.`; the CLI defaults to `wiki`, `sources.sql`, a root
  scan, and `plans/decided-mvp/build/{ledger.jsonl,acceptance-locks.json}`. The
  TUI/UI default to the worked example but search upward from the current
  directory for `examples/blood/worked/wiki` (or `wiki` + `sources.sql`) at load
  time; explicit path options or `--root` skip that resolution, and with
  `--root`/omitted path options they use the standard root-relative layout.
- Arguments follow `--` (`blood run decided_cli.main -- --help`); the binary
  name is not in `std.os.args()`. The Blood toolchain is experimental on
  Windows, so hosts, FFI-backed terminal/UI packages, and `.exe` suffixes
  deserve a second look.
- `sh -c` proof commands remain Rust-side (`wiki prove`); Blood `decided check`
  reports freshness only. Only `decided accept` writes `acceptance-locks.json`;
  only `decided artifact record` writes `artifact-locks.json` and
  `artifact-ledger.jsonl`; `decided check` appends `ledger.jsonl`. Regenerate
  all of them via the CLI or explicit UI/TUI accept, never by hand.
