# AGENTS.md

Guidance for coding agents working in this repository.

## Project

`decided` keeps subjective engineering choices attached to the code they
affect: Rust call sites carry `Decided<T>` / `Open<T>` values, a flat `wiki/`
directory records decisions and facts, DuckDB `sql check` blocks test beliefs
against evidence, and proof blocks attach proof obligations. The repository is
a monorepo with two implementations of `SPEC.md`: Rust under `crates/` and
Blood under `blood/` (pure-function call sites, SQLite SQL, JSONL ledger,
self-contained TUI/UI). `SPEC.md` is the authoritative product specification;
`README.md` documents the implementations and commands, and `docs/blood.md`
documents the Blood binding and its differences.

## Layout

- `crates/decided/` — core library: value types, wiki parser, graph validation,
  DuckDB executor, acceptance locks, status computation, ledgers, proofs,
  source scanner, graph/manifest artifacts, Beads runner.
- `crates/decided-macros/` — `decided!`, `open!`, `derive!` proc macros.
- `crates/decided-cli/` — `wiki` binary.
- `blood/packages/decided/` — Blood core library: values, wiki parser, graph
  validation, scanner, locks, status, proof freshness, SQLite SQL, JSONL
  ledger, check/accept, artifacts.
- `blood/packages/decided-cli/` — Blood `decided` CLI (`check`, `accept`,
  `manifest`, `graph`).
- `blood/packages/decided-tui/` — Blood terminal UI built on `tui`.
- `blood/packages/decided-ui/` — Blood native desktop UI built on `ui`.
- `wiki/` — worked example notes; `examples/worked/` — matching Rust call sites.
- `examples/blood/worked/` — Blood worked example with its own wiki, SQLite
  `sources.sql`, evidence, and generated artifacts.
- `workspace.blood`, `package.lock` — Blood workspace and pinned dependencies.
- `examples/microgrid/` — self-contained nested example with its own `wiki/`,
  `sources.sql`, evidence, locks, proofs, and drill script.
- `docs/philosophy.md`, `docs/blood.md` — design review and Blood port guide.
- `tests/fixtures/` — end-to-end fixtures.

## Commands

Run from the repository root unless noted.

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --offline -- -D warnings
cargo test --workspace --offline
cargo run -p decided-cli -- wiki check --draft
cargo run -p decided-cli -- wiki check --release
cargo run -p decided-cli -- wiki prove
cargo run -p decided-cli -- wiki beads sync --dry-run
```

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
blood run decided_cli.main -- manifest --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- graph --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_tui.main -- --help
blood build decided_ui.main -o decided-ui.exe
```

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
- Blood SQL uses the SQLite dialect and a limited `sources.sql` loader
  (`read_csv_auto`, `read_csv` with header/columns, `SELECT ... WHERE FALSE`
  empty views); DuckDB-only functions are unavailable. The Blood ledger is
  JSONL (`ledger.jsonl`), proof execution remains Rust `wiki prove`, admissible
  ranges are scanned in Blood but not yet enforced in `decided check`, and Beads
  is not ported.
- Blood paths resolve relative to `--root` (default `.`). The CLI defaults to
  `wiki`, `sources.sql`, the root scan tree, and
  `plans/decided-mvp/build/`; the TUI/UI default to `examples/blood/worked` and
  switch to the standard root-relative layout when `--root` is given.
- Only `wiki accept` (Rust) and `decided accept` (Blood) write acceptance locks;
  TUI/UI Accept is always an explicit user action and calls `decided.accept`.
- Add tests next to the affected crate (`crates/*/tests/`) or Blood package
  (`blood/packages/*/*_tests.blood`) and update fixtures when behavior
  intentionally changes.

## Guardrails

- Only `wiki accept` (Rust) and `decided accept` (Blood) write acceptance locks.
  Never hand-edit `acceptance-locks.json`, `proof-locks.json`, or ledger
  databases, including
  `examples/blood/worked/plans/decided-mvp/build/acceptance-locks.json` and
  `ledger.jsonl`; regenerate them through the CLI/accept path.
- Never loosen a check, SQL query, proof block, or `sources.sql` view to make a
  gate pass. Fix the underlying record, code, evidence, or harness.
- Proof block declarations and `sources.sql` are trusted declarations: changing
  them requires human review.
- Do not commit unless explicitly asked. Do not add comments unless asked.
