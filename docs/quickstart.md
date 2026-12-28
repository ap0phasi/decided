# Quickstart: attach decisions to a real Rust program

This walkthrough takes a small, working temperature alarm that has three
subjective tuning constants hidden in its code, and records those decisions,
checks one of them against evidence, accepts them, and watches a bad reading
and a changed value flow through the status graph.

It takes about ten minutes on a machine that has the Rust toolchain and git.
Commands run from the new project's root.

## 0. The program before Decided

```bash
cargo new sensor-alarm
cd sensor-alarm
```

Replace `src/main.rs` with a small monitor that reads one temperature in °C per
line on stdin, prints a moving average, and latches an alarm after three
consecutive smoothed readings above the threshold:

```rust
use std::io::{self, BufRead};

const SMOOTHING_WINDOW: usize = 5;
const ALARM_THRESHOLD_C: f64 = 75.0;
const CONSECUTIVE_SAMPLES: usize = 3;

struct Monitor {
    window: Vec<f64>,
    over_count: usize,
    alarm: bool,
    smoothed: f64,
}

impl Monitor {
    fn new() -> Self {
        Self {
            window: Vec::new(),
            over_count: 0,
            alarm: false,
            smoothed: 0.0,
        }
    }

    fn push(&mut self, temp_c: f64) -> bool {
        self.window.push(temp_c);
        if self.window.len() > SMOOTHING_WINDOW {
            self.window.remove(0);
        }
        self.smoothed = self.window.iter().sum::<f64>() / self.window.len() as f64;
        if self.smoothed > ALARM_THRESHOLD_C {
            self.over_count += 1;
        } else {
            self.over_count = 0;
            self.alarm = false;
        }
        if self.over_count >= CONSECUTIVE_SAMPLES {
            self.alarm = true;
        }
        self.alarm
    }
}

fn main() {
    let mut monitor = Monitor::new();
    for (n, line) in io::stdin().lock().lines().enumerate() {
        let line = line.expect("stdin");
        let temp: f64 = line.trim().parse().expect("temperature in Celsius");
        let alarm = monitor.push(temp);
        println!(
            "sample={} temp={:.1} smoothed={:.1} alarm={}",
            n + 1,
            temp,
            monitor.smoothed,
            alarm
        );
    }
}
```

Run it:

```bash
cargo run --quiet <<'EOF'
20.0
21.0
22.0
70.0
76.0
77.0
78.0
79.0
80.0
81.0
82.0
EOF
```

The last two lines print `alarm=true`. The output is sensible, but the three
constants are untracked judgment calls: nothing records why five samples, why
75 °C, or why three consecutive alarms, and nothing notices if a new reading
makes 75 °C unsafe.

## 1. Add the crate and the `wiki` command

This walkthrough assumes this repository is cloned as a sibling directory named
`../decider`. Add it to `Cargo.toml`:

```toml
[dependencies]
decided = { path = "../decider/crates/decided" }
```

The `wiki` binary lives in `crates/decided-cli` in this repository. Because it
loads DuckDB as a shared library, the simplest setup while working from a clone
is a shell alias that runs it through Cargo (Cargo points the process at the
built library automatically):

```bash
cargo build --manifest-path ../decider/Cargo.toml -p decided-cli
alias wiki='cargo run --quiet --manifest-path ../decider/Cargo.toml -p decided-cli --'
wiki --help
```

Put that alias in your shell profile if you want it permanently. If you build a
standalone `wiki` binary another way, make sure `libduckdb.so` from the Cargo
build output is on `LD_LIBRARY_PATH`.

## 2. Write the notes, evidence, and source view

Create `wiki/`, `evidence/`, and `sources.sql`:

```bash
mkdir -p wiki evidence
```

`wiki/sensor_spec.md` — a fact the alarm threshold rests on:

```markdown
# Sensor specification

The probe is rated for operation up to 85 °C. The alarm threshold must stay
below that limit; see [[alarm_threshold_c]].
```

`wiki/smoothing_window.md` — a judgment call:

```markdown
# Smoothing window

Average the last {{smoothing_window}} samples so a single noisy reading neither
triggers nor hides an alarm. A longer window is calmer but adds lag; five
samples feels like the right trade-off.
```

`wiki/alarm_threshold_c.md` — a judgment call with two SQL checks:

````markdown
# Alarm threshold

Raise the alarm above {{alarm_threshold_c}} °C. This sits above the hottest
normal reading in `evidence/temps.csv` and below the sensor's 85 °C limit
(see ![[sensor_spec]]).

```sql check=above-normal-range
SELECT quantile_cont(temp_c, 0.999) AS p999, $alarm_threshold_c AS threshold
FROM temperature_history
HAVING count(*) = 0 OR p999 >= threshold
```

```sql check=below-sensor-limit
SELECT $alarm_threshold_c AS threshold WHERE $alarm_threshold_c >= 85
```
````

`wiki/alarm_consecutive_samples.md` — a judgment call that rests on the two
above:

```markdown
# Alarm debounce

Latch the alarm only after {{alarm_consecutive_samples}} consecutive smoothed
readings above the threshold, so one hot spike does not page anyone. This
rests on ![[smoothing_window]] and ![[alarm_threshold_c]] — debouncing an
already-smoothed reading is why three samples is enough.
```

`evidence/temps.csv` — a month of normal readings (the last one is the hottest):

```csv
ts,temp_c
2026-11-01T00:00:00Z,21.0
2026-11-01T01:00:00Z,22.5
2026-11-01T02:00:00Z,24.0
2026-11-01T03:00:00Z,26.5
2026-11-01T04:00:00Z,38.0
2026-11-01T05:00:00Z,45.5
2026-11-01T06:00:00Z,52.0
2026-11-01T07:00:00Z,58.0
2026-11-01T08:00:00Z,62.5
2026-11-01T09:00:00Z,66.5
```

`sources.sql` — the only views SQL checks can read:

```sql
CREATE VIEW temperature_history AS
SELECT * FROM read_csv_auto('evidence/temps.csv');
```

The note filename is its ID. `{{id}}` in prose reads a value from code,
`$id` in SQL is the parameter form of the same value, `[[x]]` is a mention, and
`![[x]]` means "this note rests on x". A SQL check is one read-only `SELECT`;
any returned row is a failure, and so is missing or empty data (that is why the
first check returns a row when `count(*) = 0`). No value is written in the
notes — code stays the single owner of values.

## 3. Wire the code to the notes

Update `src/main.rs` so the three constants become `Decided<T>` values:

```rust
use std::io::{self, BufRead};

use decided::{decided, Decided};

#[derive(Clone, Copy, Debug, PartialEq)]
struct Celsius(f64);

struct Monitor {
    window: Vec<f64>,
    smoothing_window: usize,
    alarm_threshold_c: f64,
    consecutive_samples: usize,
    over_count: usize,
    alarm: bool,
    smoothed: f64,
}

impl Monitor {
    fn new(
        smoothing_window: Decided<usize>,
        alarm_threshold_c: Decided<Celsius>,
        consecutive_samples: Decided<usize>,
    ) -> Self {
        Self {
            window: Vec::new(),
            smoothing_window: smoothing_window.value,
            alarm_threshold_c: alarm_threshold_c.value.0,
            consecutive_samples: consecutive_samples.value,
            over_count: 0,
            alarm: false,
            smoothed: 0.0,
        }
    }

    fn push(&mut self, temp_c: f64) -> bool {
        self.window.push(temp_c);
        if self.window.len() > self.smoothing_window {
            self.window.remove(0);
        }
        self.smoothed = self.window.iter().sum::<f64>() / self.window.len() as f64;
        if self.smoothed > self.alarm_threshold_c {
            self.over_count += 1;
        } else {
            self.over_count = 0;
            self.alarm = false;
        }
        if self.over_count >= self.consecutive_samples {
            self.alarm = true;
        }
        self.alarm
    }
}

fn main() {
    let smoothing_window: Decided<usize> = decided!("smoothing_window", 5);
    let alarm_threshold_c: Decided<Celsius> = decided!("alarm_threshold_c", Celsius(75.0));
    let consecutive_samples: Decided<usize> =
        decided!("alarm_consecutive_samples", 3);
    let mut monitor = Monitor::new(
        smoothing_window,
        alarm_threshold_c,
        consecutive_samples,
    );

    for (n, line) in io::stdin().lock().lines().enumerate() {
        let line = line.expect("stdin");
        let temp: f64 = line.trim().parse().expect("temperature in Celsius");
        let alarm = monitor.push(temp);
        println!(
            "sample={} temp={:.1} smoothed={:.1} alarm={}",
            n + 1,
            temp,
            monitor.smoothed,
            alarm
        );
    }
}
```

`cargo run` still behaves exactly as before, but now each `decided!` site names
its note. The macro checks at compile time that `wiki/<id>.md` exists. Try it:
rename `wiki/smoothing_window.md` temporarily, touch `src/main.rs` (Cargo does
not know the macro read that file), and build:

```text
error: decided! cannot resolve decision note: missing wiki note for unknown note ID `smoothing_window`: expected file `.../wiki/smoothing_window.md` under wiki root `.../wiki`
  --> src/main.rs:55:53
   |
55 |     let smoothing_window: Decided<usize> = decided!("smoothing_window", 5);
   |                                                     ^^^^^^^^^^^^^^^^^^
```

Restore the note. The call site does not repeat any threshold or range — code
and notes stay linked by ID.

## 4. Run the checks and accept the decisions

```bash
wiki check --draft
```

On a fresh checkout every note is `UNACCEPTED` (nothing has been accepted yet),
but the SQL checks already run against the evidence:

```text
wiki check (draft)
...
note alarm_consecutive_samples UNACCEPTED
note alarm_threshold_c UNACCEPTED
  check above-normal-range: PASS
  check below-sensor-limit: PASS
note sensor_spec UNACCEPTED
note smoothing_window UNACCEPTED
summary: notes=4 queries=2 check_failures=0 release_rejected=0
```

`wiki check` writes an append-only ledger and creates
`plans/decided-mvp/build/acceptance-locks.json`. Accept the notes (a fact or
dependency first, then things that rest on it):

```bash
wiki accept sensor_spec
wiki accept smoothing_window
wiki accept alarm_threshold_c
wiki accept alarm_consecutive_samples
wiki check --release
```

Now every note is `OK`, the two checks pass, and release mode is clean:

```text
wiki check (release)
...
note alarm_consecutive_samples OK
note alarm_threshold_c OK
  check above-normal-range: PASS
  check below-sensor-limit: PASS
note sensor_spec OK
note smoothing_window OK
summary: notes=4 queries=2 check_failures=0 release_rejected=0
```

An acceptance lock hashes the note, its code value, and the hashes of notes it
rests on. Commit `acceptance-locks.json` if you want reviewers to share the
accepted state; ignore the ledger database if you do not want run history in
git.

## 5. Watch a bad reading fail a check

Add a hot "normal" reading to the evidence:

```bash
echo '2026-11-01T23:00:00Z,92.0' >> evidence/temps.csv
wiki check --draft
```

`above-normal-range` now returns a row, so `alarm_threshold_c` fails and the
note resting on it becomes `SUSPECT`:

```text
note alarm_consecutive_samples SUSPECT
note alarm_threshold_c FAIL
  check above-normal-range: FAIL (returned 1 row(s))
  check below-sensor-limit: PASS
note sensor_spec OK
note smoothing_window OK
summary: notes=4 queries=2 check_failures=1 release_rejected=0
```

The command exits `1`. In real work you would either find the sensor problem,
raise the threshold deliberately (updating the prose and re-accepting), or
otherwise resolve the condition — not quietly widen the SQL to go green.

For the walkthrough, remove the added line:

```bash
sed -i '$d' evidence/temps.csv
```

## 6. Watch a changed value flow through dependents

Change the smoothing window from 5 to 7 in `src/main.rs` (or change the prose
in `wiki/smoothing_window.md` instead — both are part of the record):

```bash
sed -i 's/decided!("smoothing_window", 5)/decided!("smoothing_window", 7)/' src/main.rs
wiki check --draft
```

The note itself is now `UNACCEPTED` because its value no longer matches the
lock, and the note that rests on it is `SUSPECT`:

```text
note alarm_consecutive_samples SUSPECT
note alarm_threshold_c OK
  check above-normal-range: PASS
  check below-sensor-limit: PASS
note sensor_spec OK
note smoothing_window UNACCEPTED
summary: notes=4 queries=2 check_failures=0 release_rejected=0
```

If you keep the change, update the prose in `wiki/smoothing_window.md` to say
seven, then re-accept the changed note and its dependent:

```bash
wiki accept smoothing_window
wiki accept alarm_consecutive_samples
wiki check --release
```

For the walkthrough, change the value back to 5 (and re-accept both if you
accepted seven), or leave the notes and locks matching whatever value you keep.

## 7. What else you get

- `wiki graph` and `wiki manifest` write the decision/dependency graph and the
  code-value manifest under `plans/decided-mvp/build/`.
- `open!("id", assume: value)` marks an assumption as not yet decided;
  `sql ready=<name>` blocks report `READY` when evidence arrives; draft checks
  permit provisional values and `--release` rejects them.
- `wiki beads sync --dry-run` previews Beads work items for failed checks,
  `SUSPECT`/open decisions, and ready queries; see the README's Beads
  integration section for the close-out loop.
- Proof obligations for claims that must always be true are specified in
  [`examples/microgrid/SPEC.md`](../examples/microgrid/SPEC.md).

The [README](../README.md) covers note syntax, macros, status precedence,
locks, ledger, graph/manifest, and Beads in full.

## Troubleshooting

- **`libduckdb.so: cannot open shared object file`** — you ran the `wiki`
  binary directly without its shared library nearby. Use the `cargo run` alias
  above, or add the directory containing `libduckdb.so` from
  `target/debug/build/libduckdb-sys-*/out` to `LD_LIBRARY_PATH`.
- **Macro cannot find a note you just added or removed** — Cargo does not track
  files read by proc macros. `touch src/main.rs` or
  `cargo clean -p sensor-alarm`, and run Cargo from the project root (or set
  `DECIDED_WIKI_DIR` to the `wiki/` directory).
- **`unknown note ID` in `wiki check`** — prose `{{id}}`, SQL `$id`, or a
  `[[...]]`/`![[...]]` link names a note that does not exist; note filenames
  are the IDs and must start with a letter or underscore.
- **A check fails with a query error** — the query can only read views declared
  in `sources.sql`; check the view name and the CSV path. Missing data is
  reported as a failure on purpose.
