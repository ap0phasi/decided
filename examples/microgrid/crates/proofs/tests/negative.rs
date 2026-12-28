use microgrid_controller::{dispatch, Command, ControllerConfig, Observation, State};
use microgrid_proofs::{check_invariant, run_cli_with_model, DispatchModel, Invariant, Witness};

#[derive(Clone, Copy)]
enum Break {
    CriticalShed,
    OverloadAlarm,
    ConfigDependentOverloadAlarm,
    PowerLimit,
    SocBounds,
    GeneratorHysteresis,
    ShedOrder,
}

struct Mutant(Break);

impl DispatchModel for Mutant {
    fn dispatch(
        &self,
        state: &State,
        observation: &Observation,
        config: &ControllerConfig,
    ) -> Command {
        let mut command = dispatch(state, observation, config);
        match self.0 {
            Break::CriticalShed => {
                if observation.load_kw.0 <= config.critical_load_kw.value.0 {
                    command.shed_mask = 0b001;
                }
            }
            Break::OverloadAlarm => {
                command.overload_alarm = false;
            }
            Break::ConfigDependentOverloadAlarm => {
                // Multi-field, config-dependent defect missed by the previous
                // one-field-at-a-time variants: those only reached K=100 with
                // D=6.25 or D>6.25 with default K=0.8, never K>D>6.25.
                let discharge_limit = config.discharge_limit_kw();
                if config.critical_load_kw.value.0 > discharge_limit + 1e-9
                    && discharge_limit > 6.25
                {
                    command.overload_alarm = false;
                }
            }
            Break::PowerLimit => {
                command.battery_power_kw = 10_000.0;
            }
            Break::SocBounds => {
                command.projected_soc_percent = -1.0;
            }
            Break::GeneratorHysteresis => {
                if !state.generator_on
                    && observation.soc_percent.0 > config.generator_start_soc.value.0
                {
                    command.generator_on = true;
                }
            }
            Break::ShedOrder => {
                command.shed_mask = 0b010;
            }
        }
        command
    }
}

fn assert_witness_shape(err: &Witness, invariant: &str) {
    assert_eq!(err.invariant, invariant);
    assert!(!err.detail.is_empty(), "witness detail must be concrete");
}

#[test]
fn negative_never_sheds_critical_is_rejected() {
    let err = check_invariant(Invariant::NeverShedsCritical, &Mutant(Break::CriticalShed))
        .expect_err("mutant must be rejected");
    assert_witness_shape(&err, "dispatch_never_sheds_critical");
    assert!(err.detail.contains("shed_mask"), "{}", err.detail);
    assert!(err.detail.contains("critical"), "{}", err.detail);
    assert!(err.observation.load_kw.0 <= err.config.critical_load_kw.value.0);
    assert_ne!(err.command.shed_mask, 0);
}

#[test]
fn negative_overload_alarm_is_rejected() {
    let err = check_invariant(Invariant::NeverShedsCritical, &Mutant(Break::OverloadAlarm))
        .expect_err("mutant must be rejected");
    assert_witness_shape(&err, "dispatch_never_sheds_critical");
    assert!(err.detail.contains("overload_alarm"), "{}", err.detail);
    let expected =
        err.observation.load_kw.0 > err.observation.solar_kw.0 + err.config.discharge_limit_kw();
    assert!(expected, "witness must show an overload condition");
    assert!(!err.command.overload_alarm);
}

#[test]
fn negative_config_dependent_violation_is_rejected() {
    let err = check_invariant(
        Invariant::NeverShedsCritical,
        &Mutant(Break::ConfigDependentOverloadAlarm),
    )
    .expect_err("multi-field config-dependent mutant must be rejected");
    assert_witness_shape(&err, "dispatch_never_sheds_critical");
    assert!(err.detail.contains("overload_alarm"), "{}", err.detail);
    let discharge_limit = err.config.discharge_limit_kw();
    assert!(
        err.config.critical_load_kw.value.0 > discharge_limit + 1e-9,
        "witness config should satisfy K > discharge limit: K={} D={discharge_limit}",
        err.config.critical_load_kw.value.0
    );
    assert!(
        discharge_limit > 6.25,
        "witness config should satisfy discharge limit > 6.25: D={discharge_limit}"
    );
    assert!(!err.command.overload_alarm);
}

#[test]
fn negative_power_limits_are_rejected() {
    let err = check_invariant(Invariant::PowerWithinLimits, &Mutant(Break::PowerLimit))
        .expect_err("mutant must be rejected");
    assert_witness_shape(&err, "dispatch_power_within_limits");
    assert!(err.detail.contains("charge"), "{}", err.detail);
    assert!(err.detail.contains("exceeds limit"), "{}", err.detail);
    assert_eq!(err.command.battery_power_kw, 10_000.0);
    assert!(err.command.charge_kw() > err.config.charge_limit_kw());
}

#[test]
fn negative_soc_bounds_are_rejected() {
    let err = check_invariant(Invariant::SocBounds, &Mutant(Break::SocBounds))
        .expect_err("mutant must be rejected");
    assert_witness_shape(&err, "dispatch_soc_bounds");
    assert!(err.detail.contains("projected SOC"), "{}", err.detail);
    assert!(err.detail.contains("-1"), "{}", err.detail);
    assert_eq!(err.command.projected_soc_percent, -1.0);
}

#[test]
fn negative_generator_hysteresis_is_rejected() {
    let err = check_invariant(
        Invariant::GeneratorHysteresis,
        &Mutant(Break::GeneratorHysteresis),
    )
    .expect_err("mutant must be rejected");
    assert_witness_shape(&err, "generator_hysteresis");
    assert!(
        err.detail.contains("generator started") || err.detail.contains("minimum off time"),
        "{}",
        err.detail
    );
    assert!(!err.state.generator_on);
    assert!(err.command.generator_on);
    assert!(err.observation.soc_percent.0 > err.config.generator_start_soc.value.0);
}

#[test]
fn negative_shed_order_is_rejected() {
    let err = check_invariant(Invariant::ShedOrder, &Mutant(Break::ShedOrder))
        .expect_err("mutant must be rejected");
    assert_witness_shape(&err, "shed_order");
    assert!(err.detail.contains("shed mask"), "{}", err.detail);
    assert!(err.detail.contains("not a prefix"), "{}", err.detail);
    assert_eq!(err.command.shed_mask, 0b010);
}

#[test]
fn cli_reports_nonzero_exit_and_counterexample_witness() {
    let args = vec!["dispatch_never_sheds_critical".to_string()];
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = run_cli_with_model(
        &args,
        &Mutant(Break::OverloadAlarm),
        &mut stdout,
        &mut stderr,
    );
    assert_eq!(code, 1);
    assert!(stdout.is_empty());
    let stderr = String::from_utf8(stderr).expect("stderr utf8");
    assert!(
        stderr.contains("dispatch_never_sheds_critical violated:"),
        "{stderr}"
    );
    assert!(stderr.contains("overload_alarm"), "{stderr}");
    assert!(stderr.contains("state="), "{stderr}");
    assert!(stderr.contains("observation="), "{stderr}");
    assert!(stderr.contains("config="), "{stderr}");
    assert!(stderr.contains("command="), "{stderr}");
}
