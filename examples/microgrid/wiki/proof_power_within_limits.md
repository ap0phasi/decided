# Commanded charge and discharge power stays within the C-rate and inverter limits derived from the battery and inverter decisions

Commanded charge and discharge power stays within the C-rate and inverter limits derived from the battery and inverter decisions. Rests on ![[battery_capacity_kwh]], ![[charge_rate_limit]], ![[discharge_rate_limit]], ![[inverter_margin]], ![[peak_load_kw]].

```proof check=dispatch-power-within-limits
component = microgrid_controller::dispatch
harness = dispatch_power_within_limits
sources = crates/controller/src/lib.rs, crates/proofs/src/lib.rs, crates/proofs/src/main.rs
command = cargo run -q -p microgrid-proofs -- dispatch_power_within_limits
```
