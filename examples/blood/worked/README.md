# Worked example (Blood)

A Blood port of the Rust worked example (`examples/worked/src/lib.rs`). It uses
the `decided` core package and the same wiki notes that drive the Rust example.

## Layout

- `main.blood` — `decided.decided`, `decided.open`, and `decided.derive` call
  sites in `demo()` (plus a short `main()` summary).
- `main_tests.blood` — assertions for the worked values (tank volume `360.0`,
  cutoff `40.0`, overload `DropOldest`, contact time `30.0`, and so on).
- `wiki/` — one Markdown note per note ID:
  - `imu_sample_rate` — fact note with `sql check=rate-holds`.
  - `imu_cutoff` — `{{imu_cutoff}}`, rests on `imu_sample_rate`, mentions
    `overload_drop_oldest`, with `sql check=below-nyquist` and
    `sql check=noise-tolerable`.
  - `overload_drop_oldest`, `peak_flow`, `tank_layout`, `baffle_factor`
    (rests on `tank_layout`), and `tank_volume` — prose notes.
  - `contact_time` — open decision with `sql ready=pilot-results`; the empty
    `pilot_runs` view keeps it `WAITING`; it rests on
    `![[evidence_pilot_chart]]`.
  - `evidence_pilot_chart` — evidence note with an `artifact name=pilot-chart`
    block declaring `command = python analysis/pilot_chart.py --out
    evidence/pilot_chart.png` and `sources = analysis/pilot_chart.py,
    evidence/imu.csv`, plus prose explaining how the pilot chart informed the
    contact-time decision.
- `analysis/pilot_chart.py` — descriptive chart script referenced by the
  artifact declaration; checks and recording never execute it.
- `sources.sql` — SQLite views over `evidence/imu.csv` and the empty
  `pilot_runs` table.
- `evidence/imu.csv` — deterministic IMU sample rows used by the checks.

`tank_volume` is derived from `peak_flow`, `contact_time`, and `baffle_factor`;
the Blood scanner recovers those upstream IDs from the `let` bindings used in
the `decided.derive` expression.

## Running from the repository root

```sh
blood run worked.main
blood run decided_cli.main -- check --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- accept <note-id> --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- artifact record evidence_pilot_chart --root examples/blood/worked --wiki-dir wiki
blood run decided_cli.main -- check --release --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- manifest --root examples/blood/worked --wiki-dir wiki --sources sources.sql
blood run decided_cli.main -- graph --root examples/blood/worked --wiki-dir wiki --sources sources.sql
# Optional Beads preview; requires bd on PATH or --bd/DECIDED_BD_BIN:
blood run decided_cli.main -- beads sync --dry-run --root examples/blood/worked --wiki-dir wiki --sources sources.sql
```

Before acceptance, a draft check shows the notes as `UNACCEPTED`,
`contact_time` and `tank_volume` as `PROVISIONAL`, all SQL checks as `PASS`,
the ready query as `WAITING`, and artifact `pilot-chart` as `CURRENT` (after
recording; `UNRECORDED` before the record command).

Accept the notes in dependency order (or re-run checks until the expected
statuses appear):

```sh
for id in imu_sample_rate imu_cutoff overload_drop_oldest peak_flow tank_layout baffle_factor evidence_pilot_chart contact_time tank_volume; do
  blood run decided_cli.main -- accept "$id" --root examples/blood/worked --wiki-dir wiki --sources sources.sql
done
```

After acceptance:

- `imu_sample_rate`, `imu_cutoff`, `overload_drop_oldest`, `peak_flow`,
  `tank_layout`, `baffle_factor`, and `evidence_pilot_chart` are `OK`.
- `contact_time` is `PROVISIONAL` (open `decided.open` site and waiting ready
  query).
- `tank_volume` is `PROVISIONAL` because its upstream `contact_time` is
  provisional.
- Artifact `pilot-chart` is `CURRENT`; artifact freshness is attention only and
  does not change statuses or exit codes.

Draft check exits 0. Release check exits 1 and reports
`release rejected provisional decisions: contact_time, tank_volume`.

The optional Beads preview requires the external `bd` CLI on `PATH` or via
`--bd`/`DECIDED_BD_BIN`; `--dry-run` still lists existing Beads to plan but
never mutates them. With the recorded artifact, `contact_time` derives an
`open-decision` work item, and `pilot-chart` is `CURRENT`, so it produces no
`artifact-provenance` item (an unrecorded or stale artifact would add an
attention-only one). Tests cover the mapping and read-only TUI state with
in-memory fixtures and a nonexistent `bd` path, not a real Beads run.

## Generated artifacts

`check`, `accept`, and `artifact record` write under `plans/decided-mvp/build/`:

- `acceptance-locks.json` — written only by `decided accept`.
- `ledger.jsonl` — append-only query ledger written by `decided check`.
- `artifact-locks.json` (`decided.artifact-locks.v1`) — written only by
  `decided artifact record`.
- `artifact-ledger.jsonl` — append-only artifact provenance ledger written only
  by `decided artifact record`.
- `manifest.json` and `graph.json` — written by `manifest` and `graph`; graph
  nodes include additive `artifacts` metadata (`name`, `command`, `sources`,
  `line`), while manifest entries are unchanged.

Do not hand-edit the lock or ledger files; regenerate them through the
CLI/accept/record path.
