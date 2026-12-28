#![forbid(unsafe_code)]
//! Deterministic islanded solar microgrid controller.
//!
//! The controller is a pure function of [`State`], [`Observation`], and
//! [`ControllerConfig`]. Configuration fields are built from
//! [`decided::Decided`] values so call sites cannot silently bypass the
//! decision records. Numeric unit types declare their admissible ranges once
//! through [`Admissible`]; proof harnesses read those same constants.

use decided::Decided;

/// Admissible numeric range for a unit type.
///
/// The constants are the single source of truth for proof harnesses and range
/// validation. A value outside `MIN..=MAX` is not an admissible input.
pub trait Admissible {
    /// Inclusive lower bound.
    const MIN: f64;
    /// Inclusive upper bound.
    const MAX: f64;
}

macro_rules! unit_type {
    ($name:ident, $docs:literal, $min:expr, $max:expr) => {
        #[doc = $docs]
        #[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
        pub struct $name(pub f64);

        impl $name {
            /// Construct the unit from a raw number.
            #[must_use]
            pub const fn new(value: f64) -> Self {
                Self(value)
            }

            /// Return the raw numeric value.
            #[must_use]
            pub const fn value(self) -> f64 {
                self.0
            }
        }

        impl Admissible for $name {
            const MIN: f64 = $min;
            const MAX: f64 = $max;
        }
    };
}

unit_type!(
    Percent,
    "State of charge or reserve floor in percent.",
    0.0,
    100.0
);
unit_type!(Kw, "Real power in kilowatts.", 0.0, 100.0);
unit_type!(Kwh, "Energy in kilowatt-hours.", 0.0, 100.0);
unit_type!(
    KwhPerKwp,
    "Yield in kilowatt-hours per kilowatt-peak.",
    0.0,
    20.0
);
unit_type!(Celsius, "Temperature in degrees Celsius.", -20.0, 60.0);
unit_type!(
    Kva,
    "Apparent power rating in kilovolt-amperes.",
    0.0,
    150.0
);
unit_type!(Cr, "Battery C-rate.", 0.0, 1.0);
unit_type!(Hours, "Duration in hours.", 0.0, 168.0);
unit_type!(Minutes, "Duration in minutes.", 0.0, 1440.0);
unit_type!(Seconds, "Duration in seconds.", 0.0, 86_400.0);

/// Noncritical load classes in declared shedding priority order.
///
/// The least critical class is shed first. Critical load is never in this
/// list and is never shed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadClass {
    /// Optional convenience load, shed first.
    Optional,
    /// Deferrable load, shed second.
    Deferrable,
    /// Essential noncritical load, shed last.
    Essential,
}

/// Declared shedding priority, least critical first.
pub const SHED_PRIORITY: [LoadClass; 3] = [
    LoadClass::Optional,
    LoadClass::Deferrable,
    LoadClass::Essential,
];

/// Bit set in [`Command::shed_mask`] for every noncritical class.
pub const ALL_NONCRITICAL_SHED: u8 = (1 << SHED_PRIORITY.len()) - 1;

/// Configuration assembled from recorded decisions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControllerConfig {
    pub battery_capacity_kwh: Decided<Kwh>,
    pub battery_reserve_floor: Decided<Percent>,
    pub charge_rate_limit: Decided<Cr>,
    pub discharge_rate_limit: Decided<Cr>,
    pub inverter_efficiency: Decided<f64>,
    pub wiring_efficiency: Decided<f64>,
    pub inverter_margin: Decided<f64>,
    pub peak_load_kw: Decided<Kw>,
    pub critical_load_kw: Decided<Kw>,
    pub nightly_load_kwh: Decided<Kwh>,
    pub max_expected_outage_hours: Decided<Hours>,
    pub winter_yield_floor: Decided<KwhPerKwp>,
    pub site_solar_yield: Decided<KwhPerKwp>,
    pub generator_start_soc: Decided<Percent>,
    pub generator_min_runtime_min: Decided<Minutes>,
    pub generator_min_off_time_min: Decided<Minutes>,
    pub pv_sizing_margin: Decided<f64>,
    pub logging_interval: Decided<Seconds>,
}

impl Default for ControllerConfig {
    fn default() -> Self {
        Self {
            battery_capacity_kwh: Decided::new(Kwh(20.0)),
            battery_reserve_floor: Decided::new(Percent(20.0)),
            charge_rate_limit: Decided::new(Cr(0.3)),
            discharge_rate_limit: Decided::new(Cr(0.5)),
            inverter_efficiency: Decided::new(0.92),
            wiring_efficiency: Decided::new(0.95),
            inverter_margin: Decided::new(1.25),
            peak_load_kw: Decided::new(Kw(5.0)),
            critical_load_kw: Decided::new(Kw(0.8)),
            nightly_load_kwh: Decided::new(Kwh(4.5)),
            max_expected_outage_hours: Decided::new(Hours(48.0)),
            winter_yield_floor: Decided::new(KwhPerKwp(2.5)),
            site_solar_yield: Decided::new(KwhPerKwp(4.2)),
            generator_start_soc: Decided::new(Percent(25.0)),
            generator_min_runtime_min: Decided::new(Minutes(30.0)),
            generator_min_off_time_min: Decided::new(Minutes(30.0)),
            pv_sizing_margin: Decided::new(1.2),
            logging_interval: Decided::new(Seconds(60.0)),
        }
    }
}

impl ControllerConfig {
    /// Usable battery energy between the reserve floor and full charge.
    #[must_use]
    pub fn usable_battery_kwh(&self) -> f64 {
        let capacity = self.battery_capacity_kwh.value.0;
        let reserve = self.battery_reserve_floor.value.0;
        capacity
            * (1.0 - reserve / 100.0)
            * self.inverter_efficiency.value
            * self.wiring_efficiency.value
    }

    /// Maximum battery charge power in kW from capacity and charge C-rate.
    #[must_use]
    pub fn max_charge_kw(&self) -> f64 {
        self.battery_capacity_kwh.value.0 * self.charge_rate_limit.value.0
    }

    /// Maximum battery discharge power in kW from capacity and discharge C-rate.
    #[must_use]
    pub fn max_discharge_kw(&self) -> f64 {
        self.battery_capacity_kwh.value.0 * self.discharge_rate_limit.value.0
    }

    /// Required inverter apparent power rating in kVA.
    #[must_use]
    pub fn required_inverter_kva(&self) -> f64 {
        self.peak_load_kw.value.0 * self.inverter_margin.value
    }

    /// Required PV array size in kWp from nightly load, site yield, and margin.
    #[must_use]
    pub fn required_pv_kwp(&self) -> f64 {
        let yield_floor = self.site_solar_yield.value.0;
        if yield_floor <= 0.0 {
            0.0
        } else {
            self.nightly_load_kwh.value.0 / yield_floor * self.pv_sizing_margin.value
        }
    }

    /// Effective charge power limit after both C-rate and inverter rating.
    #[must_use]
    pub fn charge_limit_kw(&self) -> f64 {
        self.max_charge_kw().min(self.required_inverter_kva())
    }

    /// Effective discharge power limit after both C-rate and inverter rating.
    #[must_use]
    pub fn discharge_limit_kw(&self) -> f64 {
        self.max_discharge_kw().min(self.required_inverter_kva())
    }

    /// Generator stop threshold, above the start threshold for hysteresis.
    #[must_use]
    pub fn generator_stop_soc(&self) -> f64 {
        (self.generator_start_soc.value.0 + 20.0).min(100.0)
    }
}

/// Controller state carried between dispatch steps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct State {
    /// Whether the generator is currently running.
    pub generator_on: bool,
    /// Minutes the generator has been running in its current on period.
    pub generator_runtime_min: f64,
    /// Minutes the generator has been off in its current off period.
    pub generator_off_min: f64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            generator_on: false,
            generator_runtime_min: 0.0,
            generator_off_min: 60.0,
        }
    }
}

/// Sensor observation supplied to one dispatch step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Observation {
    pub soc_percent: Percent,
    pub load_kw: Kw,
    pub solar_kw: Kw,
    pub battery_temperature_c: Celsius,
}

impl Default for Observation {
    fn default() -> Self {
        Self {
            soc_percent: Percent(80.0),
            load_kw: Kw(1.0),
            solar_kw: Kw(0.5),
            battery_temperature_c: Celsius(25.0),
        }
    }
}

/// Command emitted by [`dispatch`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Command {
    /// Signed battery power in kW: positive charges, negative discharges.
    pub battery_power_kw: f64,
    /// Whether the generator should run during the next step.
    pub generator_on: bool,
    /// Bitmask of shed noncritical classes in [`SHED_PRIORITY`] order.
    pub shed_mask: u8,
    /// Overload is surfaced as an alarm rather than shedding critical load.
    pub overload_alarm: bool,
    /// True when the reserve floor is violated and only critical load is served.
    pub emergency: bool,
    /// SOC at the end of a step of config.logging_interval, clamped to 0..=100.
    pub projected_soc_percent: f64,
}

impl Command {
    /// Number of shed noncritical classes if the mask is a valid prefix.
    #[must_use]
    pub fn shed_stage(&self) -> Option<u8> {
        if self.shed_mask > ALL_NONCRITICAL_SHED {
            return None;
        }
        let stages = self.shed_mask.count_ones();
        let prefix = (1u8.checked_shl(stages).unwrap_or(0)).wrapping_sub(1);
        if self.shed_mask == prefix {
            Some(stages as u8)
        } else {
            None
        }
    }

    /// Charge power magnitude in kW.
    #[must_use]
    pub fn charge_kw(&self) -> f64 {
        self.battery_power_kw.max(0.0)
    }

    /// Discharge power magnitude in kW.
    #[must_use]
    pub fn discharge_kw(&self) -> f64 {
        (-self.battery_power_kw).max(0.0)
    }
}

/// Decide the generator next state from SOC and hysteresis timers.
fn generator_next(state: &State, soc: f64, config: &ControllerConfig) -> bool {
    let start_soc = config.generator_start_soc.value.0;
    let stop_soc = config.generator_stop_soc();
    let min_runtime = config.generator_min_runtime_min.value.0;
    let min_off_time = config.generator_min_off_time_min.value.0;

    if state.generator_on {
        if state.generator_runtime_min < min_runtime {
            true
        } else {
            soc < stop_soc
        }
    } else if state.generator_off_min < min_off_time {
        false
    } else {
        soc <= start_soc
    }
}

/// Pure deterministic dispatch step.
///
/// `dispatch` serves critical load during a reserve violation, sheds
/// noncritical load in declared priority order, clamps battery power to the
/// C-rate and inverter limits, and enforces generator hysteresis timers.
#[must_use]
pub fn dispatch(state: &State, observation: &Observation, config: &ControllerConfig) -> Command {
    let soc = observation.soc_percent.0;
    let load = observation.load_kw.0;
    let solar = observation.solar_kw.0;
    let capacity = config.battery_capacity_kwh.value.0;
    let reserve = config.battery_reserve_floor.value.0;
    let critical = config.critical_load_kw.value.0;
    let charge_limit = config.charge_limit_kw();
    let discharge_limit = config.discharge_limit_kw();
    let dt_hours = (config.logging_interval.value.0 / 3600.0).max(0.0);

    let emergency = soc <= reserve;

    let generator_on = generator_next(state, soc, config);

    let stage = if emergency {
        if load > critical {
            SHED_PRIORITY.len() as u8
        } else {
            0
        }
    } else if load <= critical {
        0
    } else {
        let supply_without_shedding = solar + discharge_limit;
        if load <= supply_without_shedding {
            0
        } else {
            let noncritical = load - critical;
            let ratio = (load - supply_without_shedding) / noncritical.max(f64::EPSILON);
            (ratio * SHED_PRIORITY.len() as f64)
                .ceil()
                .clamp(1.0, SHED_PRIORITY.len() as f64) as u8
        }
    };
    let shed_mask = (1u8 << stage) - 1;

    let served_load = if emergency { load.min(critical) } else { load };
    let net = served_load - solar;

    let mut charge = 0.0_f64;
    let mut discharge = 0.0_f64;
    if net > 0.0 {
        let mut d = net.min(discharge_limit);
        if dt_hours > 0.0 && capacity > 0.0 {
            let available_energy = if emergency {
                (soc / 100.0).max(0.0) * capacity
            } else {
                ((soc - reserve) / 100.0).max(0.0) * capacity
            };
            d = d.min(available_energy / dt_hours);
        } else {
            d = 0.0;
        }
        discharge = d.max(0.0);
    } else if net < 0.0 {
        let surplus = -net;
        let mut c = surplus.min(charge_limit);
        if dt_hours > 0.0 && capacity > 0.0 {
            let room_energy = ((100.0 - soc).max(0.0) / 100.0) * capacity;
            c = c.min(room_energy / dt_hours);
        } else {
            c = 0.0;
        }
        charge = c.max(0.0);
    }

    let battery_power_kw = charge - discharge;
    let projected_soc_percent = if capacity > 0.0 && dt_hours > 0.0 {
        (soc + battery_power_kw * dt_hours / capacity * 100.0).clamp(0.0, 100.0)
    } else {
        soc.clamp(0.0, 100.0)
    };

    let overload_alarm = load > solar + discharge_limit;

    Command {
        battery_power_kw,
        generator_on,
        shed_mask,
        overload_alarm,
        emergency,
        projected_soc_percent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> ControllerConfig {
        ControllerConfig {
            battery_capacity_kwh: Decided::new(Kwh(20.0)),
            battery_reserve_floor: Decided::new(Percent(20.0)),
            charge_rate_limit: Decided::new(Cr(0.3)),
            discharge_rate_limit: Decided::new(Cr(0.5)),
            inverter_efficiency: Decided::new(0.92),
            wiring_efficiency: Decided::new(0.95),
            inverter_margin: Decided::new(1.25),
            peak_load_kw: Decided::new(Kw(5.0)),
            critical_load_kw: Decided::new(Kw(0.8)),
            nightly_load_kwh: Decided::new(Kwh(4.5)),
            max_expected_outage_hours: Decided::new(Hours(48.0)),
            winter_yield_floor: Decided::new(KwhPerKwp(2.5)),
            site_solar_yield: Decided::new(KwhPerKwp(4.2)),
            generator_start_soc: Decided::new(Percent(25.0)),
            generator_min_runtime_min: Decided::new(Minutes(30.0)),
            generator_min_off_time_min: Decided::new(Minutes(30.0)),
            pv_sizing_margin: Decided::new(1.2),
            logging_interval: Decided::new(Seconds(60.0)),
        }
    }

    fn obs(soc: f64, load: f64, solar: f64) -> Observation {
        Observation {
            soc_percent: Percent(soc),
            load_kw: Kw(load),
            solar_kw: Kw(solar),
            battery_temperature_c: Celsius(25.0),
        }
    }

    #[test]
    fn admissible_bounds_declared_once() {
        assert_eq!(<Percent as Admissible>::MIN, 0.0);
        assert_eq!(<Percent as Admissible>::MAX, 100.0);
        assert_eq!(<Cr as Admissible>::MAX, 1.0);
        assert_eq!(<Minutes as Admissible>::MAX, 1440.0);
    }

    #[test]
    fn derived_values_match_baseline_formulas() {
        let cfg = config();
        assert!((cfg.usable_battery_kwh() - 20.0 * 0.8 * 0.92 * 0.95).abs() < 1e-12);
        assert!((cfg.max_charge_kw() - 6.0).abs() < 1e-12);
        assert!((cfg.max_discharge_kw() - 10.0).abs() < 1e-12);
        assert!((cfg.required_inverter_kva() - 6.25).abs() < 1e-12);
        assert!((cfg.required_pv_kwp() - 4.5 / 4.2 * 1.2).abs() < 1e-12);
        assert!((cfg.generator_stop_soc() - 45.0).abs() < 1e-12);
    }

    #[test]
    fn deterministic_and_pure() {
        let cfg = config();
        let state = State::default();
        let observation = obs(70.0, 2.0, 0.5);
        let a = dispatch(&state, &observation, &cfg);
        let b = dispatch(&state, &observation, &cfg);
        assert_eq!(a, b);
        assert_eq!(state, State::default());
        assert_eq!(observation, obs(70.0, 2.0, 0.5));
    }

    #[test]
    fn critical_load_at_and_below_boundary_is_never_shed() {
        let cfg = config();
        let state = State::default();
        for load in [0.0, 0.4, 0.8] {
            let cmd = dispatch(&state, &obs(10.0, load, 0.0), &cfg);
            assert_eq!(cmd.shed_mask, 0, "load {load} <= critical must not shed");
            assert!(cmd.emergency);
        }
    }

    #[test]
    fn normal_overload_sheds_in_priority_prefixes() {
        let cfg = config();
        let state = State::default();
        let cmd = dispatch(&state, &obs(80.0, 20.0, 0.0), &cfg);
        assert_eq!(cmd.shed_stage(), Some(3));
        assert_eq!(cmd.shed_mask, ALL_NONCRITICAL_SHED);
        assert!(cmd.overload_alarm);

        let cmd = dispatch(&state, &obs(80.0, 7.0, 0.0), &cfg);
        assert_eq!(cmd.shed_stage(), Some(1));
        assert_eq!(cmd.shed_mask, 0b001);
        assert!(cmd.overload_alarm);
    }

    #[test]
    fn emergency_serves_only_critical_load_and_preserves_soc_bounds() {
        let cfg = config();
        let state = State::default();
        let cmd = dispatch(&state, &obs(20.0, 5.0, 0.0), &cfg);
        assert!(cmd.emergency);
        assert_eq!(cmd.shed_mask, ALL_NONCRITICAL_SHED);
        assert!(cmd.projected_soc_percent >= 0.0);
        assert!(cmd.projected_soc_percent <= 100.0);

        let empty = dispatch(&state, &obs(0.0, 5.0, 0.0), &cfg);
        assert!(empty.emergency);
        assert_eq!(empty.battery_power_kw, 0.0);
        assert_eq!(empty.projected_soc_percent, 0.0);
    }

    #[test]
    fn generator_hysteresis_and_timers() {
        let cfg = config();
        let observation = obs(25.0, 1.0, 0.0);

        // At the start boundary with enough off time, generator starts.
        let start = State {
            generator_on: false,
            generator_runtime_min: 0.0,
            generator_off_min: 30.0,
        };
        assert!(dispatch(&start, &observation, &cfg).generator_on);

        // Above start threshold it stays off.
        let above = dispatch(&start, &obs(25.1, 1.0, 0.0), &cfg);
        assert!(!above.generator_on);

        // Minimum off-time prevents starting even at low SOC.
        let too_soon = State {
            generator_on: false,
            generator_runtime_min: 0.0,
            generator_off_min: 29.9,
        };
        assert!(!dispatch(&too_soon, &obs(10.0, 1.0, 0.0), &cfg).generator_on);

        // Minimum runtime prevents stopping even at high SOC.
        let running = State {
            generator_on: true,
            generator_runtime_min: 29.9,
            generator_off_min: 0.0,
        };
        assert!(dispatch(&running, &obs(99.0, 1.0, 0.0), &cfg).generator_on);

        // After minimum runtime and above stop threshold, it stops.
        let ready_to_stop = State {
            generator_on: true,
            generator_runtime_min: 30.0,
            generator_off_min: 0.0,
        };
        assert!(!dispatch(&ready_to_stop, &obs(45.0, 1.0, 0.0), &cfg).generator_on);
    }

    #[test]
    fn power_is_clamped_to_limits_and_inverter_rating() {
        let cfg = config();
        // Large solar surplus is clamped to charge limit (6 kW < 6.25 kVA).
        let charge = dispatch(&State::default(), &obs(50.0, 0.0, 50.0), &cfg);
        assert!(charge.battery_power_kw > 0.0);
        assert!(charge.battery_power_kw <= cfg.charge_limit_kw() + 1e-12);
        assert!(charge.battery_power_kw <= cfg.required_inverter_kva() + 1e-12);

        // Large load is clamped to discharge limit (10 kW, then inverter 6.25 kVA).
        let discharge = dispatch(&State::default(), &obs(80.0, 50.0, 0.0), &cfg);
        assert!(discharge.battery_power_kw < 0.0);
        assert!(discharge.discharge_kw() <= cfg.max_discharge_kw() + 1e-12);
        assert!(discharge.discharge_kw() <= cfg.required_inverter_kva() + 1e-12);
    }

    #[test]
    fn discharging_stays_above_reserve_outside_emergency() {
        let cfg = config();
        let cmd = dispatch(&State::default(), &obs(21.0, 5.0, 0.0), &cfg);
        assert!(!cmd.emergency);
        assert!(cmd.projected_soc_percent >= 20.0 - 1e-9);
    }

    #[test]
    fn charging_stays_below_full_soc() {
        let cfg = config();
        let cmd = dispatch(&State::default(), &obs(99.0, 0.0, 50.0), &cfg);
        assert!(cmd.battery_power_kw >= 0.0);
        assert!(cmd.projected_soc_percent <= 100.0);
    }
}
