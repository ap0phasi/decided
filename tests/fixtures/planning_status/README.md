# Planning status fixture

This fixture mirrors the `SPEC.md` planning/status example. The wiki notes are
`peak_flow`, `contact_time`, `tank_layout`, `baffle_factor`, and `tank_volume`;
`baffle_factor` rests on `![[tank_layout]]`, and `derive!("tank_volume", ...)`
records data-flow edges from `peak_flow`, `contact_time`, and `baffle_factor`.

After accepting every note and then revising the `tank_layout` note, the
expected statuses are:

| Note | Expected status |
| --- | --- |
| tank_layout | UNACCEPTED |
| baffle_factor | SUSPECT |
| tank_volume | SUSPECT |
| contact_time | OK |
| peak_flow | OK |
