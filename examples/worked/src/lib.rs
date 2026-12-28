//! Worked Rust call sites for the Decided MVP examples.
//!
//! The IMU pipeline mirrors the `SPEC.md` code example: a function that depends
//! on judgments takes `Decided<T>`, and the `decided!` macro checks that the
//! matching wiki notes exist at compile time. The tank-planning module mirrors
//! the SPEC open-decision example, using `open!` for `contact_time` and
//! `derive!` for `tank_volume` so the source scanner records their data-flow
//! edges on every CLI run.

pub mod imu {
    use decided::{decided, Decided};

    /// Frequency in hertz.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Hertz(pub f64);

    /// Queue overload policy.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Overload {
        /// Drop the oldest sample when the queue is full.
        DropOldest,
    }

    /// Stand-in for a verified low-pass filter component.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct LowPass {
        /// Configured cutoff.
        pub cutoff: Hertz,
    }

    impl LowPass {
        /// Create a filter for a decided cutoff.
        #[must_use]
        pub const fn new(cutoff: Hertz) -> Self {
            Self { cutoff }
        }
    }

    /// Stand-in for a verified bounded queue component.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Queue<const CAPACITY: usize> {
        /// Configured overload policy.
        pub overload: Overload,
    }

    impl<const CAPACITY: usize> Queue<CAPACITY> {
        /// Create a queue with a decided overload policy.
        #[must_use]
        pub const fn new(overload: Overload) -> Self {
            Self { overload }
        }
    }

    /// Pipeline assembled from the two worked IMU decisions.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Pipeline {
        /// Verified filter component.
        pub filter: LowPass,
        /// Verified queue component.
        pub queue: Queue<1024>,
    }

    /// Build the pipeline from decided values, as shown in `SPEC.md`.
    #[must_use]
    pub fn imu_pipeline(cutoff: Decided<Hertz>, overload: Decided<Overload>) -> Pipeline {
        Pipeline {
            filter: LowPass::new(cutoff.value),
            queue: Queue::<1024>::new(overload.value),
        }
    }

    /// Worked call site using the `imu_cutoff` and `overload_drop_oldest` notes.
    #[must_use]
    pub fn example_pipeline() -> Pipeline {
        imu_pipeline(
            decided!("imu_cutoff", Hertz(40.0)),
            decided!("overload_drop_oldest", Overload::DropOldest),
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn worked_imu_pipeline_uses_spec_values() {
            let pipeline = example_pipeline();
            assert_eq!(pipeline.filter.cutoff, Hertz(40.0));
            assert_eq!(pipeline.queue.overload, Overload::DropOldest);
        }
    }
}

pub mod tank {
    use decided::{decided, derive, open, Decided, Open};

    /// Flow in litres per second.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct LitresPerSec(pub f64);

    /// Time in minutes.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Minutes(pub f64);

    /// Worked tank sizing helper (`360 m³` for the SPEC planning values).
    #[must_use]
    pub fn contact_volume(flow: LitresPerSec, time: Minutes, baffle: f64) -> f64 {
        flow.0 * time.0 * 60.0 / 1000.0 / baffle
    }

    /// Values produced by the worked planning call sites.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct PlanningValues {
        /// Decided peak flow.
        pub peak_flow: Decided<LitresPerSec>,
        /// Assumed open contact time.
        pub contact_time: Open<Minutes>,
        /// Decided baffle factor.
        pub baffle_factor: Decided<f64>,
        /// Derived tank volume.
        pub tank_volume: Decided<f64>,
    }

    /// Worked planning call sites for `peak_flow`, `contact_time`,
    /// `baffle_factor`, and `tank_volume`.
    #[must_use]
    // `derive!` requires a closure so the source scanner can resolve upstream
    // parameter bindings; a plain function path is not valid macro input.
    #[allow(clippy::redundant_closure)]
    pub fn planning_values() -> PlanningValues {
        let flow = decided!("peak_flow", LitresPerSec(100.0));
        let time = open!("contact_time", assume: Minutes(30.0));
        let baffle = decided!("baffle_factor", 0.5);
        let tank = derive!("tank_volume", |flow, time, baffle| contact_volume(
            flow, time, baffle
        ));

        PlanningValues {
            peak_flow: flow,
            contact_time: time,
            baffle_factor: baffle,
            tank_volume: tank,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn worked_planning_values_compute_spec_tank_volume() {
            let values = planning_values();
            assert_eq!(values.peak_flow.value, LitresPerSec(100.0));
            assert_eq!(values.contact_time.value, Minutes(30.0));
            assert_eq!(values.baffle_factor.value, 0.5);
            assert_eq!(values.tank_volume.value, 360.0);
        }
    }
}
