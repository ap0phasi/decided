# Open decision fixture

This fixture demonstrates the `SPEC.md` open-decision planning example with
`open!("contact_time", assume: Minutes(30.0))`, the `ready=pilot-results` query
on `contact_time`, and `derive!("tank_volume", ...)`.

After accepting every note, the expected statuses are:

| Note | Expected status |
| --- | --- |
| contact_time | PROVISIONAL |
| tank_volume | PROVISIONAL |
| peak_flow | OK |
| tank_layout | OK |
| baffle_factor | OK |

The `pilot-results` ready query reports `WAITING` (no rows). Draft mode allows
the provisional values (exit code 0); release mode rejects `contact_time` and
`tank_volume` (exit code 1).
