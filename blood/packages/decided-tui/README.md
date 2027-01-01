# decided-tui (Blood)

A self-contained terminal UI over the `decided` Blood core package. It runs a
check against a wiki, lists notes with their statuses, shows the selected
note's prose, links, SQL/proof results, artifact freshness, and read-only Beads
state, and reloads or accepts the selected note explicitly through
`decided.check` and `decided.accept`.

## Running

From anywhere inside the repository, with no arguments it searches upward from
the current directory for the Blood worked example under `examples/blood/worked`
and opens it:

```sh
blood run decided_tui.main
blood run decided_tui.main -- --help
blood build decided_tui.main -o target/decided-tui.exe
```

Options may appear in any order and accept `--flag value` or `--flag=value`:

```sh
decided-tui [--root <dir>] [--wiki-dir <dir>] [--sources <path>]
            [--scan <dir>] [--lock-file <path>] [--ledger <path>]
            [--bd <path>] [--release|--draft] [--help|-h]
```

Defaults:

- `--root .`
- `--wiki-dir examples/blood/worked/wiki`
- `--sources examples/blood/worked/sources.sql`
- `--scan examples/blood/worked`
- `--lock-file examples/blood/worked/plans/decided-mvp/build/acceptance-locks.json`
- `--ledger examples/blood/worked/plans/decided-mvp/build/ledger.jsonl`
- `--bd` defaults to `DECIDED_BD_BIN` or `bd`
- draft mode

Paths are resolved relative to `--root` by the core check/accept
implementation. With no path options, load time resolves the current directory
and searches upward for an ancestor containing `examples/blood/worked/wiki`,
using that ancestor as the root while keeping the example-relative paths above
(so the defaults work from the repository root, `blood/`, or any subdirectory).
If no worked example ancestor is found, it searches for an ancestor containing
both `wiki/` and `sources.sql` and uses the standard root-relative defaults
there. When `--root` or any path option is given, resolution is skipped and
the explicit options are honored; when `--root` is given, any path option you
do not override defaults to the standard layout relative to that root (`wiki`,
`sources.sql`, the root scan tree, and the core `plans/decided-mvp/build/`
lock/ledger defaults), so pointing the TUI at another decided repository is
just `decided-tui --root <dir>`. Invalid options print usage and exit 2;
`--help` prints usage and exits 0 before opening the terminal.

## Using it

- Header shows the title, mode, root, summary counts, and `Reload` / `Accept` /
  `Quit` buttons. The summary includes a compact `Beads N` item with
  `(bd unavailable)` when `bd list` fails or planned create/update/reopen counts
  when it succeeds.
- Left panel lists notes as `STATUS id` rows; click or focus with `Tab` and
  press `Enter`/`Space` to select. `Up`/`k` and `Down`/`j` move the selection
  to the previous/next note, `Home`/`End` jump to the first/last note, and
  `PageUp`/`PageDown` move by 10 notes; navigation works regardless of which
  button has focus and the selection is clamped to the available notes
  (including an empty list). The list scrolls to keep the selection visible.
- Right panel shows the selected note id, status, rests-on/related links, the
  note source (rendered as untrusted text), SQL check/ready results, proof
  freshness, artifact freshness lines (`artifact <name>: CURRENT`, `STALE`, or
  `UNRECORDED`, with detail), and a read-only `Beads` section when the note has
  derived issues. That section lists each issue key/title, the existing Bead ID
  and status when matched, and the planned action
  (`would_create`/`would_update`/`would_reopen`/`unchanged`). Artifact lines are
  attention only and never change the note's status or exit code. Derived Beads
  issues from the current check report are always shown even when `bd` is
  unavailable; a `bd` listing failure degrades gracefully to derived issues plus
  a `bd unavailable: ...` message. There is no Beads sync button or key, no
  dedicated Beads view, and no new navigation keys.
- Feedback appears in a colored `tui.kit.toast` row between the summary and
  main panels and in the colored footer status, colored by severity: `.Ok` on
  accept (green), `.Danger` on errors (red), `.Warn` when no note is selected
  (amber), and `.Info` on reload (blue). Messages include `reloaded`,
  `accepted <id> sha256:...`, and warning/error text.
- Footer shows colored key hints. `r` reloads and `a` accepts the selected
  note.
- `q` or `Esc` quits; `Ctrl-C` also quits through the runtime.

`Reload` reruns `decided.check` (which appends a ledger row per query), refreshes
the read-only Beads state, and preserves the selection when possible. `Accept`
is always an explicit press: it calls `decided.accept` for the selected note
with `accepted_by: "decided-tui"`, then reloads, reports the new lock hash
prefix (`accepted <id> sha256:...`), and updates the selected note's status;
Accept only accepts the note and never syncs Beads. No lock file is written
directly by the TUI.

## Tests

```sh
blood test
```

Tests are headless through `tui.TestApp<Msg>` and use temporary fixtures plus a
nonexistent `bd` path, so they do not touch the worked example's locks or
ledgers and a real `bd` is not required. They cover CLI parsing, default-path
resolution from nested directories, drawing and selection, artifact freshness
display, read-only Beads state (derived issues including `artifact-provenance`,
unavailable fallback, existing Bead statuses and planned actions), explicit
acceptance writing a lock and reloading status, and key handling.

## Manifest

The package depends on the workspace member `decided` plus the Blood `tui`,
`terminal`, and `ui.tokens` cache packages, with `ffi: Ffi {}` for the
terminal host calls. Core `decided` files and Rust sources are unchanged.
