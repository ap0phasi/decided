# decided (Blood core)

The `decided` Blood core library implements the pure, file-oriented parts of
the model: value carriers, wiki parsing and graph validation, source scanning,
acceptance lock hashing/JSON, status propagation, proof input hashing/freshness,
artifact provenance hashing/freshness/recording, SQLite-backed `sources.sql`
loading and query execution, append-only JSONL query and artifact ledgers,
`check`/`accept` orchestration with human/JSON reports, and manifest/graph JSON
artifacts.

It is one package in the Blood workspace, alongside the `decided` CLI, terminal
UI, native desktop UI, and the worked example. Proof command execution remains
Rust `wiki prove` (Blood checks proof freshness read-only), admissible range
enforcement in `decided check` is still a follow-up, the ledgers are JSONL, SQL
runs on SQLite, and Beads is the only feature not ported. Artifact commands are
never executed, no output bytes or hashes are stored, and artifact freshness is
attention only.

All files use `namespace decided`. Call sites spell the value constructors as
`decided.decided(...)`, `decided.open(...)`, and `decided.derive(...)`.

## Workspace

- [`decided-cli`](../decided-cli/README.md) — `decided` CLI (`check`, `accept`,
  `artifact record`, `manifest`, `graph`).
- [`decided-tui`](../decided-tui/README.md) — terminal UI built on `tui`.
- [`decided-ui`](../decided-ui/README.md) — native desktop UI built on `ui`.
- [`examples/blood/worked`](../../../examples/blood/worked/README.md) — worked
  example with wiki, SQLite `sources.sql`, evidence, and generated artifacts.
- [`docs/blood.md`](../../../docs/blood.md) — implementation and port guide.
- [`docs/philosophy.md`](../../../docs/philosophy.md) — design review.

## Modules

### `value.blood`

- `Decided<T> { pub value: T }`, `Open<T> { pub value: T }`
- `Decided.new`, `Decided.from_value`, `Decided.into_value`
- `Open.new`, `Open.assume`, `Open.into_value`, `Open.decide() -> Decided<T>`
- `decided<T>(id: str, move value: T) -> Decided<T>`
- `open<T>(id: str, move value: T) -> Open<T>`
- `derive<T>(id: str, move value: T) -> Decided<T>`

The `id` is carried for call-site compatibility; values are still discovered by
the source scanner, not by runtime I/O.

### `model.blood`

- `Error` enum plus `Error.describe(e) -> str`
- `Status` (`Ok`, `Fail`, `Suspect`, `Unaccepted`, `Provisional`),
  `Status.as_str`, `Status.is_ok`, `Status.is_provisional`
- `BuildMode` (`Draft`, `Release`), `BuildMode.as_str`, `BuildMode.permits`
- `CodeSite`, `Link`, `Substitution`, `SqlParameter`, `SqlBlockKind`,
  `SqlBlock`, `ProofBlock`, `ArtifactBlock`
- `SqlBlock.code_parameters(block) -> Vec<SqlParameter>` (excludes `$as_of`)
- `Note` with `Note.check_blocks`, `Note.ready_blocks`, `Note.proof_block`,
  `Note.artifact_block`, and `Note.artifacts`
- `Wiki { pub notes: Map<str, Note>, pub ids: Vec<str> }` with
  `Wiki.contains`, `Wiki.get`, `Wiki.len`
- `ValueKind` (`Decided`, `Open`, `Derive`) and `ValueKind.as_str`
- `ScalarValue` (`Null`, `Bool`, `Int`, `Float`, `Text`) with
  `ScalarValue.to_json`, `ScalarValue.render` (prose substitution text), and
  `ScalarValue.canonical` (acceptance-lock canonical text matching the Rust
  implementation, including Rust-debug string quoting and `40.0` float shape)
- `render_pretty(value) -> str` (2-space JSON plus trailing newline)

### `wiki.blood`

- `validate_note_id(id) -> bool`
- `parse_note(id, source) -> Note fails { Error }`
- `load_wiki(wiki_dir) -> Wiki needs { std.sys.Fs } fails { Error }`
- `Wiki.load(wiki_dir)` method alias

Parsing follows the Rust reference: backtick/tilde fences, named
`sql check=`, `sql ready=`, `proof check=`, and `artifact name=` blocks, exact
duplicate-name checks, proof and artifact key validation, `sources`
relative-path validation, prose `[[x]]` / `![[x]]` / `{{id}}` scanning with
assignment rejection, SQL single-statement read-only validation, and `$id`
parameter extraction ignoring quoted strings and SQL comments.

The SQL validator rejects the shared forbidden-keyword set as whole words
outside strings/comments and rejects external-access functions (`read_*` and
`glob`, `parquet_scan`, `csv_scan`, `json_scan`, `sqlite_scan`,
`postgres_scan`, `mysql_scan`, `iceberg_scan`, `delta_scan`) when called.
Unlike the Rust wiki parser (which scans forbidden keywords only after `WITH`),
this validator scans the whole statement; it does not yet reject DuckDB
replacement scans such as `FROM 'file.csv'`.

### `graph.blood`

- `validate_links(wiki) fails { Error }` — mentions, justifications,
  substitutions, and SQL parameters (except `$as_of`)
- `validate_justification_cycles(wiki) fails { Error }` — DFS with cycle path
- `validate_wiki(wiki) fails { Error }` — both checks
- `justification_dependencies(wiki, id) -> Vec<str>` — unique, sorted
- `data_flow_dependencies(scan, id) -> Vec<str>` — unique, sorted upstream IDs
- `validate_sites(wiki, scan) fails { Error }` — call-site notes exist and no
  note has duplicate `decided` sites
- `lock_values(scan) -> Map<str, str> fails { Error }` — canonical code values
  keyed by note ID; duplicate IDs fail

### `scan.blood`

- `ScannedSite`, `AdmissibleRange`, `Scan`
- `scan_sources(root) -> Scan needs { std.sys.Fs } fails { Error }`

The scanner walks `.blood` files under a root file or directory, skipping
hidden directories, `target`, `worktrees`, `plans`, `vendor`, `node_modules`,
`dist`, `out`, a top-level `blood` directory relative to the scan root, symlink
entries, and `*_tests.blood` files. Files are processed in sorted relative-path
order; call sites come out ordered by `(file, line, column)`.

Calls are recognized lexically outside line comments, strings, raw strings, and
char literals. Captured values cover string/bool/int/float literals (including
negative numbers), `Unit(inner)` calls, `Unit.Variant` paths, and single-field
`Unit { field: expr }` structs; other expressions are preserved as `Text` with
the raw expression. `derive` sites track upstream note IDs by resolving
identifiers in the expression against earlier `let` bindings in the same file.
Arguments after the first two are rejected and the note-ID argument must be a
string literal.

Admissible ranges are parsed from single-line declarations of the form
`type <Unit> = <base> where self >= <min> && self <= <max>` (optional leading
`pub`); duplicate unit ranges are rejected.

### `lock.blood`

- `LOCK_FILE_SCHEMA = "decided.acceptance-locks.v1"`, `SHA256_SCHEME = "sha256:"`
- `sha256_digest_bytes`, `sha256_digest_str`, `hash_note_content`,
  `hash_code_value`, `append_field`
- `DependencyHash`, `AcceptanceLock`, `LockDiff`
- `AcceptanceLock.compute(note_content, code_value, dependency_hashes)`
  (sorts dependencies by ID), `recomputed_hash`, `matches`, `diff`
- `LockDiff.is_match`, `LockDiff.has_content_change`
- `AcceptanceMetadata`, `AcceptanceRecord`, `LockFile`
- `LockFile.new`, `insert_record`, `accept` (consumes and returns the updated
  file), `record`, `to_json`, `from_json`
- `load_lock_file`, `load_lock_file_or_default`, `save_lock_file`
- `default_lock_path`, `lock_path`

Lock payloads use the same length-delimited framing as Rust
(`name=u64_be(len):value\n`). Tests pin the SHA-256 of `"abc"` and a fixed
acceptance-lock combined hash computed independently from the Rust framing.
JSON output is sorted (record IDs and dependency IDs), 2-space pretty printed,
and ends with a newline.

### `status.blood`

- `DecisionStatusInput` with `DecisionStatusInput.new(current_lock, accepted_lock)`
- `compute_status(input, dependency_statuses) -> Status`
- `StatusGraph` with `new`, `insert`, `len`, `status(id)`, `compute_all()`
- `provisional_decisions(statuses) -> Vec<str>` (sorted)
- `release_rejected(statuses) -> Vec<str>` (sorted)
- `BuildMode.rejected`, `BuildMode.enforce_status`, `BuildMode.enforce`

Status precedence matches the Rust implementation: proof failure, provisional,
SQL check failure, missing/diffed own lock, non-OK dependency (`Suspect`),
stale dependency hashes/combined hash (`Unaccepted`), then `OK`.

### `proof.blood`

- `PROOF_LOCK_SCHEMA = "decided.proof-locks.v1"`,
  `DEFAULT_PROOF_LOCK_FILE_NAME = "proof-locks.json"`
- `ProofResult` (`Pass`, `Fail`, `Stale`, `Missing`) with `as_str` and `parse`
- `proof_record_key(note_id, check_name) -> "<note_id>:<check_name>"`
- `proof_lock_path(acceptance_lock_file)`
- `ProofLockRecord`, `ProofLockFile` with `new`, `insert_record`, `record`,
  `freshness`, `to_json`, `from_json`
- `load_proof_lock_file`, `load_proof_lock_file_or_default`,
  `save_proof_lock_file`
- `compute_proof_input_hash(block, root) -> str needs { std.sys.Fs } fails { Error }`

Input hashing matches the Rust framing and was checked against an independently
computed expected digest. Directory sources hash `.rs` and `.blood` files
recursively, sorted by root-relative path; file entries are sorted and
deduplicated. Proof freshness is read-only: no proof commands are executed.
`std.sys.Fs.stat` reports symlinks as `Symlink` rather than following them, so
a declared proof source that is a symlink is rejected as unreadable instead of
traversed.

### `artifact.blood`

- `ARTIFACT_LOCK_SCHEMA = "decided.artifact-locks.v1"`,
  `ARTIFACT_INPUT_HASH_SCHEMA = "decided.artifact-input-hash.v1"`,
  `DEFAULT_ARTIFACT_LOCK_FILE_NAME = "artifact-locks.json"`,
  `DEFAULT_ARTIFACT_LEDGER_FILE_NAME = "artifact-ledger.jsonl"`
- `ArtifactResult` (`Current`, `Stale`, `Unrecorded`) with `as_str`
- `ArtifactRecord`, `ArtifactInputHash`, `ArtifactLockFile`
- `artifact_record_key(note_id, artifact_name) -> "<note_id>:<artifact_name>"`
- `artifact_lock_path`, `default_artifact_lock_path`,
  `artifact_ledger_path`, `default_artifact_ledger_path`
- `ArtifactLockFile.new`, `insert_record`, `record`, `freshness`,
  `freshness_with_detail`, `to_json`, `from_json`
- `load_artifact_lock_file`, `load_artifact_lock_file_or_default`,
  `save_artifact_lock_file`
- `compute_artifact_input_hash`, `record_artifact`
- `RecordOptions`, `RecordReport` with `render_human`/`render_json`, and
  `record_artifacts`

Artifact input hashes use the same length-delimited framing as locks/proofs
(`name=u64_be(len):value\n`) and cover the schema, note ID, artifact name,
command, sorted source declarations, full note content hash, and sorted
`(file_path, file_digest)` pairs. Files hash their raw bytes; directories
recursively include regular files sorted by relative path, skipping hidden
directories, `target`, `worktrees`, `plans`, `vendor`, `node_modules`, `dist`,
`out`, and symlinks. `record_artifacts` selects `--name` or all artifact blocks
on a note, writes `artifact-locks.json`, and appends `artifact-ledger.jsonl`
beside `ledger.jsonl` (default `plans/decided-mvp/build/artifact-ledger.jsonl`).
Commands are never executed, no output bytes or hashes are stored, and freshness
is read-only.

### `sources.blood`

- `load_sources(sources_path, root) needs { std.sys.Fs, sql.Db } fails { Error }`
- `compute_data_snapshot(sources_path, root) -> str needs { std.sys.Fs } fails { Error }`

`sources.sql` comments are stripped and statements split on `;`. Supported
source forms are `CREATE VIEW <name> AS SELECT * FROM read_csv_auto('<path>')`,
`read_csv('<path>', header = true, columns = { 'col': 'TYPE' })`,
`SELECT ... WHERE FALSE` empty views, and any other `CREATE VIEW` without
`read_csv` (executed directly through SQLite). Relative CSV paths are resolved
relative to the directory containing `sources.sql` (falling back to `root` when
it has no directory) and loaded into SQLite tables; `read_csv_auto` reads a
header row and infers
`INTEGER`/`REAL`/`TEXT`; explicit `columns` maps accept `VARCHAR`/`TEXT`,
`DOUBLE`/`REAL`/`FLOAT`, and `INTEGER`/`BIGINT`/`INT`. Empty fields become SQL
`NULL`. Data snapshot hashes `sources.sql` plus referenced CSV paths and
contents in sorted order, using `<missing>` markers for unavailable files.

### `sql.blood`

- `QueryOutcome` (`Pass`, `Fail { detail }`), `ReadyOutcome`
  (`Ready { row_count }`, `Waiting`, `Error { detail }`)
- `substitute_sql(sql_text, values, as_of) -> Result<(str, Vec<sql.Val>), str>`
- `execute_check(sql_text, values, as_of) -> QueryOutcome needs { sql.Db }`
- `execute_ready(sql_text, values, as_of) -> ReadyOutcome needs { sql.Db }`

Substitution rewrites `$name` placeholders outside quotes/comments to `?` bind
parameters, supports `$as_of` (including `::TIMESTAMP` and
`- INTERVAL N DAY|HOUR|MINUTE` as SQLite `datetime(?, '-N unit')`), and
preserves repeated placeholders. Queries are wrapped in
`SELECT COUNT(*) FROM (...)`; zero rows pass a check, rows fail it, and ready
queries report rows or `Waiting`. SQLite is the execution dialect rather than
DuckDB (no `median`, `quantile_cont`, or DuckDB CSV functions in wiki SQL).

### `ledger.blood`

- `DEFAULT_LEDGER_FILE = "plans/decided-mvp/build/ledger.jsonl"`,
  `DEFAULT_ARTIFACT_LEDGER_FILE = "plans/decided-mvp/build/artifact-ledger.jsonl"`
- `LedgerRow`, `ArtifactLedgerRow`
- `append_ledger(path, rows) needs { std.sys.Fs } fails { Error }`
- `read_ledger(path) -> Vec<LedgerRow> needs { std.sys.Fs } fails { Error }`
- `append_artifact_ledger(path, rows) needs { std.sys.Fs } fails { Error }`
- `read_artifact_ledger(path) -> Vec<ArtifactLedgerRow> needs { std.sys.Fs } fails { Error }`

Rows are JSON objects, one per line, with `detail` and `decision_status`
written as `null` when absent. Artifact ledger rows record run metadata, note
and artifact IDs, command text, source arrays/hashes JSON, note/input hashes,
recorder, and git commit. Append creates parent directories and preserves
existing rows; a missing ledger reads as empty and malformed JSON lines fail.

### `check.blood`

- `CheckOptions`, `QueryReport`, `ProofReport`, `ArtifactReport`, `NoteReport`,
  `CheckReport`
- `CheckOptions` defaults: `wiki_dir = "wiki"`, `sources = "sources.sql"`,
  `ledger = DEFAULT_LEDGER_FILE`, `lock_file = ""` (defaults to
  `plans/decided-mvp/build/acceptance-locks.json` under `root`),
  `artifact_lock_file = ""` (defaults to `artifact-locks.json` beside the
  acceptance lock file), `root = "."`, `scan_root = ""` (defaults to `root`),
  `mode = .Draft`, `as_of = .None`
- `CheckReport.exit_code`, `CheckReport.render_human`, `CheckReport.render_json`
- `compute_current_locks(wiki, scan) -> Map<str, AcceptanceLock> fails { Error }`
- `check(options) -> CheckReport needs { std.sys.Fs, std.sys.Clock, std.sys.Env } fails { Error }`
- `AcceptOptions`, `AcceptReport` with `AcceptReport.render_human` and
  `AcceptReport.render_json`
- `accept(options) -> AcceptReport needs { std.sys.Fs, std.sys.Clock, std.sys.Env } fails { Error }`

`check` loads and validates the wiki, scans and validates sites, computes
current locks (justification plus data-flow dependencies), loads acceptance,
proof, and artifact lock files, runs every SQL block in an in-memory SQLite
database, reads proof freshness without executing proofs, computes artifact
freshness read-only (`CURRENT`/`STALE`/`UNRECORDED`), computes statuses, appends
one ledger row per query, and reports draft/release results. Its JSON report
includes per-note `artifacts` plus summary counts `artifacts`,
`artifacts_current`, `artifacts_stale`, and `artifacts_unrecorded`; artifact
freshness is attention only and never changes `Status`, `check_failures`,
`release_rejected`, or `CheckReport.exit_code`. If `sources.sql` is missing,
checks run without tables and fail with query errors; if it exists but cannot be
loaded, `check` fails with that error. `accept` is the only Blood path that
writes acceptance locks; it computes the note's current lock and records the
acceptance timestamp and user (`accepted_by`, then `USER`, then `USERNAME`, then
`"blood accept"`).

### `artifacts.blood`

- `manifest_json(scan) -> str` (`decided.manifest.v1`)
- `graph_json(wiki, scan) -> str` (`decided.graph.v1`)

Manifest entries are sorted by code site and note ID; graph nodes are sorted by
ID and include additive `artifacts` metadata (`name`, `command`, `sources`,
`line`) when declared. Graph edges include wiki
mention/justification/substitution/SQL-parameter edges (`origin: "wiki"`) and
derive data-flow edges (`origin: "code"`); artifacts add no new edge. Both
include sorted `admissible_ranges` only when present.

## Tests

Sibling `*_tests.blood` files cover value construction, scalar rendering,
wiki parsing and error cases, graph link/cycle/call-site validation, scanner
recognition and skip rules, admissible ranges, lock hash vectors and JSON
round-trips, status precedence and graph propagation/cycles, proof hashing,
lock JSON, and freshness transitions, artifact input hashing, freshness
transitions, recording, and JSON round-trips, SQLite source loading and CSV
parsing, SQL parameter substitution and check/ready outcomes, JSONL query and
artifact ledger appends, `check`/`accept` orchestration with reports and
proof/artifact freshness, and manifest/graph artifacts.

Run from the repository root:

```sh
blood check
blood test
```
