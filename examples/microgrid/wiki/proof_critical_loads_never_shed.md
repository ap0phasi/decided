# Critical loads are never shed: when load is at or below critical load the shed stage is zero, and overload raises an alarm instead of shedding critical load

Critical loads are never shed: when load is at or below critical load the shed stage is zero, and overload raises an alarm instead of shedding critical load. Rests on ![[critical_load_kw]], [[peak_load_kw]].

```proof check=dispatch-never-sheds-critical
component = microgrid_controller::dispatch
harness = dispatch_never_sheds_critical
sources = crates/controller/src/lib.rs, crates/proofs/src/lib.rs, crates/proofs/src/main.rs
command = cargo run -q -p microgrid-proofs -- dispatch_never_sheds_critical
```
