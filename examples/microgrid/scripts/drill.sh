#!/usr/bin/env bash
# End-to-end propagation drills for the microgrid example.
#
# Every drill runs against a temporary copy of the repository/example. The
# checked-in example, evidence CSVs, acceptance locks, proof locks, and ledger
# are never mutated by this script.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
EXAMPLE_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
REPO_ROOT="$(cd "$EXAMPLE_DIR/../.." && pwd)"

if ! git -C "$REPO_ROOT" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  echo "drill.sh: must be run from inside the decided git working tree" >&2
  exit 1
fi

# Keep the temporary tree on the target filesystem so we can hardlink the
# already-compiled third-party dependency cache into an isolated drill target.
# Local workspace crate artifacts are removed from that copy so the drill builds
# never share or overwrite the repository's own Cargo fingerprints/binaries.
SOURCE_TARGET_ROOT="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
mkdir -p "$SOURCE_TARGET_ROOT"
TMP_ROOT="$(mktemp -d "$SOURCE_TARGET_ROOT/decided-microgrid-drill.XXXXXX")"
trap 'rm -rf "$TMP_ROOT"' EXIT

CLEAN="$TMP_ROOT/clean"
WORK="$TMP_ROOT/work"
DRILL_TARGET="$TMP_ROOT/cargo-target"
mkdir -p "$CLEAN" "$TMP_ROOT/bin" "$DRILL_TARGET/debug"

ORIG_DEBUG="$SOURCE_TARGET_ROOT/debug"
if [ -d "$ORIG_DEBUG" ]; then
  for entry in deps .fingerprint build CACHEDIR.TAG; do
    if [ -e "$ORIG_DEBUG/$entry" ]; then
      cp -al "$ORIG_DEBUG/$entry" "$DRILL_TARGET/debug/$entry"
    fi
  done
  if [ -f "$ORIG_DEBUG/.rustc_info.json" ]; then
    cp "$ORIG_DEBUG/.rustc_info.json" "$DRILL_TARGET/debug/.rustc_info.json"
  fi
  rm -rf \
    "$DRILL_TARGET/debug/.fingerprint"/decided* \
    "$DRILL_TARGET/debug/.fingerprint"/microgrid* \
    "$DRILL_TARGET/debug/.fingerprint"/wiki* \
    "$DRILL_TARGET/debug/.fingerprint"/sensor*
  find "$DRILL_TARGET/debug/deps" -maxdepth 1 \
    \( -name 'decided*' -o -name 'libdecided*' \
       -o -name 'microgrid*' -o -name 'libmicrogrid*' \
       -o -name 'wiki*' -o -name 'libwiki*' \
       -o -name 'sensor*' -o -name 'libsensor*' \) \
    -exec rm -f {} +
fi

# Copy the current working tree (tracked plus untracked non-ignored files) so
# uncommitted local changes are exercised without touching the source checkout.
git -C "$REPO_ROOT" ls-files -z --cached --others --exclude-standard \
  | tar -C "$REPO_ROOT" --null -T - -cf - \
  | tar -C "$CLEAN" -xf -

export CARGO_TARGET_DIR="$DRILL_TARGET"
export CARGO_NET_OFFLINE=true

# Isolated `bd` adapter used by the Beads drills. It stores delivered Beads in a
# temporary JSON state file and never touches the real Beads store.
STUB_BD="$TMP_ROOT/bin/bd"
cat > "$STUB_BD" <<'PY'
#!/usr/bin/env python3
import json
import os
import sys

state_path = os.environ.get("BD_STATE", "/tmp/decided-drill-bd-state.json")
try:
    with open(state_path, "r", encoding="utf-8") as handle:
        state = json.load(handle)
except FileNotFoundError:
    state = []

args = sys.argv[1:]
if len(args) >= 2 and args[0] == "-C":
    args = args[2:]


def option(flag):
    if flag in args:
        index = args.index(flag)
        if index + 1 < len(args):
            return args[index + 1]
    return None


def save():
    with open(state_path, "w", encoding="utf-8") as handle:
        json.dump(state, handle, indent=2, sort_keys=True)
        handle.write("\n")


if args and args[0] == "list":
    print(json.dumps(state))
    sys.exit(0)

if args and args[0] == "create":
    metadata_raw = option("--metadata") or "{}"
    try:
        metadata = json.loads(metadata_raw)
    except json.JSONDecodeError:
        metadata = {}
    labels_raw = option("--labels") or ""
    labels = [item for item in labels_raw.split(",") if item]
    bead_id = f"drill-{len(state) + 1}"
    record = {
        "id": bead_id,
        "status": "open",
        "title": option("--title") or "",
        "description": option("--description") or "",
        "issue_type": option("--type") or "task",
        "priority": option("--priority") or "2",
        "acceptance_criteria": option("--acceptance"),
        "labels": labels,
        "metadata": metadata,
        "dependencies": [],
    }
    state.append(record)
    save()
    print(json.dumps(record))
    sys.exit(0)

if args and args[0] == "update":
    bead_id = args[1]
    for record in state:
        if record.get("id") != bead_id:
            continue
        for flag, field in (
            ("--title", "title"),
            ("--description", "description"),
            ("--type", "issue_type"),
            ("--priority", "priority"),
            ("--acceptance", "acceptance_criteria"),
        ):
            value = option(flag)
            if value is not None:
                record[field] = value
        metadata = record.setdefault("metadata", {})
        index = 0
        while index < len(args):
            if args[index] == "--set-metadata" and index + 1 < len(args):
                item = args[index + 1]
                if "=" in item:
                    key, value = item.split("=", 1)
                    metadata[key] = value
                index += 2
            else:
                index += 1
    save()
    sys.exit(0)

if args and args[0] in ("reopen", "close"):
    bead_id = args[1]
    for record in state:
        if record.get("id") == bead_id:
            record["status"] = "open" if args[0] == "reopen" else "closed"
    save()
    sys.exit(0)

if args and args[0] == "dep":
    # Dependencies are not needed for the drill assertions.
    sys.exit(0)

sys.exit(0)
PY
chmod +x "$STUB_BD"

WIKI_OUT="$TMP_ROOT/wiki.out"
WIKI_ERR="$TMP_ROOT/wiki.err"
WIKI_CODE=0

reset_work() {
  rm -rf "$WORK"
  mkdir -p "$WORK"
  cp -a "$CLEAN/." "$WORK/"
}

run_wiki() {
  set +e
  (cd "$WORK/examples/microgrid" && cargo run -q -p decided-cli -- "$@") \
    >"$WIKI_OUT" 2>"$WIKI_ERR"
  WIKI_CODE=$?
  set -e
}

assert_code() {
  local expected="$1"
  if [ "$WIKI_CODE" -ne "$expected" ]; then
    echo "drill.sh: expected exit $expected but got $WIKI_CODE" >&2
    echo "--- stdout ---" >&2
    cat "$WIKI_OUT" >&2 || true
    echo "--- stderr ---" >&2
    cat "$WIKI_ERR" >&2 || true
    exit 1
  fi
}

replace_once() {
  python3 - "$1" "$2" "$3" <<'PY'
from pathlib import Path
import sys

path = Path(sys.argv[1])
old = sys.argv[2]
new = sys.argv[3]
text = path.read_text(encoding="utf-8")
count = text.count(old)
if count != 1:
    raise SystemExit(f"expected exactly one occurrence in {path}, found {count}: {old!r}")
path.write_text(text.replace(old, new, 1), encoding="utf-8")
PY
}

# ---------------------------------------------------------------------------
# Drill 1: baseline draft passes; release rejects provisional decisions.
# ---------------------------------------------------------------------------
reset_work
run_wiki wiki check --json --draft
assert_code 0
python3 - "$WIKI_OUT" "$WIKI_CODE" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1], encoding="utf-8"))
assert sys.argv[2] == "0"
assert report["mode"] == "draft"
assert report["check_failures"] == 0
assert report["proved"] == 5
assert report["failed"] == 0
assert report["stale"] == 0
assert report["missing"] == 0
assert report["release_rejected"] == []
assert report["open_decisions"] == [
    "critical_load_audit",
    "critical_load_kw",
    "site_solar_yield",
]
statuses = report["statuses"]
for note in ("critical_load_audit", "critical_load_kw", "site_solar_yield", "required_pv_kwp"):
    assert statuses[note] == "PROVISIONAL", (note, statuses[note])
assert statuses["proof_power_within_limits"] == "OK"
print("drill 1a: baseline draft passes with five PASS proofs and WAITING ready queries")
PY

run_wiki wiki check --json --release
assert_code 1
python3 - "$WIKI_OUT" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1], encoding="utf-8"))
expected = [
    "critical_load_audit",
    "critical_load_kw",
    "proof_critical_loads_never_shed",
    "proof_shed_order",
    "proof_soc_bounds",
    "required_pv_kwp",
    "site_solar_yield",
]
assert report["release_rejected"] == expected, report["release_rejected"]
assert report["failed"] == 0 and report["stale"] == 0 and report["missing"] == 0
print("drill 1b: baseline release rejects exactly the provisional decisions")
PY

# ---------------------------------------------------------------------------
# Drill 2: outage past the expected limit fails the check and marks downstream
# decisions SUSPECT.
# ---------------------------------------------------------------------------
reset_work
printf '2,2027-01-10T00:00:00Z,72\n' >> "$WORK/examples/microgrid/evidence/outage.csv"
run_wiki wiki check --json --draft
assert_code 1
python3 - "$WIKI_OUT" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1], encoding="utf-8"))
assert report["check_failures"] == 1
assert report["statuses"]["outage_profile"] == "FAIL"
assert report["statuses"]["max_expected_outage_hours"] == "SUSPECT"
note = next(n for n in report["notes"] if n["note_id"] == "outage_profile")
query = next(q for q in note["queries"] if q["name"] == "outage-within-decision")
assert query["status"] == "FAIL", query
print("drill 2: extended outage FAILs outage_profile and makes max_expected_outage_hours SUSPECT")
PY

# ---------------------------------------------------------------------------
# Drill 3: changing battery chemistry/capacity reopens dependent notes/locks.
# ---------------------------------------------------------------------------
reset_work
printf '\nDrill revision: chemistry note changed.\n' >> "$WORK/examples/microgrid/wiki/battery_chemistry.md"
replace_once \
  "$WORK/examples/microgrid/crates/controller/src/lib.rs" \
  'let battery_capacity_kwh = decided!("battery_capacity_kwh", Kwh(20.0));' \
  'let battery_capacity_kwh = decided!("battery_capacity_kwh", Kwh(25.0));'

# Refresh proof locks for the controller source edit so this drill focuses on
# acceptance-lock reopening rather than proof staleness.
run_wiki wiki prove --json
assert_code 0

run_wiki wiki check --json --draft
assert_code 0
python3 - "$WIKI_OUT" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1], encoding="utf-8"))
statuses = report["statuses"]
assert statuses["battery_chemistry"] == "UNACCEPTED", statuses["battery_chemistry"]
assert statuses["battery_capacity_kwh"] == "UNACCEPTED", statuses["battery_capacity_kwh"]
for note in (
    "charge_rate_limit",
    "discharge_rate_limit",
    "usable_battery_kwh",
    "max_charge_kw",
    "max_discharge_kw",
    "autonomy_days",
):
    assert statuses[note] == "SUSPECT", (note, statuses[note])
print("drill 3: chemistry/capacity changes reopen UNACCEPTED notes and SUSPECT dependents")
PY
if ! cmp -s \
  "$CLEAN/examples/microgrid/plans/decided-mvp/build/acceptance-locks.json" \
  "$WORK/examples/microgrid/plans/decided-mvp/build/acceptance-locks.json"; then
  echo "drill.sh: wiki check unexpectedly modified acceptance locks" >&2
  exit 1
fi

# ---------------------------------------------------------------------------
# Drill 4: load spike fails site_load_profile, marks dependents SUSPECT, and
# produces one deduplicated failed-check Bead.
# ---------------------------------------------------------------------------
reset_work
printf '2027-01-08T12:00:00Z,9.500\n' >> "$WORK/examples/microgrid/evidence/load.csv"
run_wiki wiki check --json --draft
assert_code 1
python3 - "$WIKI_OUT" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1], encoding="utf-8"))
assert report["statuses"]["site_load_profile"] == "FAIL"
assert report["statuses"]["peak_load_kw"] == "SUSPECT"
assert report["statuses"]["nightly_load_kwh"] == "SUSPECT"
note = next(n for n in report["notes"] if n["note_id"] == "site_load_profile")
query = next(q for q in note["queries"] if q["name"] == "peak-demand-within-decision")
assert query["status"] == "FAIL", query
print("drill 4a: load spike FAILs site_load_profile and marks peak/nightly decisions SUSPECT")
PY

export BD_STATE="$TMP_ROOT/bd-drill4.json"
rm -f "$BD_STATE"
run_wiki wiki beads sync --dry-run --json --bd "$STUB_BD"
assert_code 0
python3 - "$WIKI_OUT" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1], encoding="utf-8"))
assert report["dry_run"] is True
failed_checks = [
    issue for issue in report["issues"]
    if issue["key"]["issue_kind"] == "failed-check"
]
assert len(failed_checks) == 1, failed_checks
issue = failed_checks[0]
assert issue["key"]["note_id"] == "site_load_profile"
assert issue["action"] == "would_create"
print("drill 4b: beads dry-run proposes exactly one failed-check item")
PY

# Apply to the isolated stub, then verify a rerun deduplicates by the stable key.
run_wiki wiki beads sync --json --bd "$STUB_BD"
assert_code 0
run_wiki wiki beads sync --dry-run --json --bd "$STUB_BD"
assert_code 0
python3 - "$WIKI_OUT" "$BD_STATE" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1], encoding="utf-8"))
failed_checks = [
    issue for issue in report["issues"]
    if issue["key"]["issue_kind"] == "failed-check"
]
assert len(failed_checks) == 1, failed_checks
issue = failed_checks[0]
assert issue["key"]["note_id"] == "site_load_profile"
assert issue["action"] == "unchanged", issue
state = json.load(open(sys.argv[2], encoding="utf-8"))
matching = [
    bead for bead in state
    if bead.get("metadata", {}).get("decided.dedup_key")
    == "site_load_profile:failed-check"
]
assert len(matching) == 1, matching
print("drill 4c: rerun keeps one deduplicated failed-check Bead")
PY
unset BD_STATE

# ---------------------------------------------------------------------------
# Drill 5: pilot CSV flips ready queries to READY; open! -> decided! plus
# explicit accepts clears PROVISIONAL and makes release pass.
# ---------------------------------------------------------------------------
reset_work
printf 'timestamp,critical_load_kw\n2027-01-15T00:00:00Z,0.8\n' \
  > "$WORK/examples/microgrid/evidence/critical_load_audit.csv"
printf 'timestamp,irradiance_w_m2\n2027-03-01T12:00:00Z,850\n' \
  > "$WORK/examples/microgrid/evidence/pilot_irradiance.csv"

run_wiki wiki check --json --draft
assert_code 0
python3 - "$WIKI_OUT" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1], encoding="utf-8"))
for note_id, query_name in (
    ("critical_load_audit", "critical-load-audit"),
    ("site_solar_yield", "site-solar-yield"),
):
    note = next(n for n in report["notes"] if n["note_id"] == note_id)
    query = next(q for q in note["queries"] if q["name"] == query_name)
    assert query["kind"] == "ready" and query["status"] == "READY", (note_id, query)
    assert report["statuses"][note_id] == "PROVISIONAL", report["statuses"][note_id]
print("drill 5a: populated pilot CSVs flip both ready queries to READY while provisional")
PY

python3 - "$WORK/examples/microgrid/crates/controller/src/lib.rs" <<'PY'
from pathlib import Path
import sys

path = Path(sys.argv[1])
text = path.read_text(encoding="utf-8")
replacements = [
    (
        "use decided::{decided, derive, open, Decided, Open};",
        "use decided::{decided, derive, Decided};",
    ),
    ("    pub critical_load_kw: Open<Kw>,", "    pub critical_load_kw: Decided<Kw>,"),
    (
        "    pub site_solar_yield: Open<KwhPerKwp>,",
        "    pub site_solar_yield: Decided<KwhPerKwp>,",
    ),
    (
        '    let critical_load_kw = open!("critical_load_kw", assume: Kw(0.8));',
        '    let critical_load_kw = decided!("critical_load_kw", Kw(0.8));',
    ),
    (
        '    let site_solar_yield = open!("site_solar_yield", assume: KwhPerKwp(4.2));',
        '    let site_solar_yield = decided!("site_solar_yield", KwhPerKwp(4.2));',
    ),
]
for old, new in replacements:
    if text.count(old) != 1:
        raise SystemExit(f"expected one occurrence of {old!r}, found {text.count(old)}")
    text = text.replace(old, new, 1)
path.write_text(text, encoding="utf-8")
PY

python3 - "$WORK/examples/microgrid/wiki" <<'PY'
from pathlib import Path
import re
import sys

for note_name in ("critical_load_audit.md", "site_solar_yield.md"):
    path = Path(sys.argv[1]) / note_name
    text = path.read_text(encoding="utf-8")
    updated, count = re.subn(
        r"\n```sql ready=[^\n]*\n.*?```\n?",
        "\n",
        text,
        flags=re.DOTALL,
    )
    if count != 1:
        raise SystemExit(f"expected one ready block in {path}, removed {count}")
    path.write_text(updated, encoding="utf-8")
PY

run_wiki wiki prove --json
assert_code 0
python3 - "$WIKI_OUT" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1], encoding="utf-8"))
assert report["passed"] == 5 and report["failed"] == 0, report
print("drill 5b: proof runs refresh to PASS after open! -> decided! source edit")
PY

for note in \
  critical_load_kw \
  site_solar_yield \
  critical_load_audit \
  required_pv_kwp \
  proof_critical_loads_never_shed \
  proof_shed_order \
  proof_soc_bounds
do
  run_wiki wiki accept "$note" --json
  assert_code 0
  python3 - "$WIKI_OUT" "$note" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1], encoding="utf-8"))
assert report["note_id"] == sys.argv[2], report
assert report["lock"]["hash"].startswith("sha256:"), report
PY
done

run_wiki wiki check --json --draft
assert_code 0
python3 - "$WIKI_OUT" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1], encoding="utf-8"))
assert all(status != "PROVISIONAL" for status in report["statuses"].values()), report["statuses"]
assert report["release_rejected"] == []
print("drill 5c: explicit accepts clear PROVISIONAL across all notes")
PY

run_wiki wiki check --json --release
assert_code 0
python3 - "$WIKI_OUT" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1], encoding="utf-8"))
assert report["mode"] == "release"
assert report["release_rejected"] == []
assert report["check_failures"] == 0
assert report["proved"] == 5
assert report["failed"] == report["stale"] == report["missing"] == 0
assert all(status == "OK" for status in report["statuses"].values()), report["statuses"]
print("drill 5d: release check passes with every decision OK")
PY

# ---------------------------------------------------------------------------
# Drill 6: proof source edits make proofs STALE; wiki prove refreshes PASS; a
# violated invariant FAILs and produces one failed-proof Bead.
# ---------------------------------------------------------------------------
reset_work
printf '\n// drill freshness edit\n' >> "$WORK/examples/microgrid/crates/controller/src/lib.rs"
run_wiki wiki check --json --draft
assert_code 1
python3 - "$WIKI_OUT" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1], encoding="utf-8"))
assert report["stale"] > 0 and report["failed"] == 0 and report["missing"] == 0, (
    report["proved"], report["failed"], report["stale"], report["missing"]
)
note = next(n for n in report["notes"] if n["note_id"] == "proof_critical_loads_never_shed")
proof = next(p for p in note["proofs"] if p["name"] == "dispatch-never-sheds-critical")
assert proof["result"] == "STALE", proof
assert note["status"] == "FAIL", note["status"]
print("drill 6a: proof source edit makes proofs STALE and fails wiki check")
PY

run_wiki wiki prove --json
assert_code 0
run_wiki wiki check --json --draft
assert_code 0
python3 - "$WIKI_OUT" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1], encoding="utf-8"))
assert report["proved"] == 5
assert report["failed"] == report["stale"] == report["missing"] == 0
note = next(n for n in report["notes"] if n["note_id"] == "proof_critical_loads_never_shed")
proof = next(p for p in note["proofs"] if p["name"] == "dispatch-never-sheds-critical")
assert proof["result"] == "PASS", proof
print("drill 6b: wiki prove refreshes the proofs to PASS")
PY

replace_once \
  "$WORK/examples/microgrid/crates/controller/src/lib.rs" \
  '    if state.generator_on {
        if state.generator_runtime_min < min_runtime {
            true
        } else {
            soc < stop_soc
        }' \
  '    if state.generator_on {
        if state.generator_runtime_min < min_runtime {
            false
        } else {
            soc < stop_soc
        }'

run_wiki wiki prove --json
assert_code 1
python3 - "$WIKI_OUT" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1], encoding="utf-8"))
assert report["passed"] == 4 and report["failed"] == 1, report
proof = next(
    p for p in report["proofs"]
    if p["note_id"] == "proof_generator_hysteresis"
    and p["check_name"] == "generator-hysteresis"
)
assert proof["result"] == "FAIL", proof
print("drill 6c: deliberately violated generator hysteresis invariant FAILs its proof")
PY

run_wiki wiki check --json --draft
assert_code 1
python3 - "$WIKI_OUT" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1], encoding="utf-8"))
assert report["failed"] == 1 and report["proved"] == 4, report
assert report["statuses"]["proof_generator_hysteresis"] == "FAIL"
print("drill 6d: wiki check reports proof_generator_hysteresis FAIL")
PY

export BD_STATE="$TMP_ROOT/bd-drill6.json"
rm -f "$BD_STATE"
run_wiki wiki beads sync --dry-run --json --bd "$STUB_BD"
assert_code 0
python3 - "$WIKI_OUT" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1], encoding="utf-8"))
assert report["check_failures"] == 0
failed_proofs = [
    issue for issue in report["issues"]
    if issue["key"]["issue_kind"] == "failed-proof"
]
assert len(failed_proofs) == 1, failed_proofs
issue = failed_proofs[0]
assert issue["key"]["note_id"] == "proof_generator_hysteresis", issue
assert issue["key"].get("check_name") == "generator-hysteresis", issue
assert issue["action"] == "would_create", issue
assert not [
    item for item in report["issues"]
    if item["key"]["issue_kind"] == "failed-check"
]
print("drill 6e: beads dry-run proposes exactly one failed-proof item")
PY
unset BD_STATE

# ---------------------------------------------------------------------------
# Drill 7: decided value outside its unit's admissible range fails wiki check.
# ---------------------------------------------------------------------------
reset_work
replace_once \
  "$WORK/examples/microgrid/crates/controller/src/lib.rs" \
  'let battery_capacity_kwh = decided!("battery_capacity_kwh", Kwh(20.0));' \
  'let battery_capacity_kwh = decided!("battery_capacity_kwh", Kwh(150.0));'
run_wiki wiki check --json --draft
assert_code 1
python3 - "$WIKI_OUT" "$WIKI_ERR" <<'PY'
import sys

combined = open(sys.argv[1], encoding="utf-8").read() + open(sys.argv[2], encoding="utf-8").read()
for needle in (
    "battery_capacity_kwh",
    "outside admissible range",
    "Kwh",
):
    assert needle in combined, (needle, combined)
print("drill 7: out-of-range decided value fails wiki check with admissible-range diagnostic")
PY

echo "microgrid drills passed: 7/7"
