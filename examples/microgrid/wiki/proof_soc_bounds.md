# Projected SOC stays within 0 to 100 percent and never goes below the reserve floor outside the defined emergency path that serves only critical load

Projected SOC stays within 0 to 100 percent and never goes below the reserve floor outside the defined emergency path that serves only critical load. Rests on ![[battery_capacity_kwh]], ![[battery_reserve_floor]], ![[critical_load_kw]], ![[logging_interval]].

```proof check=dispatch-soc-bounds
component = microgrid_controller::dispatch
harness = dispatch_soc_bounds
sources = crates/controller/src/lib.rs, crates/proofs/src/lib.rs, crates/proofs/src/main.rs
command = cargo run -q -p microgrid-proofs -- dispatch_soc_bounds
```
