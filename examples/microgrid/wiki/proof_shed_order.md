# Noncritical shedding follows the declared priority order and never sheds a more critical class while a less critical class remains on

Noncritical shedding follows the declared priority order and never sheds a more critical class while a less critical class remains on. Rests on ![[critical_load_kw]], ![[peak_load_kw]], ![[battery_capacity_kwh]], ![[discharge_rate_limit]].

```proof check=shed-order
component = microgrid_controller::dispatch
harness = shed_order
sources = crates/controller/src/lib.rs, crates/proofs/src/lib.rs, crates/proofs/src/main.rs
command = cargo run -q -p microgrid-proofs -- shed_order
```
