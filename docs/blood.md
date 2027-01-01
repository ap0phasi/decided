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
  `artifact record`, `manifest`, `graph`, `beads sync`).
- `blood/packages/decided-tui/` — terminal UI built on `tui`, with a read-only
  Beads state (`--bd`).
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
| `decided` (core) | library | Carriers, wiki/graph, scanner, locks, status, proof freshness, artifact provenance/freshness, sources, SQLite SQL, JSONL ledgers, check/accept, manifest/graph artifacts, Beads runner/adapter (`beads.blood`), CLI runner (`run_cli`). | `*_tests.blood`, including `beads_tests.blood` and `cli_tests.blood`; [README](../blood/packages/decided/README.md) |
| `decided-cli` | `decided_cli.main` | Repo-local program root: provides `std.sys.Host` and delegates to `decided.run_cli` (including `beads sync`). Not a fetchable dependency. | CLI tests live in core `cli_tests.blood`; [README](../blood/packages/decided-cli/README.md) |
| `decided-tui` | `decided_tui.main` | Terminal UI: status list, note detail with proof/artifact freshness and read-only Beads state, explicit Reload/Accept/Quit. | `TestApp` tests; [README](../blood/packages/decided-tui/README.md) |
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
| `beads` | Beads issue model, status-to-issue mapping, reconciliation runner, and `bd` adapter. | `BeadIssueKind`, `BeadKey`, `BeadIssue`, `BeadRecord`, `BeadAdapter`, `BeadAdapter.Cli`, `issues_from_check_report`, `plan_beads`, `sync_beads`, `BeadSyncReport` |
| `cli` | CLI argument parsing, dispatch, help/version, and human/JSON output for `check`, `accept`, `artifact record`, `manifest`, `graph`, and `beads sync`. | `run_cli(args)`, `BeadsSyncReport` |

Sibling `*_tests.blood` files cover values, parsing, graph/scanner rules,
admissible ranges, lock hash vectors, status propagation, proof
hashing/freshness, artifact hashing/freshness/recording, SQLite
loading/substitution, JSONL ledgers, check/accept, artifacts, Beads
model/mapping/runner (`beads_tests.blood`, using a `BeadAdapter.Memory` test
layer), and the CLI (`cli_tests.blood`).

### `decided-cli`

Repository-local program root: `decided_cli.main` only provides
`std.sys.Host` and calls `decided.run_cli`; the CLI logic lives in the core
package's `cli.blood`.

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
decided beads sync [--dry-run] [--json] [--root <dir>] [--wiki-dir <dir>]
                   [--sources <path>] [--ledger <path>] [--lock-file <path>]
                   [--artifact-lock-file <path>] [--scan <dir>]
                   [--as-of <timestamp>] [--bd <path>]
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
`accept`, `manifest`, and `graph`. `beads sync` accepts `--bd <path>` (default
`DECIDED_BD_BIN` or `bd`), passes the root to `bd -C`, and computes
`decided.check` first (appending `ledger.jsonl` rows as usual). Exit codes: `0`
success, `1` check failure, release-rejected provisional decision, adapter/core
error, `2` usage error. `beads sync` reports check failures as data and still
exits `0`; adapter, core, or usage errors exit `1`/`2`. `accept` is the only
Blood path that writes acceptance locks; `artifact record` is the only Blood
path that writes artifact locks and `artifact-ledger.jsonl`.

### Blood Beads (`decided beads sync`)

Blood implements the shared Beads issue mapping and reconciliation in core
`beads.blood`. `BeadAdapter` is an injectable service with a `BeadAdapter.Memory`
test layer (`beads_tests.blood`) and `BeadAdapter.Cli(binary, root)`, which
drives the external `bd` CLI with `bd -C <root>`. `decided beads sync` computes
`decided.check` first (appending `ledger.jsonl` rows as usual), maps the report
to work items, and reconciles them. Sync never edits wiki notes or SQL and never
writes acceptance locks; closing a Bead never accepts a decision.

| Issue kind | Condition | Key / notes |
| --- | --- | --- |
| `open-decision` | Open decision with a human acceptance gate | `<note_id>:open-decision`; type `decision`, provisional, `decided.human_acceptance_gate=true`, closing it does not accept |
| `failed-check` | Any `sql check` fails | `<note_id>:failed-check`; task, reports the failure without rewriting or loosening SQL |
| `suspect-decision` | Note status is `SUSPECT` | `<note_id>:suspect-decision`; task |
| `ready-query` | `sql ready` returns rows | `<note_id>:ready-query`; task, provisional when the note is provisional |
| `failed-proof` | Any proof is not `PASS` | `<note_id>:failed-proof:<check_name>`; task, carries `decided.check_name` and `decided.proof_result` |
| `artifact-provenance` | Any artifact block has freshness `STALE` or `UNRECORDED` (skip `CURRENT`) | `<note_id>:artifact-provenance:<artifact_name>`; type `task`, label `decided`, no human acceptance gate, provisional when the note is provisional, carries `decided.artifact_name` and `decided.artifact_result`; attention only (never changes decision status or acceptance) |

Titles are `Open decision: <id> (human acceptance required)`,
`Failed check: <id>`, `Suspect decision: <id>`, `Ready query: <id>`,
`Failed proof: <id> (<check>)`, and
`Artifact provenance: <note_id> <artifact_name> (<STALE|UNRECORDED>)`. Every
item carries `decided.note_id`,
`decided.issue_kind`, `decided.dedup_key`, `decided.provisional`, and
acceptance-gate metadata plus the `decided` label, and uses the dedup key to
create/update/reopen instead of duplicating. The existing five kinds, keys, and
metadata are unchanged. `artifact-provenance` descriptions include status,
result, detail, and record-command guidance (`decided artifact record` or
`wiki artifact record`) and warn against hand-editing artifact locks or
ledgers.

```text
decided beads sync [--dry-run] [--json] [--root <dir>] [--wiki-dir <dir>]
                   [--sources <path>] [--ledger <path>] [--lock-file <path>]
                   [--artifact-lock-file <path>] [--scan <dir>]
                   [--as-of <timestamp>] [--bd <path>]
```

`--bd` defaults to `DECIDED_BD_BIN`, else `bd`, and the root is passed to
`bd -C`. `--dry-run` still lists existing Beads to plan create/update/reopen
actions but never creates, updates, reopens, adds dependencies, or closes
Beads. Sync and dry-run both require the external `bd` CLI on `PATH` or supplied
via `--bd`/`DECIDED_BD_BIN`; on Windows the Blood `SystemProcess` path needs a
direct `.exe` (or a shell wrapper) if `bd` is not directly executable. The TUI
shows a read-only Beads state from the current check report and accepts `--bd`
(see [`decided-tui`](#decided-tui)).

### `decided-tui`

```sh
blood run decided_tui.main
blood run decided_tui.main -- --help
blood build decided_tui.main -o target/decided-tui.exe
```

Options are `--root <dir>`, `--wiki-dir <dir>`, `--sources <path>`,
`--scan <dir>`, `--lock-file <path>`, `--ledger <path>`, `--bd <path>` (default
`DECIDED_BD_BIN` or `bd`), `--release`/`--draft`, and `--help`/`-h`. With the
default path options, load time searches upward from the current directory for
an ancestor containing `examples/blood/worked/wiki` (or an ancestor with `wiki/`
and `sources.sql` for the standard layout); explicit path options or `--root`
skip that resolution, and with `--root` and no path override, paths use the
standard root-relative layout. The header shows mode, root, and `Reload`,
`Accept`, `Quit`; the summary row shows status counts plus a compact `Beads N`
with `(bd unavailable)` when `bd list` fails or planned create/update/reopen
counts when it succeeds. The left panel lists `STATUS id` rows and the right
shows the selected note's prose, links, SQL results, proof freshness, artifact
freshness (`artifact <name>: CURRENT`, `STALE`, or `UNRECORDED`, with detail),
and a read-only `Beads` section when the note has derived issues. That section
lists each issue key/title, the existing Bead ID and status when matched, and
the planned action (`would_create`/`would_update`/`would_reopen`/`unchanged`).
Artifact lines are attention only and do not change the note's status or exit
code. Derived Beads issues are always shown from the current check report even
when `bd` is unavailable; a `bd` listing failure degrades gracefully to derived
issues plus a `bd unavailable: ...` message. There is no Beads sync button/key,
no dedicated Beads view, and no new navigation keys. Key handling is stateful:
`Up`/`k` and `Down`/`j` move the selection to the previous/next note,
`Home`/`End` jump to the first/last note, and `PageUp`/`PageDown` move by 10
notes, with the selection clamped to the available notes. `Tab`/`Shift-Tab`,
`Enter`/`Space`, and mouse clicks also work for focus, selection, and actions.
`r` reloads, `a` accepts the selected note, and `q`/`Esc` quit (`Ctrl-C` also
quits through the runtime). `Reload` reruns `decided.check` (appending ledger
rows), refreshes the Beads state, and preserves selection; `Accept` is an
explicit press calling `decided.accept` with `accepted_by: "decided-tui"` then
reloads, reports `accepted <id> sha256:...`, updates the selected note's status,
and never syncs Beads. Feedback appears in a colored `tui.kit.toast` row between
the summary and main panels and in the colored footer status along with key
hints: `.Ok` on accept, `.Danger` on errors, `.Warn` when no note is selected,
and `.Info` on reload. The TUI never writes locks directly. Tests are headless
via `tui.TestApp<Msg>` with temp fixtures and a nonexistent `bd` path, so a real
`bd` is not required.

### `decided-ui`

```sh
blood build decided_ui.main -o decided-ui.exe
./decided-ui.exe --help
./decided-ui.exe --version
```

A native 960x640 dark-window desktop UI with the TUI's path and mode option set
(without `--bd`) plus `--version`/`-V`, using the same upward search from the
current directory for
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

Preview derived Beads work items (requires `bd` on `PATH` or `--bd`/`DECIDED_BD_BIN`;
`--dry-run` still lists existing Beads to plan but never mutates them):

```sh
blood run decided_cli.main -- beads sync --dry-run --root examples/blood/worked --wiki-dir wiki --sources sources.sql
```

With the recorded artifact, `contact_time` derives an `open-decision` work
item, while artifact `pilot-chart` is `CURRENT` and produces no
`artifact-provenance` item (an unrecorded or stale artifact would add an
attention-only one).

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

## Using decided from another Blood project

A fetched Blood package cannot provide `std.sys.Host`, even its declared
`entry`. The fetchable dependency is the core `decided` package, which exposes
the CLI as the public library entry `decided.run_cli(args)`; the repository's
`decided-cli` package is only a repo-local program root (its name also has a
hyphen, so it is not a valid fetched package name). Never add `decided-cli` as a
fetched dependency. Instead, the consuming project owns a tiny local `main`
that provides `std.sys.Host` and calls `decided.run_cli(std.os.args())`.

Add the core package from the repository root (the repo currently has no tags,
so use `--branch main` or pin a 40-hex commit SHA with `--rev`; the `@<ref>`
shorthand is a tag reference. `blood pkg add` prints the required grant lines):

```sh
# Pinned tag (or `--rev <40-hex-commit-sha>` to pin a commit):
blood pkg add github:ap0phasi/decided@<tag> --path blood/packages/decided --caps .Clock --caps .Env --caps .Fs --caps .Process --caps .Stdio
# Until a tag exists:
blood pkg add github:ap0phasi/decided --branch main --path blood/packages/decided --caps .Clock --caps .Env --caps .Fs --caps .Process --caps .Stdio
blood pkg lock
```

The core package transitively reaches `sql`, `sql.sqlite`, and `bsqlite`, so
the consumer needs these grants in `workspace.blood` (multi-package workspace)
or in a standalone `package.blood`:

```blood
grants: [
    Grant { via: ["decided", "sql"], caps: [.Clock] }
    Grant { via: ["decided", "sql.sqlite"], caps: [.Clock, .Fs, .Stdio] }
    Grant { via: ["decided", "sql.sqlite", "bsqlite"], caps: [.Clock, .Fs, .Stdio] }
]
```

A complete minimal standalone `package.blood` (use `tag` or `rev` in the git
source instead of `branch` when pinning a tag/commit):

```blood
Package {
    name: "myapp"
    version: "0.1.0"
    entry: "myapp.main"
    deps: [
        Dep {
            name: "decided"
            source: .Git {
                url: "https://github.com/ap0phasi/decided.git"
                branch: "main"
                path: "blood/packages/decided"
            }
            caps: [.Clock, .Env, .Fs, .Process, .Stdio]
        }
    ]
    grants: [
        Grant { via: ["decided", "sql"], caps: [.Clock] }
        Grant { via: ["decided", "sql.sqlite"], caps: [.Clock, .Fs, .Stdio] }
        Grant { via: ["decided", "sql.sqlite", "bsqlite"], caps: [.Clock, .Fs, .Stdio] }
    ]
}
```

The complete minimal `main.blood`:

```blood
namespace myapp

pub fn main() -> u8 {
    provide { std.sys.Host } {
        match try { decided.run_cli(std.os.args())? } {
            .Ok(code) => code,
            .Err(_) => 1,
        }
    }
}
```

Then lock, run, and build:

```sh
blood pkg lock
blood run myapp.main -- --help
blood run myapp.main -- check --root .
blood build myapp.main -o target/decided-cli.exe
```

Consumers that do not want the CLI can instead call the library API directly
(`decided.check`, `decided.accept`, `decided.record_artifacts`,
`decided.manifest_json`, `decided.graph_json`, `decided.sync_beads`, and so on).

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
metadata (`name`, `command`, `sources`, `line`); Beads work-item mapping (six
issue kinds `open-decision`, `failed-check`, `suspect-decision`, `ready-query`,
`failed-proof`, and `artifact-provenance`, dedup keys, and `decided.*`
metadata).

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
| Beads | `wiki beads sync` runner with six issue kinds including `artifact-provenance`; `bd` CLI adapter. | `decided beads sync` with the same six issue kinds, dedup keys, metadata, dry-run, and no-acceptance rules; `BeadAdapter.Cli` invokes `bd -C <root>`; read-only TUI Beads state (`--bd`/`DECIDED_BD_BIN`) shows derived issues and planned actions without syncing. |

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
blood run decided_cli.main -- beads sync --dry-run --root examples/blood/worked --wiki-dir wiki --sources sources.sql

blood run decided_tui.main -- --help
blood build decided_tui.main -o target/decided-tui.exe
blood build decided_ui.main -o decided-ui.exe
```

`blood pkg lock` refreshes the lock after manifest changes, `blood check`
type-checks, and `blood test` runs package tests. Rust gates remain in
[`../README.md`](../README.md) and [`../AGENTS.md`](../AGENTS.md); the example
program runs with `blood run worked.main`. `beads sync` and `--dry-run` require
`bd` on `PATH` or via `--bd`/`DECIDED_BD_BIN`; `check`, `accept`,
`artifact record`, `manifest`, and `graph` do not require `bd`.

## Performance notes and limitations

Blood builds to a single native binary with in-process SQLite (`bsqlite`),
`std.crypto.sha256`, and `std.json`, with no web stack or server process,
avoiding DuckDB's startup/process weight in exchange for a smaller SQL dialect.
The heavy work is scanning, checks over data, and hashing evidence/proof inputs,
so parallelization and incremental scanning matter more than hash
micro-optimization. Blood checks are serial, ledger append rewrites the file, Beads
sync shells out to the external `bd` CLI per operation, and proof and artifact
freshness are read-only; `std.tasks` is the expected parallel vehicle. Artifact
provenance stored by `decided artifact record` is read-only during
`decided check`: commands are never executed, no output bytes or hashes are
stored or checked, and artifact freshness is attention only (no status or
exit-code impact). The TUI read-only Beads state degrades to derived issues when
`bd` is unavailable. SQLite lacks the DuckDB functions used by the Rust worked
example (`examples/worked/wiki`); the `sources.sql` loader is small; proof
commands are not ported; admissible enforcement and `git_commit` detection are
follow-ups.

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
- `decided beads sync` requires the external `bd` CLI on `PATH` or via
  `--bd`/`DECIDED_BD_BIN`; the root is passed to `bd -C`. `--dry-run` still
  lists existing Beads to plan but never mutates them. On Windows the Blood
  `SystemProcess` path needs a direct `.exe` (or a shell wrapper) if `bd` is not
  directly executable. The TUI's Beads state is read-only and degrades to
  derived issues plus `(bd unavailable)` when `bd list` fails; there is no Beads
  sync action.
- `sh -c` proof commands remain Rust-side (`wiki prove`); Blood `decided check`
  reports freshness only. Only `decided accept` writes `acceptance-locks.json`;
  only `decided artifact record` writes `artifact-locks.json` and
  `artifact-ledger.jsonl`; `decided check` appends `ledger.jsonl`. `beads sync`
  never writes acceptance locks or edits notes/SQL, and closing a Bead never
  accepts a decision. Regenerate all of them via the CLI or explicit UI/TUI
  accept, never by hand.
