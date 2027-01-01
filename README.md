# Decided

Decided keeps subjective engineering choices attached to the code they affect.
A flat directory of Markdown notes records decisions and facts, Rust call sites
carry typed `Decided<T>` / `Open<T>` values, named DuckDB `sql check` blocks
test the beliefs behind the notes, named `proof check=` blocks attach proof
obligations and freshness to notes, and `artifact name=` blocks record
provenance for human-facing evidence such as charts and reports (attention
only, never executed or verified). `wiki check` computes status, appends
results to an append-only ledger, and reports what needs attention including
artifact freshness; `wiki artifact record` records artifact provenance
explicitly.

The authoritative product specification is [`SPEC.md`](SPEC.md). This
repository is a monorepo with two implementations of that specification: the
original Rust workspace under `crates/` and a Blood workspace under `blood/`.
They share the note grammar and status/lock contract, as well as a self-contained
example layout where each example carries its own `wiki/`, `evidence/`, and
`sources.sql`, though the SQL dialect differs (Rust uses DuckDB; Blood uses
SQLite; see [`docs/blood.md`](docs/blood.md)). The Rust MVP lives under
`crates/`, with a self-contained Rust worked example under `examples/worked/`
(`Cargo.toml`, `src/lib.rs`, `wiki/`, `evidence/`, and `sources.sql`), a
matching Blood worked example under `examples/blood/worked/`, and a
self-contained nested example under `examples/microgrid/`.

**New here?** Follow the [quickstart](docs/quickstart.md): it starts from a
small real Rust program with hard-coded judgment calls, adds Decided step by
step, runs the checks, and demonstrates failure and change propagation.

## Repository layout

- `crates/decided/` — value types, Markdown wiki parser, graph validation,
  locked-down DuckDB executor, acceptance locks, status computation, ledgers,
  proof hashing/freshness/locks, artifact provenance hashing/freshness/locks,
  source scanner, manifest/graph artifacts, and Beads runner core.
- `crates/decided-macros/` — `decided!`, `open!`, and `derive!` proc macros.
- `crates/decided-cli/` — the `wiki` binary (`wiki check`, `wiki accept`,
  `wiki prove`, `wiki artifact record`, `wiki graph`, `wiki manifest`,
  `wiki beads sync`).
- `blood/packages/decided/` — Blood core library: value carriers, wiki parser,
  graph validation, source scanner, acceptance locks, status propagation, proof
  freshness, artifact provenance, SQLite SQL execution, JSONL ledgers,
  check/accept orchestration, manifest/graph artifacts, Beads runner and adapter
  (`beads.blood`), and the `run_cli` CLI runner.
- `blood/packages/decided-cli/` — repo-local Blood program root
  (`decided_cli.main`) that provides `std.sys.Host` and delegates to
  `decided.run_cli` (`check`, `accept`, `artifact record`, `manifest`, `graph`,
  `beads sync`).
- `blood/packages/decided-tui/` — self-contained terminal UI built on `tui`,
  including a read-only Beads state (`--bd`).
- `blood/packages/decided-ui/` — self-contained native desktop UI built on `ui`.
- `blood/README.md` — Blood workspace overview.
- `examples/worked/` — self-contained Rust worked example: `Cargo.toml`,
  `src/lib.rs` call sites, `wiki/` notes for the IMU pipeline and tank planning,
  `evidence/imu.csv`, and `sources.sql` DuckDB views (run its commands from
  this directory; see [`examples/worked/README.md`](examples/worked/README.md)).
- `examples/blood/worked/` — Blood worked example with call sites, wiki notes,
  evidence note/artifact provenance and chart script, SQLite `sources.sql`,
  evidence, and generated artifacts (including `artifact-locks.json` and
  `artifact-ledger.jsonl`).
- `workspace.blood`, `package.lock` — Blood workspace definition and pinned
  external packages.
- `docs/philosophy.md` — review of the approach, tensions, and open questions.
- `docs/blood.md` — Blood implementation and port guide.
- `docs/quickstart.md` — self-contained walkthrough on a small Rust project.
- `examples/microgrid/` — nested microgrid example with range-typed controller,
  proof harnesses, evidence, SQL checks, proof locks, and propagation drills.
- `tests/fixtures/` — end-to-end fixtures for the planning status propagation
  and open-decision examples.

## Blood implementation

The Blood workspace under `blood/` implements the same model as a native single
binary with an in-process SQLite backend: the `decided` core package, the
`decided-cli` CLI, self-contained `decided-tui` and `decided-ui` interfaces,
and the `examples/blood/worked/` example. Blood call sites are pure functions
(`decided.decided(...)`, `decided.open(...)`, `decided.derive(...)`), so note
existence is enforced by `decided check`/source scan rather than at compile
time. Blood SQL uses the SQLite dialect, the ledger is JSONL (with a sibling
`artifact-ledger.jsonl` for artifact provenance), proof commands remain
Rust-side, and `decided beads sync` matches the Rust Beads runner (same issue
kinds including `artifact-provenance`) through the external `bd` CLI; the TUI
shows a read-only Beads state; see [`docs/blood.md`](docs/blood.md) for the full
contract comparison, commands, and limitations, and
[`docs/philosophy.md`](docs/philosophy.md) for the design review.

Run the Blood workspace gates from the repository root:

```bash
blood pkg lock
blood check
blood test
```

Run the Blood CLI against the Blood worked example:

```bash
blood run decided_cli.main -- check --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- accept imu_sample_rate --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- artifact record evidence_pilot_chart --root examples/blood/worked --wiki-dir wiki
blood run decided_cli.main -- check --release --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- manifest --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- graph --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- beads sync --dry-run --root examples/blood/worked --wiki-dir wiki --sources sources.sql
```

After recording the artifact and accepting the worked notes in dependency order,
`evidence_pilot_chart` and the other prior notes are `OK`, `contact_time` and
`tank_volume` remain `PROVISIONAL`, artifact `pilot-chart` is `CURRENT`, draft
check exits `0`, and release check exits `1`. `decided accept` is the only Blood
path that writes `acceptance-locks.json`, `decided artifact record` is the only
Blood path that writes `artifact-locks.json` and `artifact-ledger.jsonl`, and
`decided check` appends `ledger.jsonl`; all live under
`examples/blood/worked/plans/decided-mvp/build/` and are generated through the
CLI/accept/record path, never hand-edited.

The TUI and UI search upward from the current directory for
`examples/blood/worked` by default (falling back to a standard `wiki/` +
`sources.sql` layout), show artifact freshness lines/badges
(`pilot-chart: CURRENT`) alongside proof freshness, and accept a note only on an
explicit user action through `decided.accept`. In the TUI, `Up`/`k` and
`Down`/`j` move the selection, `Home`/`End` jump to the first/last note,
`PageUp`/`PageDown` move by 10 notes, `r` reloads, `a` accepts the selected
note, and `q`/`Esc` quit; Accept and error feedback appear in a colored toast
row and colored footer status/key hints (`.Ok` on accept, `.Danger` on errors,
`.Warn` when no note is selected, and `.Info` on reload):

```bash
blood run decided_tui.main -- --help
blood build decided_tui.main -o target/decided-tui.exe
blood build decided_ui.main -o decided-ui.exe
./decided-ui.exe --help
```

`decided beads sync` reconciles the same six derived issue kinds as Rust's
`wiki beads sync` (`open-decision`, `failed-check`, `suspect-decision`,
`ready-query`, `failed-proof`, and `artifact-provenance`) through the external
`bd` CLI. Options are `--dry-run`, `--json`, `--root`, `--wiki-dir`, `--sources`,
`--ledger`, `--lock-file`, `--artifact-lock-file`, `--scan`, `--as-of`, and
`--bd <path>` (default `DECIDED_BD_BIN` or `bd`); the root is passed to `bd -C`.
It computes `decided check` first (appending ledger rows as usual), treats check
failures as report data, and never edits notes or SQL or writes acceptance locks;
closing a Bead never accepts a decision. `--dry-run` still lists existing Beads
to plan but never creates, updates, reopens, adds dependencies, or closes them.
Real sync and `--dry-run` require `bd` to be installed on `PATH` or supplied via
`--bd`/`DECIDED_BD_BIN` (on Windows a direct `.exe` or shell wrapper path may be
needed). The TUI shows a read-only Beads state derived from the current check
report even when `bd` is unavailable: the summary shows `Beads N` with
`(bd unavailable)` or planned create/update/reopen counts, and the selected-note
detail lists issue keys/titles, existing Bead IDs/statuses, and planned actions.
`bd` is selected with `--bd`/`DECIDED_BD_BIN`; there is no Beads sync in the TUI,
no dedicated Beads view, and no new navigation keys.

See [`blood/README.md`](blood/README.md), [`docs/blood.md`](docs/blood.md), and
the package READMEs under `blood/packages/` for options, outputs, and binding
differences. To use the Blood CLI from another Blood project, add the core
`decided` package as a Git dependency and call `decided.run_cli` from a small
local `main` that provides `std.sys.Host` (fetched packages cannot provide
`Host`, and `decided-cli` is not a fetchable dependency); the copy-paste recipe
and required grants are in
[`docs/blood.md`](docs/blood.md#using-decided-from-another-blood-project).
The Rust quickstart commands below run from `examples/worked`.

## Worked-example quickstart

The Rust worked example under `examples/worked/` contains the three IMU notes
from `SPEC.md`:

- `examples/worked/wiki/imu_sample_rate.md` with `sql check=rate-holds`;
- `examples/worked/wiki/imu_cutoff.md` with `sql check=below-nyquist`,
  `sql check=noise-tolerable`, `{{imu_cutoff}}`, `![[imu_sample_rate]]`, and a
  mention of `[[overload_drop_oldest]]`;
- `examples/worked/wiki/overload_drop_oldest.md`.

It also contains the tank-planning notes `peak_flow`, `contact_time` (an open
decision with `ready=pilot-results`), `tank_layout`, `baffle_factor`, and
`tank_volume`. `examples/worked/src/lib.rs` supplies the matching Rust call
sites: `decided!("imu_cutoff", Hertz(40.0))`,
`decided!("overload_drop_oldest", Overload::DropOldest)`,
`decided!("peak_flow", LitresPerSec(100.0))`,
`open!("contact_time", assume: Minutes(30.0))`,
`decided!("baffle_factor", 0.5)`, and
`derive!("tank_volume", |flow, time, baffle| contact_volume(flow, time, baffle))`.

Run the full test suite from the repository root:

```bash
cargo test --workspace
```

From the repository root, run the CLI smoke checks from `examples/worked`, where
the default `wiki` and `sources.sql` paths resolve to the example's own files:

```bash
cd examples/worked

# Draft mode allows the provisional open decision and exits 0 when checks pass.
cargo run -p decided-cli -- wiki check --draft

# Release mode rejects provisional decisions and exits 1.
cargo run -p decided-cli -- wiki check --release

# Generate the graph and manifest under examples/worked/plans/decided-mvp/build/.
cargo run -p decided-cli -- wiki graph
cargo run -p decided-cli -- wiki manifest
```

From the repository root, the same checks can be run with
`--wiki-dir examples/worked/wiki --sources examples/worked/sources.sql` (add
`--ledger`, `--lock-file`, and `--artifact-root` under
`examples/worked/plans/decided-mvp/build/` to keep generated files in the
example).

To record artifact provenance explicitly (for example on an evidence note that
declares an `artifact name=` block):

```bash
cargo run -p decided-cli -- wiki artifact record <note-id>
```

Recording hashes the current note and declared sources, updates
`artifact-locks.json` beside the acceptance lock file, and appends rows to the
DuckDB `decided_artifact_ledger` table. It never executes the declared command
and never writes acceptance locks. `wiki check` reports artifact freshness
(`CURRENT`/`STALE`/`UNRECORDED`) and summary counts without changing exit
codes. The Rust worked example has no artifact note; artifact provenance is
demonstrated by `evidence_pilot_chart` in
[`examples/blood/worked/`](examples/blood/worked/README.md).

The sample IMU evidence (`examples/worked/evidence/imu.csv`) uses far-future
timestamps so the rolling 7-day and 30-day checks in the worked notes stay
deterministic for local smoke runs. `examples/worked/sources.sql` also declares
`pilot_runs` as an empty view before the expected 2027-03-15 pilot date, so the
`pilot-results` ready query reports `WAITING` in the quickstart. Replace that
view when real pilot rows are available; rows make the ready query report
`READY` and make `wiki beads sync` propose a ready-query work item.

To record acceptance explicitly (run from `examples/worked`):

```bash
cargo run -p decided-cli -- wiki accept imu_sample_rate
cargo run -p decided-cli -- wiki accept imu_cutoff
cargo run -p decided-cli -- wiki accept overload_drop_oldest
```

Acceptance locks the note content, the code value, and dependency hashes. Only
`wiki accept` writes the lock file; closing a Beads item never accepts a
decision.

## Wiki note syntax

Notes live in a flat `wiki/` directory as `<id>.md`. The filename stem is the
note ID. IDs use ASCII letters, digits, and underscores and cannot start with a
digit, so the same ID works as a SQL parameter (`$id`).

- `[[x]]` is a mention of note `x`.
- `![[x]]` means this note rests on `x` (a justification edge). Justification
  graphs must be acyclic.
- `{{id}}` in prose substitutes a code value by ID.
- `$id` inside a `sql` block supplies a code value parameter by ID. `$as_of` is
  the built-in check timestamp parameter. Prose uses `{{id}}`, never `$id`.
- Notes never set values, name Rust variables, or contain file paths. Values
  are owned by Rust code and discovered by scanning source files.
- Unknown IDs in mentions, justification links, substitutions, SQL parameters,
  or macro call sites fail validation.

SQL fenced blocks are named `sql check=<name>` or `sql ready=<name>`:

````markdown
```sql check=rate-holds
SELECT median(dt_us) FROM imu
WHERE ts > $as_of::TIMESTAMP - INTERVAL 7 DAY
HAVING count(*) = 0 OR median(dt_us) NOT BETWEEN 990 AND 1010
```
````

Each block must contain exactly one read-only `SELECT` (or `WITH ... SELECT`)
statement; multi-statement, mutating, and direct external-access queries are
rejected. For a `check`, zero rows passes, any returned row fails, and a query
or missing-data error fails. For a `ready`, returned rows mean `READY` (there is
input to decide with), zero rows mean `WAITING`, and a query validation or
execution error reports `ERROR`. Expected-date `LATE` classification is not
implemented in this starter build; encode timing policy in the `ready` query
and its source view.

`sources.sql` declares the only external views available to queries using
single `CREATE VIEW` statements. DuckDB executes with a temporary read-only
database, locked configuration, external access disabled except for declared
source paths, conservative defaults of `256MB` memory and `2` threads, and
temporary storage disabled.

### Artifact blocks

Evidence notes may declare human-facing artifacts (charts, reports, generated
images) with an `artifact name=<name>` fence:

````markdown
```artifact name=pilot-chart
command = python analysis/pilot_chart.py --out evidence/pilot_chart.png
sources = analysis/pilot_chart.py, evidence/imu.csv
```
````

`command` is required and descriptive only; it is never executed. `sources` is
optional and lists comma-separated relative paths (files or directories).
Directories recursively hash all regular files in sorted order, skipping hidden
directories, `target`, `worktrees`, `plans`, `vendor`, `node_modules`, `dist`,
`out`, and symlinks. Artifact names use ASCII letters, digits, underscores, or
hyphens and must be unique per note. Existing `[[x]]`, `![[x]]`, `{{id}}`, and
`$id` syntax is unaffected.

The evidence-note pattern is a fact note carrying the artifact block and prose
explaining how it informed a decision, with decision notes resting on it via
`![[evidence_note]]`. An evidence note may have no `decided!` call site.
Artifacts record no output fields, output bytes, or output hashes; recording
and checks never execute the command, and artifact freshness is attention only
(it never changes decision status or exit codes). If a belief must be checked,
use an SQL `check` over the underlying data.

## Macros and value types

`Decided<T>` and `Open<T>` are transparent value carriers with a public
`value` field, constructors, conversions, and serde support.

- `decided!("id", value)` verifies `wiki/<id>.md` exists at compile time and
  expands to `Decided::new(value)`. The repo's `examples/worked` crate uses this
  for `imu_cutoff`, `overload_drop_oldest`, `peak_flow`, and `baffle_factor`.
- `open!("id", assume: value)` verifies the note and produces an
  `Open::new(value)`, marking the value provisional. It is used for
  `contact_time`. Closing an open decision is an explicit human edit from
  `open!` to `decided!` followed by `wiki accept`; `wiki beads sync` never
  accepts a decision automatically.
- `derive!("id", |upstream_a, upstream_b| expression)` verifies the note,
  passes each upstream binding's `.value` into the closure, wraps the result in
  `Decided`, and records data-flow edges. The upstream parameters must name
  `decided!`/`open!`/`derive!` bindings in scope.

The proc macros resolve notes in this order: `DECIDED_WIKI_DIR` if set, else
the nearest `wiki/` directory walking up from `CARGO_MANIFEST_DIR`, else the
current-directory `wiki/`. This lets nested examples resolve their own wiki;
`examples/worked` resolves its own `examples/worked/wiki`. The CLI source
scanner uses `syn` to recover call sites, values, units, admissible ranges, and
data-flow edges on every run, so graph and manifest data cannot be stale.
Directory scans skip hidden directories, `target`, `worktrees`, `plans`,
`vendor`, `dist`, `node_modules`, symlinks, and `tests/fixtures`; nested example
directories that carry their own `wiki/` (such as `examples/worked/` and
`examples/microgrid/`) are skipped unless that wiki is the active `--wiki-dir`
or the directory is an explicit `--scan` root.

A decision note may have exactly one `decided!` site; duplicate sites are
rejected, and callers can require explicit decision IDs with
`--require-decided <id>`.

## `wiki check` and status

```text
wiki check [--json] [--draft|--release]
           [--wiki-dir <dir>] [--sources <path>] [--ledger <path>]
           [--lock-file <path>] [--artifact-lock-file <path>]
```

Defaults: `--wiki-dir wiki`, `--sources sources.sql`,
`--ledger plans/decided-mvp/build/ledger.duckdb`, draft mode.
`--artifact-lock-file` defaults to `artifact-locks.json` beside the acceptance
lock file. `wiki check` loads and validates the wiki graph, runs a fresh source
scan, uses manifest values for substitutions, SQL parameters, and lock hashing,
executes every query, computes statuses, and appends every query result to the
ledger.

Statuses follow deterministic precedence. A non-`PASS` proof is evaluated
first and marks its note `FAIL` even when the note also has open/provisional
input; otherwise the precedence is:

| Status | Meaning |
| --- | --- |
| `PROVISIONAL` | The note is open, or something it rests on/is computed from is `PROVISIONAL`. |
| `FAIL` | Any SQL check for the note returned rows or could not run, or any proof block on the note is not `PASS`. |
| `UNACCEPTED` | The note or code value changed since acceptance, or a healthy dependency only leaves a stale recorded dependency hash. |
| `SUSPECT` | A dependency the note rests on or is computed from is not `OK` (including `FAIL` or `UNACCEPTED`). |
| `OK` | Lock matches and all checks return no rows, all proofs are `PASS`, and dependencies are `OK`. |

A changed dependency consequently reports `SUSPECT` while that dependency is
non-`OK`; once the dependency is healthy again, the derived note reports
`UNACCEPTED` until it is re-accepted.

Draft mode permits provisional values. Release mode rejects any provisional
decision and returns exit code `1`. Other exit codes are `0` for success and
`2` for usage errors. Any check failure also yields exit code `1`. Reviews can
use `--json` for the stable `CheckReport` shape.

### Ledger

Each run appends one row per query block to the DuckDB table `decided_ledger`
in the configured ledger database (default
`plans/decided-mvp/build/ledger.duckdb`). Rows are never updated or deleted;
reruns append with a new `run_id` and `run_timestamp`. Columns record the note
and check IDs, query kind (`check`/`ready`), result status, decision status,
current git commit, and a content-derived data snapshot identifier over
`sources.sql` and the files/globs it declares.

### Acceptance locks

Acceptance records are stored in a JSON lock file beside the ledger (default
`plans/decided-mvp/build/acceptance-locks.json`) using schema
`decided.acceptance-locks.v1`. A lock is a SHA-256 hash over the note content
hash, the canonical code value hash, and sorted dependency hashes. Explicit
`wiki accept <id> [--json] [--wiki-dir <dir>] [--sources <path>] [--ledger <path>]`
is the only write path.

### Proof obligations and `wiki prove`

Notes may declare named proof blocks with `check=<name>`, `component`,
`harness`, `sources`, and `command` keys:

````markdown
```proof check=dispatch-never-sheds-critical
component = microgrid_controller::dispatch
harness = dispatch_never_sheds_critical
sources = crates/controller/src/lib.rs, crates/proofs/src/lib.rs, crates/proofs/src/main.rs
command = cargo run -q -p microgrid-proofs -- dispatch_never_sheds_critical
```
````

`check=<name>` must be unique per note, all four required keys must be present,
and unknown keys or malformed blocks fail wiki loading. `sources` is a
comma-separated list of files or directories relative to the root that contains
the wiki directory; directories hash all `.rs` files beneath them in sorted
order. The block is a trusted declaration like `sources.sql`, so changing a
proof block or command requires human review. A note with proof blocks is a
verified-claim note and is not required to have a `decided!` call site.

#### Admissible ranges

Numeric unit types declare one admissible range in Rust through
`pub trait Admissible { const MIN: f64; const MAX: f64; }` and explicit
`impl Admissible for <Unit>` blocks. The source scanner extracts those bounds
into manifest/graph `admissible_ranges`, and `wiki check` rejects any decided or
open manifest value outside its unit's range with a clear diagnostic (exit `1`)
before running queries. Call sites, wiki notes, and proof harnesses do not
restate the bounds; proof harnesses read the same `Admissible` constants.

```text
wiki prove [--json] [--wiki-dir <dir>] [--ledger <path>] [--lock-file <path>] [check-name...]
```

`wiki prove` loads and validates the wiki, selects the named proof checks
(deduplicated; no names runs every proof block), and executes each command with
`sh -c` from the root containing the wiki directory. It appends one row per
selected proof to the DuckDB `decided_proof_ledger` table with columns
`run_timestamp`, `run_id`, `note_id`, `check_name`, `harness`, `component`,
`command`, `result`, `detail`, `duration_ms`, `git_commit`, and
`input_hashes`, and atomically updates `proof-locks.json` beside the acceptance
lock file (override with `--lock-file`). It exits `0` only when all selected
proofs pass and `1` on any command failure, input error, or unknown check name;
usage errors exit `2`. `--json` emits a stable `ProveReport` with run metadata
and per-proof results. `wiki check` never executes proof commands.

`proof-locks.json` uses schema `decided.proof-locks.v1` with a `records` map
keyed by `<note_id>:<check_name>`. Each record stores the note and check IDs,
component, harness, command, result (`PASS` or `FAIL`), scheme-qualified
`sha256:<hex>` input hash, run ID/timestamp, git commit, duration in
milliseconds, and optional bounded detail. Input hashes cover the canonical
proof block declaration plus every declared source path: files hash their
bytes, and directories recursively include all `.rs` files sorted by relative
path. Missing or unreadable sources are deterministic proof failures. Stored
freshness states are `PASS`, `FAIL`, `STALE`, and `MISSING`.

`wiki check` reports per-note proof freshness (`PASS` when the stored pass hash
matches, `FAIL` for a stored failure, `STALE` when inputs changed or became
missing/unreadable, and `MISSING` when never run) without executing proof
commands. Its JSON report includes a `proofs` list per note plus summary counts
`proved`, `failed`, `stale`, and `missing`. Any non-`PASS` proof marks its note
`FAIL` even when the note also has `open!` or `sql ready` input, makes
`wiki check` exit `1` in draft and release modes, and propagates `SUSPECT` to
dependents. Missing/unreadable stored source inputs report `STALE` after a
stored pass, `FAIL` for a stored failure, and `MISSING` when never run.

### Artifact provenance and `wiki artifact record`

Artifacts record provenance for human-facing evidence; they are not verifiable
claims. The latest record per note/artifact is stored in `artifact-locks.json`
(default beside `acceptance-locks.json`, schema `decided.artifact-locks.v1`,
keyed `<note_id>:<artifact_name>`) with `note_id`, `artifact_name`, `command`,
`sources`, `note_hash`, `source_hashes`, `input_hash`, `recorded_at`,
`recorded_by`, and `git_commit`. The canonical input hash schema
`decided.artifact-input-hash.v1` uses the same length-delimited framing as
locks/proofs and covers the schema, note ID, artifact name, command, sorted
source declarations, note hash, and sorted `(file_path, file_digest)` pairs.

```text
wiki artifact record <note-id> [--name <name>] [--json] [--wiki-dir <dir>]
                     [--root <dir>] [--ledger <path>] [--lock-file <path>]
                     [--artifact-lock-file <path>] [--recorded-by <name>]
```

Recording is explicit only. `--name` selects one artifact block; the default
records every artifact block on the note. It hashes the current note and
sources, updates `artifact-locks.json` (override with
`--artifact-lock-file`), and appends rows to the append-only DuckDB
`decided_artifact_ledger` table in the configured ledger database. It never
executes the declared command and never writes acceptance locks.

Freshness is `CURRENT` (inputs and note match the latest record), `STALE` (the
note, declaration, or a source changed, or a source is missing/unreadable), or
`UNRECORDED` (never recorded). `wiki check` reports per-note artifacts and
summary counts `artifacts`, `artifacts_current`, `artifacts_stale`, and
`artifacts_unrecorded` in human and JSON output without executing commands.
Artifact freshness is attention only: it never changes `Status`,
`StatusGraph`, `check_failures`, `release_rejected`, or exit codes, and
`--release` behavior is unchanged.

## Graph and manifest outputs

```text
wiki graph    [--output <path>] [--artifact-root <dir>] [--wiki-dir <dir>] [--scan <path>]... [--require-decided <id>]...
wiki manifest [--output <path>] [--artifact-root <dir>] [--wiki-dir <dir>] [--scan <path>]... [--require-decided <id>]...
```

Outputs default under `plans/decided-mvp/build/` relative to the current
directory (for the Rust worked example run from `examples/worked`, that is
`examples/worked/plans/decided-mvp/build/`; overridden by
`DECIDED_ARTIFACT_ROOT` or `--artifact-root`):

- `graph.json` (`decided.graph.v1`) — nodes for every note plus
  `value_kind`/`code_site`, `proof_obligations`, and additive `artifacts`
  metadata (`name`, `command`, `sources`, `line`), wiki edges (mentions,
  justification, prose substitution, SQL parameter), code `data_flow` edges,
  and scanned `admissible_ranges`.
- `manifest.json` (`decided.manifest.v1`) — one entry per `decided!`, `open!`,
  or `derive!` site with ID, kind, value, unit when present, code site, captured
  expression/arguments, and upstream IDs, plus `admissible_ranges` from Rust
  `impl Admissible` blocks. Manifest entries are unchanged by artifacts.

`--scan <path>` is repeatable for custom Rust source roots; the default is the
current directory. Both commands validate the wiki graph and macro call sites
before writing.

## Beads integration

The wiki and code are the record of what was decided and why. Beads is a
derived, disposable **attention queue** for work that follows from that record.
The sync is one-way: there is no per-note setting that maps a note to a Bead —
the computed state of every note determines which work items exist. One note
can produce more than one item (for example a failed check and a `SUSPECT`
status).

### What maps to what

| Computed condition | Bead kind and title | Gate / notes |
| --- | --- | --- |
| Open decision (`open!` site or note with a `ready` block) | `open-decision: <id>` | `decided.human_acceptance_gate=true`, marked provisional; closing it does **not** accept the decision |
| Any `sql check` fails on a note | `failed-check: <id>` | Reports the failure; the runner never rewrites or loosens wiki notes or SQL queries |
| Any proof on a note is `FAIL`, `STALE`, or `MISSING` | `failed-proof: <id> <check>` | Reports note, check, result, and detail; has no human acceptance gate and never auto-accepts or loosens checks |
| Any `artifact` block has freshness `STALE` or `UNRECORDED` (skip `CURRENT`) | `artifact-provenance: <id> <artifact>` | Attention only (never changes decision status or acceptance); reports note, artifact, result, and detail; type `task`, label `decided`, provisional when the note is provisional, no human acceptance gate |
| Note status is `SUSPECT` | `suspect-decision: <id>` | Points at the dependency chain that is not `OK` |
| `sql ready` query returns rows | `ready-query: <id>` | Signals that input is available to make the decision |

This mapping applies to both Rust `wiki beads sync` and Blood `decided beads
sync`. Each item is keyed by `(note_id, issue_kind)` and carries metadata
`decided.note_id`, `decided.issue_kind`, `decided.dedup_key`,
`decided.provisional`, and acceptance-gate fields, plus a `decided` label.
`failed-proof` items additionally carry `decided.check_name` and
`decided.proof_result`, and are keyed by
`<note_id>:failed-proof:<check_name>`. `artifact-provenance` items additionally
carry `decided.artifact_name` and `decided.artifact_result`, are keyed by
`<note_id>:artifact-provenance:<artifact_name>`, and are titled
`Artifact provenance: <note_id> <artifact_name> (<STALE|UNRECORDED>)`. Reruns
create missing items, update changed ones, and reopen a closed Bead when its
condition is still present, using the dedup key instead of creating a duplicate.
The existing five kinds, keys, and metadata are unchanged.

### Running sync

```text
wiki beads sync [--dry-run] [--json]
                [--wiki-dir <dir>] [--sources <path>] [--ledger <path>] [--bd <path>]
```

`wiki beads sync` computes the same check/status report and reconciles work
items through the real `bd` CLI adapter, or another `--bd`/`DECIDED_BD_BIN`
binary. Items are written to the Beads store that `bd` resolves for the current
repository/root (inside a Gas City rig, that rig's store). Use `--dry-run` to
list planned actions without mutating Beads. Sync is manual: schedule it from a
cron job, git hook, CI step, or Gas City order if you want it periodic. Blood
exposes the same reconciliation as `decided beads sync` with the same six issue
kinds, dry-run, and no-acceptance rules; see [`docs/blood.md`](docs/blood.md).

### What sync does and does not do

Does:

- Reconciles the item kinds above idempotently (create / update / reopen /
  unchanged), and computes the status report first (appending ledger rows as
  `wiki check` does).
- Attaches blocking dependencies only where explicitly requested for
  non-provisional work; provisional items never receive blockers.

Does not:

- Auto-close Beads when a condition clears. Closing is bookkeeping for the
  person or agent who resolved the condition.
- Edit wiki notes, SQL, `sources.sql`, code, or acceptance locks, or accept
  decisions.
- Derive blocking dependencies from the wiki graph yet. The core reconciliation
  API supports explicit dependencies, but the built-in issue mapping emits
  none; arbitrary per-note mappings or graph-derived blockers require extending
  the mapping.

### Closing the loop

Closing a Bead by itself changes nothing: closing an `open-decision` Bead does
not accept the decision, and `wiki beads sync` will reopen a closed Bead if its
condition is still present. Resolve the condition in the record first:

1. Fix the source of truth — the note, evidence, code value, SQL query, or
   proof harness that caused the condition.
2. Recompute with `wiki check --draft` (and `--release` when the release gate
   matters).
3. Accept what changed with `wiki accept <id>`. Follow the dependency chain:
   accepting an upstream note fixes its own status, but dependents whose
   recorded dependency hash changed come back `UNACCEPTED` (or `SUSPECT` while
   the dependency is not `OK`) and need their own re-accept.
4. Run `wiki beads sync --dry-run` and confirm the resolved
   `(note_id, issue_kind)` no longer appears.
5. Close the Bead with a reason naming the commit and result, then rerun sync
   to confirm it stays closed. If the condition reappears later, sync reopens
   the same Bead.

| Bead | Close only after |
| --- | --- |
| `failed-check: <id>` | The underlying problem is fixed (data repaired, value/note deliberately revised, or SQL corrected with human judgment — not loosened to go green), `wiki check` passes, and any changed note/value is re-accepted. |
| `artifact-provenance: <id> <artifact>` | The note, declaration, or sources are fixed if needed and provenance is re-recorded with `wiki artifact record` (Rust) or `decided artifact record` (Blood) so `wiki check`/`decided check` reports `CURRENT`; never hand-edit artifact locks or ledgers. |
| `suspect-decision: <id>` | The non-`OK` upstream dependency is resolved and accepted, and the note itself is `OK` again (or explicitly re-accepted). |
| `open-decision: <id>` | The decision is made: code changes `open!` to `decided!`, note prose is updated, any `sql ready=` block is removed or converted to a `check`, affected proofs are refreshed if present, `wiki accept <id>` records the lock, and `wiki check --release` no longer rejects it. |
| `ready-query: <id>` | The returned data was used to decide: update the note/value, flip `open!` to `decided!`, remove/convert the ready block, `wiki accept`, then close the ready-query and open-decision Beads together. If the data is not enough to decide, do not close — sync will reopen it. |

Example (`contact_time`): pilot results arrive and the ready query returns rows,
so `ready-query` and `open-decision` Beads appear. Change
`open!("contact_time", assume: Minutes(30.0))` to
`decided!("contact_time", Minutes(35.0))`, update the note and drop the ready
block, run `wiki check --draft` (`contact_time UNACCEPTED`, derived
`tank_volume` non-`OK`), `wiki accept contact_time`, `wiki accept tank_volume`,
and confirm `wiki check --release` is clean. `wiki beads sync --dry-run` no
longer lists `contact_time`; close both Beads with the commit and acceptance,
then rerun sync to confirm they stay closed.

The Bead is a notification/history object; the wiki, acceptance locks, and
ledger are the state.

## Worked planning/status fixtures

`tests/fixtures/planning_status/` mirrors the `SPEC.md` status propagation
example. After accepting every note and revising `tank_layout`, `wiki check`
reports:

| Note | Status |
| --- | --- |
| `tank_layout` | `UNACCEPTED` |
| `baffle_factor` | `SUSPECT` |
| `tank_volume` | `SUSPECT` |
| `contact_time` | `OK` |
| `peak_flow` | `OK` |

`tests/fixtures/open_decision/` mirrors the open-decision example with
`open!("contact_time", assume: Minutes(30.0))`, `ready=pilot-results`, and
`derive!("tank_volume", ...)`. After accepting every note, `contact_time` and
`tank_volume` are `PROVISIONAL`, while `peak_flow`, `tank_layout`, and
`baffle_factor` are `OK`; the ready query is `WAITING`. Draft check exits `0`
and release check exits `1`.

## Nested microgrid example

[`examples/microgrid/`](examples/microgrid/README.md) is a self-contained
nested example with its own `wiki/`, `sources.sql`, evidence CSVs, lock files,
range-typed Rust controller, simulator, and self-contained proof checker. Its
notes demonstrate `decided!`/`open!`/`derive!` call sites in a nested package,
admissible unit ranges, five proof obligations, SQL checks, open decisions with
ready queries, and all status transitions.

Run these from `examples/microgrid`:

```bash
# Regenerate deterministic seed-42 evidence (baseline by default):
cargo run -q -p microgrid-sim
# Run all five proof harnesses directly, or run them through Decided:
cargo run -q -p microgrid-proofs
cargo run -q -p decided-cli -- wiki prove
# Draft passes; release rejects the baseline provisional open decisions:
cargo run -q -p decided-cli -- wiki check --draft
cargo run -q -p decided-cli -- wiki check --release
# Inspect derived Beads work items without mutating Beads:
cargo run -q -p decided-cli -- wiki beads sync --dry-run
# Run all seven propagation drills against a temporary copy:
bash scripts/drill.sh
```

`examples/microgrid/README.md` documents the full command set, how to close the
open decisions with `wiki accept`, proof freshness and lock behavior, and each
drill. From the repository root the same workspace validation gates apply:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --offline -- -D warnings
cargo test --workspace --offline
```

## Scope, out of scope, and open questions

The MVP preserves the full input target `dw-uck` scope from `SPEC.md` and the
requirements artifact: value types and macros, wiki parsing and graph
validation, locked-down DuckDB execution, acceptance locks and status
computation, `wiki check` plus append-only ledger, generated graph/manifest,
open decisions and ready queries, proof obligations/freshness, artifact
provenance locks/freshness, deduplicating Beads runner, worked examples, docs,
and tests. Nothing from the input target is silently dropped.

Explicitly out of scope for the MVP:

- Formal verifier integration (Verus, Kani, Lean, or translation-based
  verification) is out of scope; Decided includes only the in-repo
  proof-obligation contract, freshness, ledger, locks, and arbitrary proof
  commands such as the self-contained microgrid checker.
- Artifact command execution, output-byte or output-hash storage/verification,
  and automated chart checks are out of scope. Artifacts record descriptive
  provenance only and never gate decisions, status, or exit codes; stale or
  unrecorded artifacts surface as attention-only `artifact-provenance` Bead
  items in both implementations.
- Choosing or integrating an external graph/sign-off tool (throughline,
  Doorstop) or a version-control provenance layer such as DeltaDB.
- Production UI/dashboard, Gantt chart rendering, or a full schedule engine
  beyond generated graph/manifest and ready-query reporting for the Rust MVP;
  the Blood packages include self-contained TUI/UI interfaces (see
  [`docs/blood.md`](docs/blood.md)), but not Gantt rendering or a full schedule
  engine.
- Autonomous acceptance policy configuration beyond the default human-accepts
  rule; changing lock rules or `sources.sql` requires human review.
- Public-health/safety sign-off workflow beyond representing the policy; no
  signature capture system is required.
- Remote/multi-user deployment, cloud sources, or non-DuckDB SQL engines.

Open questions retained from the requirements:

- Keeping `![[ ]]` strict enough that `SUSPECT` stays meaningful; no automated
  discovery of unrecorded wiring/fallback decisions is specified.
- Hashing whole notes can cause re-acceptance over typo fixes; the MVP follows
  SPEC rule 8 literally.
- External verifier choice and external graph/provenance tooling are deferred.
- CLI flag names/formats and DuckDB resource-limit values are implementation
  choices documented above (`256MB`, `2` threads, temporary storage disabled).
- Artifact provenance is a trusted log of claimed command text and note/source
  hashes, not proof that an output was produced; stale artifacts are attention
  only, surface as `artifact-provenance` Bead items, and appear in the TUI's
  read-only Beads state, while displaying proposed artifact outputs in the UI is
  future work.

## Testing and verification

`cargo test --workspace` runs the core library tests, macro compile-fail
fixtures, CLI integration tests, worked-example tests, and end-to-end fixtures.
Coverage includes parsing, macros/build checks, unknown IDs, justification
cycles, SQL pass/fail/missing-data/error outcomes, DuckDB lockdown, lock/status
transitions, ledger appends, graph/manifest output, ready queries, draft versus
release behavior, proof freshness, artifact provenance hashing/freshness/
recording, Beads runner deduplication, six-kind issue mapping (including
`artifact-provenance`), and no-loosening behavior.

## License

Licensed under the Apache License, Version 2.0. See [`LICENSE`](LICENSE).
