# Decided values with checkable wiki notes

*Draft, 28 December 2026. Rust and Blood implementations live in this monorepo (`crates/` and `blood/`), with worked examples under `examples/worked/`, `examples/blood/worked/`, and `examples/microgrid/`.*

## The idea

One system for building engineering software in which formal verification, Rust, and decision and requirements tracking are parts of the same build, not three tools that drift apart. Code can be vibe coded, including by a swarm of agents, because what must be true is proved, what was chosen is recorded, and people stay accountable for the choices.

| Kind of claim | Example | Held by | When it breaks |
| --- | --- | --- | --- |
| Must always be true | The queue never exceeds capacity | Proof | Build fails |
| Someone chose it | Drop the oldest sample on overload | Note and acceptance | Needs review |
| Believed about the world | Noise stays low | SQL check over evidence | Check fails |
| Not chosen yet | Contact time | Open note with a ready query | Downstream is provisional |

The feel to aim for: a plain wiki and ordinary Rust, with very little schema. A tripped check says when to look again. A green one does not say the decision is good.

## Implementations

This specification is language-neutral. The monorepo contains two
implementations of it: Rust under `crates/` and Blood under `blood/`, with
self-contained worked examples under `examples/worked/` (Rust),
`examples/blood/worked/` (Blood), and `examples/microgrid/`.
Binding-specific differences are documented in [`docs/blood.md`](docs/blood.md):
Blood call sites are pure functions (`decided.decided`, `decided.open`,
`decided.derive`) checked by `decided check` rather than inline macros, SQL uses
the SQLite dialect, the ledger is JSONL, and self-contained TUI/UI packages are
included. Artifact provenance (`artifact name=` blocks, `artifact-locks.json`,
and an append-only artifact ledger) is shared, with implementation-specific
ledger storage. The rules and status definitions in this document remain the
shared contract.

## Goal

Subjective engineering choices stay attached to the code they affect, with prose, evidence and optional SQL that says when to look again. Humans and agents read the same files.

## Code

A function that depends on a judgment takes `Decided<T>`, not `T`. The `decided!` macro fails the build if the note is missing. `LowPass` and `Queue` stand in for verified components.

```rust
fn imu_pipeline(cutoff: Decided<Hertz>, overload: Decided<Overload>) -> Pipeline {
    Pipeline {
        filter: LowPass::new(cutoff.value),
        queue: Queue::<1024>::new(overload.value),
    }
}

imu_pipeline(
    decided!("imu_cutoff", Hertz(40.0)),
    decided!("overload_drop_oldest", Overload::DropOldest),
);
```

## Verification

Verified components state what they require of their inputs, and the proof obligation carries the admissible range. A call site does not restate it. What is proved for every admissible value holds whatever an open decision turns out to be. Limits that come from data stay as SQL checks.

## Wiki

### `wiki/imu_sample_rate.md`

The IMU samples at 1 kHz. See [the datasheet](evidence/imu.pdf).

```sql check=rate-holds
SELECT median(dt_us) FROM imu
WHERE ts > $as_of::TIMESTAMP - INTERVAL 7 DAY
HAVING count(*) = 0 OR median(dt_us) NOT BETWEEN 990 AND 1010
```

### `wiki/imu_cutoff.md`

I'd rather accept some noise than add lag, so {{imu_cutoff}}.
Rests on ![[imu_sample_rate]]. Related: [[overload_drop_oldest]].

```sql check=below-nyquist
SELECT $imu_cutoff AS cutoff WHERE $imu_cutoff >= 500
```

```sql check=noise-tolerable
SELECT quantile_cont(noise_rms, 0.99) AS p99 FROM imu
WHERE ts > $as_of::TIMESTAMP - INTERVAL 30 DAY
HAVING count(*) = 0 OR p99 >= 0.05
```

### `wiki/overload_drop_oldest.md`

A fresh sample is worth more to the controller than a complete history.

## Rules

1. One note per decision or fact. The filename is its ID, written with underscores so it works as a SQL parameter.
2. `[[x]]` is a mention. `![[x]]` means this note rests on `x`. No cycles.
3. A note has zero or more named `sql check` blocks. Each is one read-only `SELECT`. Any returned row is a failure, and so is missing data.
4. Checks see only the views in `sources.sql`, plus `$as_of` and values from code.
5. The wiki reads code values by ID (`{{id}}` in prose, `$id` in SQL). It never names variables or file paths, and never sets values. An unknown ID fails the build.
6. If changing something should reopen another decision, it is a decided value, not just prose.
7. A decision note has exactly one `decided!` site.
8. Acceptance locks a hash of the note, its value and the hashes of what it rests on.
9. Artifacts are provenance, not claims. An artifact block records how evidence was produced and never gates a decision, changes status, or affects exit codes.

## Status

| Status | Meaning |
| --- | --- |
| OK | Lock matches and all checks return no rows |
| FAIL | A check returned rows or could not run |
| SUSPECT | Something it rests on or is computed from is not OK |
| UNACCEPTED | Note, value or dependency changed since acceptance |

`wiki check` prepares and runs every query, verifies links and the lock, and appends results with commit and data snapshot to a ledger table. The compiler only checks that the note exists.

## Artifacts

Artifacts record provenance for human-facing evidence such as charts, reports,
and generated images. They are not verifiable claims.

An evidence or fact note carries one or more `artifact name=<name>` blocks and
prose explaining how the evidence informed a decision. Decision notes rest on
that evidence note with `![[evidence_note]]`. An evidence note may have no
`decided` call site.

````markdown
```artifact name=pilot-chart
command = python analysis/pilot_chart.py --out evidence/pilot_chart.png
sources = analysis/pilot_chart.py, evidence/imu.csv
```
````

`command` is required and descriptive only; it is never executed. `sources` is
optional and lists comma-separated relative paths (files or directories).
Directories recursively hash all regular files beneath them in sorted order,
skipping hidden directories, `target`, `worktrees`, `plans`, `vendor`,
`node_modules`, `dist`, `out`, and symlinks. The note's full content hash is
part of the provenance. Artifact blocks record no output fields, output bytes,
or output hashes, and nothing verifies the generated output.

The latest provenance records live in `artifact-locks.json` (by default beside
`acceptance-locks.json`) using schema `decided.artifact-locks.v1`, keyed by
`<note_id>:<artifact_name>`. Each record stores `note_id`, `artifact_name`,
`command`, `sources`, `note_hash`, `source_hashes`, `input_hash`,
`recorded_at`, `recorded_by`, and `git_commit`. The canonical input hash schema
`decided.artifact-input-hash.v1` uses the same length-delimited framing as
locks and proofs and covers the schema, `note_id`, `artifact_name`, `command`,
sorted source declarations, `note_hash`, and sorted `(file_path, file_digest)`
pairs.

Provenance history is append-only. The Rust implementation appends to the
DuckDB table `decided_artifact_ledger` in the configured ledger database; Blood
appends to `artifact-ledger.jsonl` beside `ledger.jsonl` (default
`plans/decided-mvp/build/artifact-ledger.jsonl`).

Recording is explicit only: `wiki artifact record <note-id> [--name <name>]`
(Rust) or `decided artifact record <note-id> [--name <name>]` (Blood).
`--name` selects one block; the default records every artifact block on the
note. Recording hashes the current note and sources, updates
`artifact-locks.json`, and appends ledger rows. It never executes the declared
command and never writes acceptance locks.

Freshness is one of `CURRENT` (recorded inputs and note still match), `STALE`
(the note, declaration, or a source changed, or a source is missing or
unreadable), or `UNRECORDED` (never recorded). `wiki check` and `decided check`
report per-note artifacts and summary counts (`artifacts`,
`artifacts_current`, `artifacts_stale`, `artifacts_unrecorded`) in human and
JSON output without executing commands. Artifact freshness is attention only:
it never changes decision `Status`, `StatusGraph`, `check_failures`,
`release_rejected`, or exit codes, and `--release` behavior is unchanged. If a
belief must be checked, use an SQL check over the underlying data.
Generated `graph.json` nodes include additive artifact metadata (`name`,
`command`, `sources`, `line`); manifest entries are unchanged, and artifacts add
no graph edge beyond existing `![[...]]` justification edges.

## Graph

The graph is generated, never drawn by hand. Data-flow edges come from code and justification edges come from `![[ ]]`.

```rust
let flow   = decided!("peak_flow", LitresPerSec(100.0));
let time   = decided!("contact_time", Minutes(30.0));
let baffle = decided!("baffle_factor", 0.5);   // rests on ![[tank_layout]]

let tank = derive!("tank_volume", |flow, time, baffle|
    contact_volume(flow, time, baffle));        // 360 m³
```

If the site survey behind `tank_layout` is revised:

```text
tank_layout      UNACCEPTED  evidence changed
baffle_factor    SUSPECT     rests on tank_layout
tank_volume      SUSPECT     computed from baffle_factor
contact_time     OK
peak_flow        OK
```

The build also emits a manifest of ID, value, unit and code site, which notes and checks read from. Values that reach drawings or spreadsheets are exported from code, not copied by hand.

## Open decisions and planning

Work continues downstream of a decision that has not been made. The assumed value must meet the same proof obligations.

```rust
let time = open!("contact_time", assume: Minutes(30.0));
```

Not decided. Needs inactivation results from the pilot study, expected 2027-03-15.

```sql ready=pilot-results
SELECT contact_min, min(log_inactivation) AS worst_case
FROM pilot_runs
GROUP BY contact_min
```

A ready query returns rows when there is something to decide with, the reverse of a check. No rows before the expected date means waiting, and no rows after it means late.

- Anything computed from an open value is PROVISIONAL. Draft builds allow this and release builds do not.
- Closing a decision changes `open!` to `decided!` and accepts the note.
- The work queue comes from the graph. A schedule or Gantt chart is a generated view over expected dates, and durations where they matter.

## Agents

- Agents may read notes, run checks, gather evidence and propose changes to notes, values or queries.
- If checks pass and no accepted decision changes, an agent proceeds without asking. The edit is logged.
- A person accepts by default. A note may let agents accept it if the decision is low-consequence and reversible. Changing that permission, the lock rules or `sources.sql` needs human review.
- Decisions affecting public health or safety are signed by a qualified engineer before anything is built.
- An agent that finds a failing check reports it. It does not loosen the query to make it pass.
- Before changing code at a `decided!` site, an agent reads the note and what it rests on.
- DuckDB runs with the database read-only, external access limited to the declared sources, resource limits set and configuration locked.

## Gas City and Beads

The wiki and code are the record of what was decided and why. Beads holds the work that follows from them, so the decision graph is not copied into it.

- An open decision gets one bead carrying its note ID. A human gate holds acceptance.
- A failed check, a new SUSPECT or a ready query returning rows creates or updates a bead. A small runner does this and avoids duplicates.
- A stale or unrecorded artifact (`STALE`/`UNRECORDED`) creates or updates a bead. Artifact provenance is attention only: it never changes decision status or acceptance.
- Blocking dependencies are for work that truly cannot start, such as a release. Provisional work stays unblocked.
- Closing a bead does not accept a decision. Only the lock does.

## Open questions

- Will people keep `![[ ]]` strict enough that SUSPECT stays meaningful?
- How are unrecorded decisions in wiring and fallback behavior found?
- Does hashing whole notes cause too much re-acceptance over typo fixes?
- Which verifier: Verus or Kani on the Rust itself, Lean against a translation of it, or something like Rattle?
- Build the graph and sign-off ourselves, or reuse throughline or Doorstop?
- Which version control layer records how a change came about (git, or something like Zed's DeltaDB)?
