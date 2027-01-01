# AGENTS.md

Guidance for coding agents working in this repository.

## Project

`decided` keeps subjective engineering choices attached to the code they
affect: Rust call sites carry `Decided<T>` / `Open<T>` values, a flat `wiki/`
directory records decisions and facts, DuckDB `sql check` blocks test beliefs
against evidence, proof blocks attach proof obligations, and `artifact name=`
blocks record provenance for human-facing evidence (attention only, never
executed or verified). The repository is a monorepo with two implementations of
`SPEC.md`: Rust under `crates/` and Blood under `blood/` (pure-function call
sites, SQLite SQL, JSONL ledgers, self-contained TUI/UI). `SPEC.md` is the
authoritative product specification; `README.md` documents the implementations
and commands, and `docs/blood.md` documents the Blood binding and its
differences.

## Layout

- `crates/decided/` — core library: value types, wiki parser, graph validation,
  DuckDB executor, acceptance locks, status computation, ledgers, proofs,
  artifact provenance, source scanner, graph/manifest artifacts, Beads runner.
- `crates/decided-macros/` — `decided!`, `open!`, `derive!` proc macros.
- `crates/decided-cli/` — `wiki` binary (`wiki artifact record` included).
- `blood/packages/decided/` — Blood core library: values, wiki parser, graph
  validation, scanner, locks, status, proof freshness, artifact provenance,
  SQLite SQL, JSONL ledgers, check/accept, artifacts, and Beads runner/`bd`
  adapter (`beads.blood`).
- `blood/packages/decided-cli/` — Blood repo-local program root
  (`decided_cli.main`): provides `std.sys.Host` and delegates to
  `decided.run_cli` (including `beads sync`); CLI logic lives in core `cli.blood`.
- `blood/packages/decided-tui/` — Blood terminal UI built on `tui`, with a
  read-only Beads state (`--bd`).
- `blood/packages/decided-ui/` — Blood native desktop UI built on `ui`.
- `examples/worked/` — self-contained Rust worked example: `Cargo.toml`,
  `src/lib.rs` call sites, `wiki/`, `evidence/`, and `sources.sql`.
- `examples/blood/worked/` — Blood worked example with its own wiki (including
  `evidence_pilot_chart.md` and `analysis/pilot_chart.py`), SQLite
  `sources.sql`, evidence, generated artifacts, and `artifact-locks.json` /
  `artifact-ledger.jsonl`.
- `workspace.blood`, `package.lock` — Blood workspace and pinned dependencies.
- `examples/microgrid/` — self-contained nested example with its own `wiki/`,
  `sources.sql`, evidence, locks, proofs, and drill script.
- `docs/philosophy.md`, `docs/blood.md` — design review and Blood port guide.
- `tests/fixtures/` — end-to-end fixtures.

## Commands

Workspace gates run from the repository root:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --offline -- -D warnings
cargo test --workspace --offline
```

Worked Rust example (run from `examples/worked`):

```bash
cargo run -p decided-cli -- wiki check --draft
cargo run -p decided-cli -- wiki check --release
cargo run -p decided-cli -- wiki prove
cargo run -p decided-cli -- wiki artifact record <note-id>
cargo run -p decided-cli -- wiki beads sync --dry-run
```

The CLI defaults are still `wiki` and `sources.sql` for any project/example
directory. From the repository root, pass `--wiki-dir examples/worked/wiki
--sources examples/worked/sources.sql` instead (and put `--ledger`,
`--lock-file`, or `--artifact-root` under
`examples/worked/plans/decided-mvp/build/` to keep generated files in the
example). `wiki check` and `decided check` also accept
`--artifact-lock-file <path>` to override the default `artifact-locks.json`
beside the acceptance lock file.

Microgrid example (run from `examples/microgrid`):

```bash
cargo run -q -p microgrid-sim
cargo run -q -p microgrid-proofs
cargo run -q -p decided-cli -- wiki prove
cargo run -q -p decided-cli -- wiki check --draft
bash scripts/drill.sh
```

Blood gates and example commands (run from the repository root; run
`blood pkg lock` after manifest changes):

```bash
blood pkg lock
blood check
blood test
blood run decided_cli.main -- check --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- accept <note-id> --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- artifact record <note-id> --root examples/blood/worked
blood run decided_cli.main -- manifest --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- graph --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- beads sync --dry-run --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_tui.main -- --help
blood build decided_ui.main -o decided-ui.exe
```

Blood `beads sync` (and `--dry-run`) requires the external `bd` CLI to be
installed and on `PATH` (or supplied with `--bd <path>` / `DECIDED_BD_BIN`); the
root is passed to `bd -C`.

## Conventions

- `wiki/<id>.md` notes never set values, name Rust variables, or contain file
  paths. Values are owned by Rust code and discovered by scanning source files.
- Use `{{id}}` for value substitution in prose and `$id` only inside `sql`
  blocks. `![[x]]` is a justification edge and must stay acyclic.
- A decision note may have exactly one `decided!` call site. Closing an open
  decision is a human edit from `open!` to `decided!` followed by `wiki accept`.
- Admissible ranges live once in Rust `impl Admissible` blocks, not in notes,
  call sites, or proof harnesses.
- Blood call sites use `decided.decided(...)`, `decided.open(...)`, and
  `decided.derive(...)`; note existence is enforced at check time by
  `decided check`/source scan, not at compile time. The Blood scanner skips
  top-level `blood/` relative to the scan root, `*_tests.blood`, hidden
  directories, `target`, `worktrees`, `plans`, `vendor`, `node_modules`, `dist`,
  `out`, and symlinks.
- Other Blood projects consume the core package `decided` as a Git dependency
  and own a local `main` calling `decided.run_cli(std.os.args())`; fetched
  packages cannot provide `std.sys.Host`, so `decided-cli` is never a fetched
  dependency. See `docs/blood.md` for the consumer recipe and grants.
- Blood SQL uses the SQLite dialect and a limited `sources.sql` loader
  (`read_csv_auto`, `read_csv` with header/columns, `SELECT ... WHERE FALSE`
  empty views); DuckDB-only functions are unavailable. The Blood ledger is
  JSONL (`ledger.jsonl`), proof execution remains Rust `wiki prove`, admissible
  ranges are scanned in Blood but not yet enforced in `decided check`, and Beads
  sync is ported (`decided beads sync`).
- Blood Beads parity: `decided beads sync` uses the same six issue kinds,
  dedup keys, and metadata as Rust's `wiki beads sync` (`open-decision`,
  `failed-check`, `suspect-decision`, `ready-query`, `failed-proof`, and
  `artifact-provenance`). `artifact-provenance` items come from `STALE` or
  `UNRECORDED` artifact blocks (skipping `CURRENT`) and are attention only. Sync
  computes `decided.check` (appending ledger rows as usual), treats check
  failures as report data, and requires the external `bd` CLI on `PATH` or via
  `--bd`/`DECIDED_BD_BIN` (the root is passed to `bd -C`); `--dry-run` still
  lists existing Beads to plan but never creates, updates, reopens, adds
  dependencies, or closes them. The TUI shows a read-only Beads state from the
  current check report (`--bd`/`DECIDED_BD_BIN`): derived issues always appear,
  and existing Bead IDs/statuses plus planned actions appear when `bd list`
  succeeds. Reload refreshes Beads state, Accept only accepts the note and never
  syncs Beads, and there is no Beads sync action, dedicated view, or new
  navigation key.
- Blood paths resolve relative to `--root` (default `.`). The CLI defaults to
  `wiki`, `sources.sql`, the root scan tree, and
  `plans/decided-mvp/build/`; the TUI/UI default to `examples/blood/worked` by
  searching upward from the current directory for `examples/blood/worked/wiki`
  (else `wiki` + `sources.sql`) at load time, skip that resolution for explicit
  path options or `--root`, and switch to the standard root-relative layout when
  `--root` is given. In the TUI, `Up`/`k` and `Down`/`j` move the selection,
  `Home`/`End` jump to the first/last note, `PageUp`/`PageDown` move by 10
  notes, `r` reloads, `a` accepts the selected note, and `q`/`Esc` quit;
  Accept, reload, warnings, and errors show in a colored toast row and colored
  footer feedback (`.Ok` on accept, `.Danger` on errors, `.Warn` when no note
  is selected, `.Info` on reload).
- Only `wiki accept` (Rust) and `decided accept` (Blood) write acceptance locks;
  TUI/UI Accept is always an explicit user action and calls `decided.accept`.
- Artifact blocks use `artifact name=<name>` with required `command =
  <descriptive text>` (never executed) and optional comma-separated relative
  `sources`; directories recursively hash all regular files sorted, skipping
  hidden directories, `target`, `worktrees`, `plans`, `vendor`, `node_modules`,
  `dist`, `out`, and symlinks. Evidence/fact notes carry artifact blocks and
  prose on how the evidence informed a decision; decision notes rest on them
  with `![[evidence_note]]`, and artifact notes may have no `decided` site.
  Provenance includes the full note content hash plus source hashes; artifact
  blocks store no output bytes or output hashes.
- Artifact locks live in `artifact-locks.json` (default beside
  `acceptance-locks.json`) using schema `decided.artifact-locks.v1`, keyed
  `<note_id>:<artifact_name>`, with canonical input hash schema
  `decided.artifact-input-hash.v1` using the same length-delimited framing as
  locks/proofs. Provenance history is append-only: Rust DuckDB
  `decided_artifact_ledger`; Blood `artifact-ledger.jsonl` beside
  `ledger.jsonl` (default `plans/decided-mvp/build/artifact-ledger.jsonl`).
- Artifact freshness states are `CURRENT`, `STALE` (note/declaration/source
  changed or source missing/unreadable), and `UNRECORDED`. `wiki check` and
  `decided check` report per-note artifacts and summary counts without executing
  commands, and artifact freshness is attention only: it never changes
  `Status`, `StatusGraph`, `check_failures`, `release_rejected`, or exit codes.
  Graph nodes include additive `artifacts` metadata (`name`, `command`,
  `sources`, `line`); manifest entries are unchanged and artifacts add no new
  graph edge. Stale or unrecorded artifacts map to attention-only
  `artifact-provenance` Bead items.
- Add tests next to the affected crate (`crates/*/tests/`) or Blood package
  (`blood/packages/*/*_tests.blood`) and update fixtures when behavior
  intentionally changes.

## Guardrails

- Only `wiki accept` (Rust) and `decided accept` (Blood) write acceptance locks.
  Never hand-edit `acceptance-locks.json`, `proof-locks.json`, or ledger
  databases, including
  `examples/blood/worked/plans/decided-mvp/build/acceptance-locks.json` and
  `ledger.jsonl`, or anything under `examples/worked/plans/decided-mvp/build/`;
  regenerate them through the CLI/accept path.
- `wiki beads sync` and `decided beads sync` only reconcile Beads work items:
  they never write acceptance locks, edit notes or SQL, or accept decisions, and
  closing a Bead never accepts a decision. Never hand-edit Beads or lock/ledger
  files to hide attention items; resolve the underlying condition and let sync
  update the item.
- Only `wiki artifact record` (Rust) and `decided artifact record` (Blood) write
  artifact locks and artifact provenance history. Never hand-edit
  `artifact-locks.json`, `artifact-ledger.jsonl`, or the DuckDB
  `decided_artifact_ledger` table/rows, including under
  `examples/blood/worked/plans/decided-mvp/build/`; regenerate them through the
  record command.
- Never loosen a check, SQL query, proof block, artifact declaration, or
  `sources.sql` view to make a gate pass. Fix the underlying record, code,
  evidence, or harness.
- Proof block declarations, artifact `command`/`sources` declarations, and
  `sources.sql` are trusted inputs: changing them requires human review. Artifact
  commands are descriptive only and must never be executed automatically by
  checks or recording.
- Do not commit unless explicitly asked. Do not add comments unless asked.
