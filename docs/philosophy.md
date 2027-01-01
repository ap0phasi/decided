# Philosophy of Decided

Decided starts from a small observation: most software teams keep four
different kinds of statement in the same informal bucket called "the decision".
A safety property, a chosen parameter, an empirical belief, and an unanswered
question end up in comments, tickets, docs, or chat as if they were the same
sort of thing. They are not: they fail in different ways, are owned by different
people, and go stale for different reasons.

`SPEC.md` calls this out with four kinds of claim:

| Kind of claim | Example | Held by | When it breaks |
| --- | --- | --- | --- |
| Must always be true | The queue never exceeds capacity | Proof | Build fails |
| Someone chose it | Drop the oldest sample on overload | Note and acceptance | Needs review |
| Believed about the world | Noise stays low | SQL check over evidence | Check fails |
| Not chosen yet | Contact time | Open note with a ready query | Downstream is provisional |

That table is the central idea. Decided gives each row its own representation,
failure mode, and accountability without a large schema or new editing
environment. Verification, accountability, empirical belief, and open work are
separated because mixing them weakens all four. A passing test does not make a
parameter chosen; a rationale does not make a claim proved; an accepted note
does not make a belief true; and an unanswered question should not look like a
decision because someone assumed a value so the code would compile.

The target feel, again from `SPEC.md`, is "a plain wiki and ordinary Rust, with
very little schema". A tripped check says when to look again; a green one does
not say the decision is good. Decided is a record and an attention mechanism,
not a formal-methods cathedral or a project management suite.

## What the implementation gets right

### Judgment carried by the type at the call site

The Rust implementation puts judgment in the type system without hiding it. A
function that depends on a judgment takes `Decided<T>` or `Open<T>`, not a bare
`T`. The transparent carriers expose a public `value` field, so call sites
remain ordinary Rust, but the type records that the value is a decision or
assumption. `decided!("id", value)` and `open!("id", assume: value)` assert
that a matching `wiki/<id>.md` exists at compile time, and `derive!` records
data-flow edges from upstream bindings. `examples/worked/src/lib.rs` mirrors the
specification: `imu_pipeline` accepts `Decided<Hertz>` and `Decided<Overload>`,
while tank planning uses `open!("contact_time", assume: Minutes(30.0))` and
`derive!("tank_volume", ...)`. Blood keeps the same carriers and constructor
names (`decided.Decided<T>`, `decided.Open<T>`, `decided.decided(...)`,
`decided.open(...)`, `decided.derive(...)`) but not the compile-time assertion;
that trade-off is discussed below. In both, judgment stays attached to the code
that depends on it rather than living only in a document someone may skip
before changing a number.

### A flat wiki with mentions, justifications, and a generated graph

Notes are plain Markdown files in a flat `wiki/` directory; the filename stem is
the ID. Notes never set values, name variables, or contain file paths: values
are owned by code and discovered by scanning source files. Prose reads values
with `{{id}}`, SQL with `$id`, and an unknown ID fails validation, keeping the
note from becoming a stale second source of truth.

Links are deliberately two kinds: `[[x]]` is a mention; `![[x]]` means "this
note rests on `x`", a justification edge, and justification edges must be
acyclic. That distinction makes propagation meaningful: mentioning a related
decision does not make you suspect when it changes, while resting on it does.
The graph and manifest are generated from source scanning and wiki links, so
they cannot drift from the code. Revising `tank_layout` leaves it `UNACCEPTED`,
marks `baffle_factor` and derived `tank_volume` `SUSPECT`, and leaves unrelated
notes `OK`.

### Acceptance as a content-addressed human act

Acceptance is represented by a content-addressed lock in
`acceptance-locks.json` (`decided.acceptance-locks.v1`). The lock hashes the note
content, a canonical code value, and the sorted hashes of the notes it rests on
and is computed from. Dependency-aware hashing is the key design choice: changing
an upstream value or note changes its lock, which changes downstream
dependency hashes, so a derived decision cannot silently inherit a stale
justification. Acceptance metadata (`accepted_at`, `accepted_by`) is recorded
beside the lock; the lock itself is the content-addressed claim.

The only write paths are `wiki accept` in Rust and `decided accept` in Blood.
Status is deterministic: proof failure first, then provisional status (including
upstream provisional dependencies), then SQL check failure, then a missing or
changed own lock, then non-`OK` dependencies (`SUSPECT`), then stale dependency
hashes (`UNACCEPTED`), and finally `OK`. A changed dependency is `SUSPECT` only
while that dependency is non-`OK`; once healthy, the dependent returns as
`UNACCEPTED` until re-accepted. A proof failure marks its note `FAIL` even when
open, so a provisional assumption cannot mask a failed obligation.

This is a strong model of accountability. It does not just say someone approved
this; it says which content, with which value, against which justifications,
and reopens the question visibly on every later change.

### Append-only history, artifacts, and "when to look again"

SQL `check` blocks test empirical beliefs against evidence declared in
`sources.sql`. The semantics are intentionally blunt: any returned row fails,
and so does a query error or missing data. `ready` blocks invert the convention
for open decisions: rows mean there is input to decide with, zero rows mean
`WAITING`, and query errors report `ERROR`. A ready query gives an open decision
a concrete "when to look again" trigger instead of a vague future date. Draft
mode permits provisional decisions; release mode rejects them.

Every check appends results to a ledger. The Rust implementation writes to an
append-only DuckDB table; Blood appends JSONL. Rows record the run, note, check,
result, decision status, git commit, and a content-derived data snapshot over
`sources.sql` and the files it declares. Reruns append rather than update, so
the ledger is a history of observations, not a mutable status cache. Generated
`graph.json` and `manifest.json` provide a machine-readable view of the same
record. Beads, where used, is explicitly derived and disposable: a work queue
for attention, not the state of the decision. Both implementations reconcile the
same six issue kinds, including attention-only `artifact-provenance` items for
stale or unrecorded artifact blocks, and the Blood TUI shows that Beads state
read-only.

### Artifact provenance is not claim verification

Charts, reports, and other human-facing evidence are communication, not
verifiable gates. Treating a rendered chart as a check would invite brittle
image comparisons, nondeterministic plot output, and a false sense that a
picture has been verified. The implementation instead lets an evidence note
declare an `artifact name=` block with a descriptive `command` and optional
relative `sources`, explains in prose how the evidence informed a decision, and
links it into the justification graph with `![[evidence_note]]`. Recording logs
the code and input hashes (`artifact-locks.json`, schema
`decided.artifact-locks.v1`) plus an append-only history; checks never execute
the command, store no output bytes or output hashes, and report freshness as
attention only (`CURRENT`, `STALE`, `UNRECORDED`). Because artifact freshness
cannot change decision status or exit codes, a stale chart is a prompt to look,
not a gate that can be loosened. Beliefs that must be checked belong in an SQL
`check` over the underlying data, where rows and failure semantics remain
falsifiable and intact.

### Guardrails against quiet corruption

Several small rules carry a lot of weight. `wiki beads sync` and `decided beads
sync` create and reopen work items but never accept a decision or edit notes,
SQL, `sources.sql`, code, or locks; they report failures and never loosen queries
to make a gate pass. Closing a Bead never accepts a decision, and the Blood TUI
shows Beads attention read-only (derived issues, plus existing Bead IDs/statuses
and planned actions when `bd list` succeeds, degrading to derived issues plus an
unavailable message when `bd` is missing) with no sync action. Proof block
declarations and `sources.sql` are trusted
declarations whose changes require human review. The Rust SQL path validates
single read-only statements, runs DuckDB with locked configuration and limited
external access, and `wiki prove` is the only executor of proof commands. The
Blood SQL path uses in-memory SQLite and shares the single-statement and
forbidden-function rules, with limitations noted below. These are not decorative
policies; they are the difference between a check that reports reality and one
that has been negotiated into agreement with it.

### Agents propose; humans accept

The specification assigns agents a clear role: read notes, run checks, gather
evidence, and propose changes to notes, values, or queries. If checks pass and
no accepted decision changes, an agent may proceed and the edit is logged. A
person accepts by default; a note may permit agent acceptance only for
low-consequence, reversible decisions, and changing that permission, the lock
rules, or `sources.sql` requires human review. An agent finding a failing check
reports it and does not loosen the query. Before changing code at a `decided!`
site, it reads the note and what the note rests on.

The implementations only partly encode the policy. Explicit `accept` exists in
both languages, and the TUI/UI expose it only as an explicit user action. There
is no autonomous acceptance engine, signature capture, or verification that an
`accepted_by` value names a human. What is implemented is the important default:
nothing accepts automatically and the write path is narrow. `accepted_by` is
provenance metadata (`--accepted-by`, environment `USER`/`USERNAME`, fixed
UI/TUI names, or the project fallback), not authentication.

## Tensions, risks, and open questions

### Compile-time gates in Rust, check-time gates in Blood

The Rust proc macros fail the build when a note is missing: code that forgets
its rationale does not compile. Blood does not currently have user-defined
inline macros, so its call sites are pure functions (`decided.decided(...)`,
`decided.open(...)`, `decided.derive(...)`) and note existence is enforced by
`decided check`, the source scanner, and the TUI/UI paths. This is a check-time
gate rather than an edit-time compiler error. The types still carry judgment and
the CLI/interfaces refuse unknown IDs, but a Blood program can compile with a
missing note until `blood check` or `decided check` runs. That is a real
weakening of the Rust experience and should be described as such rather than
blurred.

### Cross-language drift

The monorepo has two parsers and two scanners: Rust uses `syn` and a Rust wiki
parser; Blood uses a lexical `.blood` scanner and a Blood wiki parser. They
share the note grammar, IDs, links, substitutions, SQL/proof fence headers,
artifact blocks, acceptance-lock JSON schema and hash framing, status
precedence, proof and artifact input-hash framing, and graph `artifacts`
metadata. Blood tests pin the SHA-256 of `"abc"` and an independently
computed acceptance-lock hash, which is the right instinct. But edge cases still
differ: Rust skips `tests/fixtures`, while Blood skips top-level `blood/`
relative to the scan root, `*_tests.blood`, and symlinks; Rust's
forbidden-keyword check starts after `WITH`, while Blood scans the whole
statement and does not yet reject DuckDB replacement scans such as
`FROM 'file.csv'`; Blood's proof directory hashing includes `.rs` and `.blood`,
while Rust hashes `.rs` files. Without conformance fixtures and golden vectors,
those details can drift into two products that both claim to implement
`SPEC.md`. `SPEC.md` should stay the contract; implementation details belong in
a shared conformance suite.

### SQL dialect fragmentation

Rust executes SQL with DuckDB; Blood executes SQL with SQLite through
`sql.sqlite` and `bsqlite`. The note syntax is shared, but the query language is
not. DuckDB-only functions such as `median` and `quantile_cont`, and DuckDB
`INTERVAL` arithmetic in the Rust worked example's wiki notes
(`examples/worked/wiki`), are unavailable to Blood. The Blood worked example
uses a SQLite-compatible subset (`SELECT 1 ... LIMIT 1`, `BETWEEN`, simple
aggregates), while the Rust worked example (`examples/worked/wiki`) remains
DuckDB. Blood supports a narrow `$as_of` rewrite (`::TIMESTAMP` and
`- INTERVAL N DAY`/`HOUR`/`MINUTE` become SQLite `datetime(?, ...)`), and its
`sources.sql` loader supports
`read_csv_auto`, `read_csv` with header/columns, and `SELECT ... WHERE FALSE`
empty views, but that is a loader subset, not DuckDB compatibility.

SQL checks are therefore not fully language-neutral today. The right response
is not to rewrite a check until both engines return no rows; that turns an
empirical check into a dialect exercise and violates the no-loosening rule. A
dialect strategy is needed: document the portable subset, keep examples honest,
and decide whether checks may declare a dialect or whether the system wants a
shared query layer. Until then, a check depending on DuckDB functions is a
Rust-binding check, not a shared contract.

### Ledger format fragmentation

The Rust ledger is an append-only DuckDB table (`decided_ledger`) plus proof
and artifact ledger tables; Blood uses append-only JSONL (`ledger.jsonl` and
`artifact-ledger.jsonl`). Logical row fields
align closely (run timestamp/ID, note ID, check ID, query kind, result status,
detail, decision status, git commit, data snapshot), and TUI/UI read JSONL. But
the schemas live in different technologies and are not described in one
portable document. A decision history should outlive the tool that wrote it;
the next step is an explicit shared row schema plus readers/exporters, rather
than letting one engine's table and another's line format become accidental
interfaces. Blood's append is also a read-modify-write of the whole file with no
cross-process lock, acceptable for a local MVP and risky under concurrency.

### Whole-note hashing and typo-driven re-acceptance

Rule 8 hashes the note content. That is simple and strict, and both
implementations follow it literally. Fixing a typo in prose therefore produces
a new lock and requires re-acceptance. The specification already lists this as
an open question; the dependency graph bounds the cost to the note and its
dependents but does not solve it. Splitting prose from committed normative
content would be a semantic contract change and should be argued explicitly,
not slipped in as a convenience.

### Acceptance identity is metadata, not a signature

`accepted_by` is recorded in the acceptance lock file, but it is an assertion,
not an authenticated signature. Blood resolves it from `--accepted-by`, then
`USER`, then `USERNAME`, then `"blood accept"`; the TUI/UI pass `"decided-tui"`
and `"decided-ui"`; the worked lock carries `"worked-example"`. Anyone with
write access can write any name, and the explicit Accept button is a deliberate
user action, not a cryptographic signature. The public-health/safety sign-off
language is a policy statement, not an implemented signing system; the
documentation and UI should not imply more assurance than exists.

### Freshness and scheduling are manual

Evidence changes when CSV files, databases, or proofs change. The ledger records
a data snapshot and proof input hashes, and `wiki check` reports proof freshness
(`PASS`, `FAIL`, `STALE`, `MISSING`) without executing proofs. Artifact
provenance is similar: `wiki check` recomputes note and source hashes and
reports `CURRENT`, `STALE`, or `UNRECORDED` read-only. But nothing runs in the
background. Beads sync is manual, the UI/TUI Reload is manual, and a stale
proof, changed data, or stale artifact is only noticed when someone runs a
check. That is a deliberate "when to look again" model rather than a daemon, but
it means the record can be arbitrarily out of date between runs. Scheduling
belongs to cron, CI, hooks, or the surrounding orchestration, not to an implicit
watcher inside Decided. Stale or unrecorded artifacts now surface as
attention-only `artifact-provenance` Bead items in both implementations and in
the TUI's read-only Beads state; keeping proposed artifact outputs visible in
the UI remains future work.

### Artifact provenance is a trusted log, not proof of production

Artifact records are honestly limited. They log *claimed* provenance: the
declared command text, the full note hash, and hashes of the declared source
files or directories (`decided.artifact-input-hash.v1`). They do not prove that
an output file was produced by that command, that the command is reproducible,
or that the command even ran. The evidence note's role in a decision lives in
prose and `![[...]]` justification links, not in machine-readable artifact
fields. Because freshness is attention only, a `STALE` or `UNRECORDED` artifact
can be ignored without failing `wiki check` or blocking release. Output bytes
and hashes are deliberately absent: charts and reports are often
nondeterministic or presentation-dependent, so hashing them would create false
precision and brittle gates. The value of the feature is a reviewable trail,
not automated verification; the documentation should keep that boundary
explicit.

### Proofs and admissible ranges are uneven across implementations

`wiki prove` remains the proof executor in Rust: it runs each proof block's
`command` with `sh -c`, writes `proof-locks.json`, and reports per-proof results.
Blood implements proof input hashing and freshness reads, including the shared
`decided.proof-locks.v1` schema and hash framing, but does not run commands.
That is a sensible first-port boundary and a clear portability gap: `sh`
commands are Rust-side by design, and a Blood proof runner would need its own
command/effect model and human-reviewed declarations.

Admissible ranges show a similar partial port. Rust extracts `impl Admissible`
bounds and `wiki check` rejects any decided or open value outside its unit's
range. Blood's scanner parses single-line declarations (`type Unit = base where
self >= min && self <= max`), writes them to manifest/graph `admissible_ranges`,
and rejects duplicates, but `decided check` does not yet enforce them against
manifest values. The declaration exists and is visible; the gate is a
follow-up. Blood's Beads port has closed the earlier gap: `decided beads sync`
shares the six issue kinds (including attention-only `artifact-provenance`
items for `STALE`/`UNRECORDED` artifacts), dedup keys, metadata, dry-run, and
no-acceptance rules with Rust, and the TUI exposes a read-only Beads state. Keep
proof execution and admissible enforcement as "not yet" rather than implying
parity.

### Performance and concurrency

The Rust implementation carries DuckDB, trading process/startup weight for real
query capability; Blood compiles to a native binary with in-process SQLite and
`std.crypto` SHA-256. The expensive parts are likely file scanning, SQL over
evidence, and proof hashing, not hash microbenchmarks. Parallel checks,
incremental scanning, and avoiding repeated reads matter more than shaving
bytes off SHA-256. Current Blood checks run serially and the ledger append
rewrites the file, both improvable later with `std.tasks` and atomic appends.
Remember too that `wiki check` and UI/TUI reloads append ledger rows, so
concurrent runs can interleave or race.

### Write-path discipline and trust

The write-path discipline is one of the cleanest parts of the design: only
`wiki accept` and `decided accept` write acceptance locks; only
`wiki artifact record` and `decided artifact record` write artifact locks and
the artifact ledger; the TUI/UI call the core `decided.accept` path rather than
editing lock JSON; `wiki check` never executes proof commands or artifact
commands; proof and artifact declarations and `sources.sql` are trusted inputs
requiring human review. Two nuances remain: `save_lock_file`,
`save_proof_lock_file`, and `save_artifact_lock_file` are public library
functions, so the discipline rests on API layering and convention; and no
technical check confirms a human reviewed a proof block, artifact block, or
`sources.sql` change—that rule lives in `AGENTS.md`, code review, and operator
good faith. Better to state that plainly than to imply a cryptographic
guardrail.

## Blood-language opportunities

The Blood port is not just a translation exercise. It uses the language's
capabilities to make the same philosophy cheaper to test and deploy:

- **Effects and capabilities.** Functions declare what they need, such as
  `needs { std.sys.Fs }` and `needs { sql.Db }`, and callers `provide` handlers
  such as `sql.sqlite.Memory`, `std.sys.Host`, or a fixed clock. Tests already
  use `provide { std.sys.Clock.Fixed, sql.sqlite.Memory }` and temporary
  directories, which makes the SQL and check logic testable without touching
  the worked example's locks or ledger. `std.sys.MemFs` is a natural future
  substitution point for fully in-memory filesystem tests, though the current
  tests mostly use temp directories.
- **A native single binary.** `std.crypto.sha256`, `std.json`, and `bsqlite`
  cover hashing, lock/ledger/artifact serialization, and SQL with no web stack
  and no server process. The CLI can be built as a standalone executable.
- **First-party interfaces.** The `tui` package gives a zero-C terminal UI with
  a headless `TestApp<Msg>` for tests; the `ui` package gives a native GPU
  desktop window with `ui.Window.headless` tests. Both call the same core
  `check` and `accept` functions, so the management interfaces are thin and
  self-contained rather than a separate application stack.
- **Refinement types as an admissible-range vehicle.** Blood's
  `type X = ... where ...` declarations are a natural single source for unit
  bounds; the scanner already extracts one-line forms like
  `pub type Percent = f64 where self >= 0.0 && self <= 100.0`. Enforcing those
  ranges in `decided check` is the obvious next step.
- **Future compiler and task features.** `std.tasks` can parallelize checks;
  incremental compilation and compile-time machinery may eventually close some
  of the gap with Rust's macros, and `@derive`/`std.meta` could remove
  boilerplate. The honest caveat is that file-system access at compile time is
  not currently used by the Blood implementation, so the edit-time note gate is
  not something this port provides today.

## Review verdict and priorities

The philosophy is strong and coherent, and both implementations are credible
MVPs of it. Decided gets the hard conceptual separation right: verification,
chosen judgment, empirical belief, and open work are distinct objects with
distinct failure modes. The Rust implementation is the more complete reference,
especially for compile-time note checks, DuckDB SQL, admissible-range
enforcement, and proof execution. The Blood implementation proves that
the core model fits in a single native binary and adds self-contained TUI and
UI layers without a web stack, including Blood Beads parity and a read-only TUI
Beads state. The monorepo now has two implementations, which
is a strength for validating language-neutrality and a risk for divergence.

The highest-value next steps are:

1. **Cross-language conformance fixtures and golden vectors.** Pin wiki parsing,
   source scanning, lock framing, status precedence, proof input hashes, data
   snapshots, and artifact JSON against shared fixtures. Treat `SPEC.md` as the
   contract and make every implementation difference explicit.
2. **A SQL dialect strategy.** Define the portable subset, document DuckDB-only
   features, and keep per-binding examples honest. Do not make checks pass by
   rewriting them to a weaker dialect.
3. **A portable ledger schema.** Specify one logical ledger row schema and
   provide shared readers/exporters over the DuckDB table and JSONL. Improve
   atomic append and concurrency behavior in Blood.
4. **Blood guard hardening and parity follow-ups.** Enforce admissible ranges in
   `decided check`, decide how to report `git_commit` (currently `"unknown"` in
   Blood), close parser/scanner validation gaps, and keep the proof-execution
   boundary and Beads `bd` prerequisite explicitly documented.
5. **Performance work.** Parallelize checks with `std.tasks`, add incremental
   scanning, and avoid whole-file ledger rewrites, guided by real scan/query
   workloads rather than hash micro-optimization.
6. **Interface polish and remaining attention gaps.** The Blood Beads port is
   complete (six issue kinds including attention-only `artifact-provenance`
   items, read-only TUI Beads state, and `--bd`), so the remaining interface
   work is polish rather than a port decision. Signatures and stronger
   acceptance identity remain a deliberate future question, not a silent
   assumption. Displaying proposed artifact outputs in the UI is future work,
   not part of the current attention-only contract.
