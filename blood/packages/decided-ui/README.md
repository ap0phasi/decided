# decided-ui (Blood desktop UI)

A self-contained native desktop decision manager for `decided`, built on the
Blood `ui` package. It mirrors the TUI: notes are listed on the left with status
badges, and the selected note's prose, check/proof results, and artifact
freshness appear on the right.

## Build and run

From the repository root:

```sh
blood pkg lock
blood check
blood test
blood build decided_ui.main -o decided-ui.exe
./decided-ui.exe
```

With no arguments the app searches upward from the current directory for the
Blood worked example under `examples/blood/worked` and opens it (draft mode),
so it works from the repository root or any subdirectory. If no worked example
ancestor is found, it falls back to an ancestor containing `wiki/` and
`sources.sql`. The UI is 960x640 and uses the dark theme.

## Options

| Option | Default | Meaning |
| --- | --- | --- |
| `--root <dir>` | `.` | Repository/root directory. |
| `--wiki-dir <dir>` | `examples/blood/worked/wiki` | Wiki note directory relative to root. |
| `--sources <path>` | `examples/blood/worked/sources.sql` | Source declarations relative to root. |
| `--scan <dir>` | `examples/blood/worked` | Source scan root relative to root. |
| `--lock-file <path>` | `examples/blood/worked/plans/decided-mvp/build/acceptance-locks.json` | Acceptance lock file relative to root. |
| `--ledger <path>` | `examples/blood/worked/plans/decided-mvp/build/ledger.jsonl` | JSONL ledger relative to root. |
| `--release` / `--draft` | `--draft` | Check mode. |
| `--help`, `-h` | | Print usage and exit 0 without opening a window. |
| `--version`, `-V` | | Print the version and exit 0 without opening a window. |

`--flag=value` is accepted as well as `--flag value`. With the exact default
config, load time resolves the current directory and searches upward for an
ancestor containing `examples/blood/worked/wiki`, using that ancestor as the
root while keeping the example-relative paths (or an ancestor with `wiki/` and
`sources.sql`, using the standard layout). Explicit path options or `--root`
skip that resolution. When `--root` is given and path options are omitted,
paths default to the standard root-relative layout (`wiki`, `sources.sql`, the
root scan tree, and the core lock/ledger defaults), matching the TUI and CLI.
Unknown options print an error and usage and exit 2.

## Behavior

- `Reload` runs `decided.check` again with the current config, preserves the
  selection when possible, and updates the status message. `check` appends a
  ledger row per query, as usual.
- The note detail shows an `Artifacts` section with freshness badges
  (`CURRENT`/`STALE`/`UNRECORDED`) and detail lines (`artifact <name> ...`).
  Artifact freshness is attention only and never changes note status or exit
  codes.
- `Accept` is an explicit button action for the selected note. It calls
  `decided.accept` with `accepted_by: "decided-ui"` — the core accept path is
  the only place that writes acceptance locks — then reloads and reports the
  accepted note and lock hash prefix.
- `Quit` closes the window.
- Clicking a note row selects it and shows its detail. Selection is clamped to
  the available notes, including when the list is empty.
- If loading fails, the report is empty and the error appears in the message
  line and detail pane; the UI stays usable.

## Tests

Sibling `main_tests.blood` covers argument parsing/defaults, `--help`/version
detection, default-path resolution from nested directories, line splitting,
selection clamping, temp-fixture loading, headless drawing/selection through
`ui.Scene` and `ui.Window.headless`, artifact freshness display, accept/reload,
and error/empty states. Tests never open a real window and never write to the
worked example ledger.
