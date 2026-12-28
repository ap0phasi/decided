# The generator starts only at or below the start threshold, runs at least the minimum runtime, stays off at least the minimum off time, and never starts and stops in one step

The generator starts only at or below the start threshold, runs at least the minimum runtime, stays off at least the minimum off time, and never starts and stops in one step. Rests on ![[generator_start_soc]], ![[generator_min_runtime_min]], ![[generator_min_off_time_min]].

```proof check=generator-hysteresis
component = microgrid_controller::dispatch
harness = generator_hysteresis
sources = crates/controller/src/lib.rs, crates/proofs/src/lib.rs, crates/proofs/src/main.rs
command = cargo run -q -p microgrid-proofs -- generator_hysteresis
```
