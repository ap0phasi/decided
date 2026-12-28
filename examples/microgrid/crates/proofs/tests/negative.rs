use microgrid_controller::{dispatch, Command, ControllerConfig, Observation, State};
use microgrid_proofs::{check_invariant, DispatchModel, Invariant};

#[derive(Clone, Copy)]
enum Break {
    CriticalShed,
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

#[test]
fn negative_never_sheds_critical_is_rejected() {
    let err = check_invariant(Invariant::NeverShedsCritical, &Mutant(Break::CriticalShed))
        .expect_err("mutant must be rejected");
    assert_eq!(err.invariant, "dispatch_never_sheds_critical");
}

#[test]
fn negative_power_limits_are_rejected() {
    let err = check_invariant(Invariant::PowerWithinLimits, &Mutant(Break::PowerLimit))
        .expect_err("mutant must be rejected");
    assert_eq!(err.invariant, "dispatch_power_within_limits");
}

#[test]
fn negative_soc_bounds_are_rejected() {
    let err = check_invariant(Invariant::SocBounds, &Mutant(Break::SocBounds))
        .expect_err("mutant must be rejected");
    assert_eq!(err.invariant, "dispatch_soc_bounds");
}

#[test]
fn negative_generator_hysteresis_is_rejected() {
    let err = check_invariant(
        Invariant::GeneratorHysteresis,
        &Mutant(Break::GeneratorHysteresis),
    )
    .expect_err("mutant must be rejected");
    assert_eq!(err.invariant, "generator_hysteresis");
}

#[test]
fn negative_shed_order_is_rejected() {
    let err = check_invariant(Invariant::ShedOrder, &Mutant(Break::ShedOrder))
        .expect_err("mutant must be rejected");
    assert_eq!(err.invariant, "shed_order");
}
