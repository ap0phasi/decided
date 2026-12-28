#![forbid(unsafe_code)]
//! Self-contained exhaustive invariant checker for the microgrid controller.
//!
//! Real-valued inputs are abstracted into threshold regions relative to the
//! configuration thresholds that the controller compares against, plus finite
//! timer and state regions. Each invariant quantifies over all representative
//! regions rather than sampled points, so a violation is reported with a
//! concrete counterexample witness.

use std::fmt;

use microgrid_controller::{
    dispatch, Admissible, Command, ControllerConfig, LoadClass, Observation, Percent, Seconds,
    State, ALL_NONCRITICAL_SHED, SHED_PRIORITY,
};

const EPS: f64 = 1e-9;

/// The five required invariant harness names.
pub const INVARIANT_NAMES: [&str; 5] = [
    "dispatch_never_sheds_critical",
    "dispatch_power_within_limits",
    "dispatch_soc_bounds",
    "generator_hysteresis",
    "shed_order",
];

/// Invariant identifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invariant {
    NeverShedsCritical,
    PowerWithinLimits,
    SocBounds,
    GeneratorHysteresis,
    ShedOrder,
}

impl Invariant {
    /// Parse one of the five harness names.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "dispatch_never_sheds_critical" => Some(Self::NeverShedsCritical),
            "dispatch_power_within_limits" => Some(Self::PowerWithinLimits),
            "dispatch_soc_bounds" => Some(Self::SocBounds),
            "generator_hysteresis" => Some(Self::GeneratorHysteresis),
            "shed_order" => Some(Self::ShedOrder),
            _ => None,
        }
    }

    /// Stable harness name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::NeverShedsCritical => "dispatch_never_sheds_critical",
            Self::PowerWithinLimits => "dispatch_power_within_limits",
            Self::SocBounds => "dispatch_soc_bounds",
            Self::GeneratorHysteresis => "generator_hysteresis",
            Self::ShedOrder => "shed_order",
        }
    }
}

/// Counterexample reported when an invariant is violated.
#[derive(Clone, Debug, PartialEq)]
pub struct Witness {
    pub invariant: String,
    pub detail: String,
    pub state: State,
    pub observation: Observation,
    pub config: ControllerConfig,
    pub command: Command,
}

impl fmt::Display for Witness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} violated: {} | state={:?} observation={:?} config={:?} command={:?}",
            self.invariant, self.detail, self.state, self.observation, self.config, self.command
        )
    }
}

impl std::error::Error for Witness {}

/// A dispatch implementation that can be checked by the invariant harnesses.
///
/// The real controller implements this trait directly. Tests inject deliberately
/// broken implementations to prove that each invariant rejects violations.
pub trait DispatchModel {
    fn dispatch(
        &self,
        state: &State,
        observation: &Observation,
        config: &ControllerConfig,
    ) -> Command;
}

/// The production microgrid controller wrapped for the proof harness.
#[derive(Clone, Copy, Debug, Default)]
pub struct RealController;

impl DispatchModel for RealController {
    fn dispatch(
        &self,
        state: &State,
        observation: &Observation,
        config: &ControllerConfig,
    ) -> Command {
        dispatch(state, observation, config)
    }
}

fn unique_sorted(mut values: Vec<f64>) -> Vec<f64> {
    values.retain(|value| value.is_finite());
    values.sort_by(|a, b| a.total_cmp(b));
    values.dedup_by(|a, b| (*a - *b).abs() <= EPS);
    values
}

/// Return one representative for every boundary point and open interval formed
/// by `thresholds` inside `[min, max]`.
///
/// For a controller that only branches on comparisons against thresholds, the
/// exact threshold points plus one midpoint in every bounded interval cover the
/// full threshold-region abstraction.
#[must_use]
pub fn threshold_regions(min: f64, max: f64, thresholds: &[f64]) -> Vec<f64> {
    let mut points = vec![min, max];
    for &threshold in thresholds {
        if threshold.is_finite() && threshold >= min && threshold <= max {
            points.push(threshold);
        }
    }
    let points = unique_sorted(points);
    let mut regions = Vec::with_capacity(points.len() * 2);
    for (i, point) in points.iter().enumerate() {
        regions.push(*point);
        if let Some(next) = points.get(i + 1) {
            if next > point {
                regions.push((point + next) / 2.0);
            }
        }
    }
    unique_sorted(regions)
}

fn state_domain(config: &ControllerConfig) -> Vec<State> {
    let min_runtime = config.generator_min_runtime_min.value.0;
    let min_off = config.generator_min_off_time_min.value.0;
    let timer_max = <microgrid_controller::Minutes as Admissible>::MAX;
    let timers = threshold_regions(0.0, timer_max, &[min_runtime, min_off]);
    let mut states = Vec::new();
    for on in [false, true] {
        for &runtime in &timers {
            for &off in &timers {
                states.push(State {
                    generator_on: on,
                    generator_runtime_min: runtime,
                    generator_off_min: off,
                });
            }
        }
    }
    states
}

fn observation_domain(config: &ControllerConfig) -> Vec<Observation> {
    let soc_min = <Percent as Admissible>::MIN;
    let soc_max = <Percent as Admissible>::MAX;
    let reserve = config.battery_reserve_floor.value.0;
    let start_soc = config.generator_start_soc.value.0;
    let stop_soc = config.generator_stop_soc();
    let critical = config.critical_load_kw.value.0;
    let peak = config.peak_load_kw.value.0;
    let discharge_limit = config.discharge_limit_kw();

    let soc_values = threshold_regions(
        soc_min,
        soc_max,
        &[reserve, start_soc, stop_soc, 0.0, 100.0],
    );

    let kw_max = <microgrid_controller::Kw as Admissible>::MAX;
    let solar_values = threshold_regions(
        0.0,
        kw_max,
        &[critical, peak, discharge_limit, solar_daylight_threshold()],
    );

    let mut observations = Vec::new();
    for &soc in &soc_values {
        for &solar in &solar_values {
            let load_thresholds = [
                critical,
                peak,
                solar,
                solar + discharge_limit,
                solar + critical,
            ];
            let load_values = threshold_regions(0.0, kw_max, &load_thresholds);
            for &load in &load_values {
                observations.push(Observation {
                    soc_percent: Percent(soc),
                    load_kw: microgrid_controller::Kw(load),
                    solar_kw: microgrid_controller::Kw(solar),
                    battery_temperature_c: microgrid_controller::Celsius(25.0),
                });
            }
        }
    }
    observations
}

fn solar_daylight_threshold() -> f64 {
    // Symbolic representative for typical daytime yield; branch thresholds are
    // the configuration and net-load thresholds above.
    4.2
}

fn config_variants() -> Vec<ControllerConfig> {
    let base = ControllerConfig::default();
    let mut variants = vec![base];

    let mut add = |mutate: &dyn Fn(&mut ControllerConfig)| {
        let mut config = base;
        mutate(&mut config);
        variants.push(config);
    };

    for value in [0.0, 0.8, 2.5, 5.0, 100.0] {
        add(&|c| c.critical_load_kw = decided::Decided::new(microgrid_controller::Kw(value)));
    }
    for value in [0.0, 20.0, 100.0] {
        add(&|c| {
            c.battery_reserve_floor = decided::Decided::new(microgrid_controller::Percent(value));
        });
    }
    for value in [0.0, 25.0, 100.0] {
        add(&|c| {
            c.generator_start_soc = decided::Decided::new(microgrid_controller::Percent(value));
        });
    }
    for value in [0.0, 20.0, <microgrid_controller::Kwh as Admissible>::MAX] {
        add(&|c| {
            c.battery_capacity_kwh = decided::Decided::new(microgrid_controller::Kwh(value));
        });
    }
    for value in [0.0, 0.3, 1.0] {
        add(&|c| c.charge_rate_limit = decided::Decided::new(microgrid_controller::Cr(value)));
    }
    for value in [0.0, 0.5, 1.0] {
        add(&|c| {
            c.discharge_rate_limit = decided::Decided::new(microgrid_controller::Cr(value));
        });
    }
    for value in [0.0, 1.25, 5.0] {
        add(&|c| c.inverter_margin = decided::Decided::new(value));
    }
    for value in [0.0, 5.0, <microgrid_controller::Kw as Admissible>::MAX] {
        add(&|c| c.peak_load_kw = decided::Decided::new(microgrid_controller::Kw(value)));
    }
    for value in [0.0, 60.0, 3600.0, <Seconds as Admissible>::MAX] {
        add(&|c| c.logging_interval = decided::Decided::new(Seconds(value)));
    }
    for value in [
        0.0,
        30.0,
        <microgrid_controller::Minutes as Admissible>::MAX,
    ] {
        add(&|c| {
            c.generator_min_runtime_min =
                decided::Decided::new(microgrid_controller::Minutes(value));
        });
    }
    for value in [
        0.0,
        30.0,
        <microgrid_controller::Minutes as Admissible>::MAX,
    ] {
        add(&|c| {
            c.generator_min_off_time_min =
                decided::Decided::new(microgrid_controller::Minutes(value));
        });
    }

    variants
}

fn fail(
    invariant: Invariant,
    detail: impl Into<String>,
    state: State,
    observation: Observation,
    config: ControllerConfig,
    command: Command,
) -> Witness {
    Witness {
        invariant: invariant.name().to_string(),
        detail: detail.into(),
        state,
        observation,
        config,
        command,
    }
}

/// Check one invariant over the threshold/timer abstraction for `model`.
///
/// # Errors
///
/// Returns the first counterexample [`Witness`] found.
pub fn check_invariant<M: DispatchModel>(
    invariant: Invariant,
    model: &M,
) -> Result<(), Box<Witness>> {
    let configs = config_variants();
    for config in &configs {
        let states = state_domain(config);
        let observations = observation_domain(config);
        for state in &states {
            for observation in &observations {
                let command = model.dispatch(state, observation, config);
                if let Some(detail) = violation(invariant, state, observation, config, &command) {
                    return Err(Box::new(fail(
                        invariant,
                        detail,
                        *state,
                        *observation,
                        *config,
                        command,
                    )));
                }
            }
        }
    }
    Ok(())
}

fn violation(
    invariant: Invariant,
    state: &State,
    observation: &Observation,
    config: &ControllerConfig,
    command: &Command,
) -> Option<String> {
    let soc = observation.soc_percent.0;
    let load = observation.load_kw.0;
    let solar = observation.solar_kw.0;
    let critical = config.critical_load_kw.value.0;
    let reserve = config.battery_reserve_floor.value.0;

    match invariant {
        Invariant::NeverShedsCritical => {
            if load <= critical && command.shed_mask != 0 {
                Some(format!(
                    "load {load} <= critical {critical} but shed_mask is {:#05b}",
                    command.shed_mask
                ))
            } else {
                None
            }
        }
        Invariant::PowerWithinLimits => {
            let charge_limit = config.charge_limit_kw();
            let discharge_limit = config.discharge_limit_kw();
            let inverter = config.required_inverter_kva();
            if !command.battery_power_kw.is_finite() {
                return Some("battery_power_kw is not finite".to_string());
            }
            if command.charge_kw() > charge_limit + EPS
                || command.charge_kw() > config.max_charge_kw() + EPS
                || command.charge_kw() > inverter + EPS
            {
                return Some(format!(
                    "charge {} exceeds limit {} (max_charge {}, inverter {})",
                    command.charge_kw(),
                    charge_limit,
                    config.max_charge_kw(),
                    inverter
                ));
            }
            if command.discharge_kw() > discharge_limit + EPS
                || command.discharge_kw() > config.max_discharge_kw() + EPS
                || command.discharge_kw() > inverter + EPS
            {
                return Some(format!(
                    "discharge {} exceeds limit {} (max_discharge {}, inverter {})",
                    command.discharge_kw(),
                    discharge_limit,
                    config.max_discharge_kw(),
                    inverter
                ));
            }
            None
        }
        Invariant::SocBounds => {
            let projected = command.projected_soc_percent;
            if !projected.is_finite() || !(0.0..=100.0).contains(&projected) {
                return Some(format!("projected SOC {projected} outside 0..=100"));
            }
            if !command.emergency && projected < reserve - EPS {
                return Some(format!(
                    "projected SOC {projected} below reserve {reserve} outside emergency path"
                ));
            }
            if command.emergency {
                if load > critical && command.shed_mask != ALL_NONCRITICAL_SHED {
                    return Some(format!(
                        "emergency path with load {load} > critical {critical} did not shed all noncritical load (mask {:#05b})",
                        command.shed_mask
                    ));
                }
                let critical_net = (critical.min(load) - solar).max(0.0);
                if command.discharge_kw() > critical_net + EPS {
                    return Some(format!(
                        "emergency path discharged {} kW for critical net load {critical_net} kW",
                        command.discharge_kw()
                    ));
                }
            }
            None
        }
        Invariant::GeneratorHysteresis => {
            let start_soc = config.generator_start_soc.value.0;
            let min_runtime = config.generator_min_runtime_min.value.0;
            let min_off = config.generator_min_off_time_min.value.0;
            let start = !state.generator_on && command.generator_on;
            let stop = state.generator_on && !command.generator_on;
            if start && soc > start_soc + EPS {
                return Some(format!(
                    "generator started at SOC {soc} above start threshold {start_soc}"
                ));
            }
            if start && state.generator_off_min < min_off - EPS {
                return Some(format!(
                    "generator started after off time {} below minimum {min_off}",
                    state.generator_off_min
                ));
            }
            if stop && state.generator_runtime_min < min_runtime - EPS {
                return Some(format!(
                    "generator stopped after runtime {} below minimum {min_runtime}",
                    state.generator_runtime_min
                ));
            }
            if state.generator_on
                && state.generator_runtime_min < min_runtime - EPS
                && !command.generator_on
            {
                return Some("generator stopped before minimum runtime".to_string());
            }
            if !state.generator_on
                && state.generator_off_min < min_off - EPS
                && command.generator_on
            {
                return Some("generator started before minimum off time".to_string());
            }
            None
        }
        Invariant::ShedOrder => {
            let Some(stage) = command.shed_stage() else {
                return Some(format!(
                    "shed mask {:#05b} is not a prefix of declared priority {:?}",
                    command.shed_mask, SHED_PRIORITY
                ));
            };
            if stage as usize > SHED_PRIORITY.len() {
                return Some(format!(
                    "shed stage {stage} exceeds noncritical priority length {}",
                    SHED_PRIORITY.len()
                ));
            }
            let expected_mask = (1u8 << stage) - 1;
            if command.shed_mask != expected_mask {
                return Some(format!(
                    "shed mask {:#05b} does not follow order {:?}",
                    command.shed_mask,
                    shed_classes_for_mask(command.shed_mask)
                ));
            }
            if load <= critical && command.shed_mask != 0 {
                return Some(format!(
                    "critical load {load} at or below {critical} was included in shed order"
                ));
            }
            if command.emergency && load > critical && command.shed_mask != ALL_NONCRITICAL_SHED {
                return Some("emergency did not shed all noncritical classes in order".to_string());
            }
            None
        }
    }
}

fn shed_classes_for_mask(mask: u8) -> Vec<LoadClass> {
    SHED_PRIORITY
        .iter()
        .enumerate()
        .filter(|(index, _)| mask & (1 << index) != 0)
        .map(|(_, class)| *class)
        .collect()
}

/// Check one named harness with the production controller.
///
/// # Errors
///
/// Returns a counterexample witness when the invariant does not hold.
pub fn check_named(name: &str, model: &RealController) -> Result<(), Box<Witness>> {
    let invariant = Invariant::parse(name).ok_or_else(|| {
        Box::new(Witness {
            invariant: name.to_string(),
            detail: "unknown invariant harness name".to_string(),
            state: State::default(),
            observation: Observation::default(),
            config: ControllerConfig::default(),
            command: dispatch(
                &State::default(),
                &Observation::default(),
                &ControllerConfig::default(),
            ),
        })
    })?;
    check_invariant(invariant, model)
}

/// Check all five invariants with the production controller.
///
/// # Errors
///
/// Returns the first counterexample witness found.
pub fn check_all(model: &RealController) -> Result<(), Box<Witness>> {
    for name in INVARIANT_NAMES {
        check_named(name, model)?;
    }
    Ok(())
}
