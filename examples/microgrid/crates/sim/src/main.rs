//! Deterministic seed-42 evidence simulator for the microgrid example.
//!
//! Running the binary writes headered CSV evidence files. The default output
//! directory is `examples/microgrid/evidence`; `--out <dir>` overrides it for
//! drills and tests.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Fixed default seed from the microgrid specification.
pub const DEFAULT_SEED: u64 = 42;

/// Number of hourly samples in a baseline evidence run (seven days).
pub const DEFAULT_HOURS: usize = 24 * 7;

/// Supported deterministic scenarios.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    Baseline,
    Spike,
    LongOutage,
    Heatwave,
    PilotReady,
}

impl Scenario {
    /// Parse a scenario name from the command line.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "baseline" => Some(Self::Baseline),
            "spike" => Some(Self::Spike),
            "long-outage" | "long_outage" => Some(Self::LongOutage),
            "heatwave" => Some(Self::Heatwave),
            "pilot-ready" | "pilot_ready" => Some(Self::PilotReady),
            _ => None,
        }
    }

    /// Stable scenario label written into messages and file names.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Baseline => "baseline",
            Self::Spike => "spike",
            Self::LongOutage => "long-outage",
            Self::Heatwave => "heatwave",
            Self::PilotReady => "pilot-ready",
        }
    }
}

/// Deterministic linear-congruential generator.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9e37_79b9_7f4a_7c15)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }

    /// Uniform pseudo-random value in `[0, 1)`.
    fn next_unit(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) / ((1u64 << 53) as f64)
    }

    /// Uniform pseudo-random value in `[lo, hi)`.
    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.next_unit()
    }
}

/// Options for one simulator run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SimOptions {
    pub out_dir: PathBuf,
    pub seed: u64,
    pub scenario: Scenario,
    pub hours: usize,
}

impl SimOptions {
    /// Default options for a scenario, writing under `examples/microgrid/evidence`.
    pub fn for_scenario(scenario: Scenario) -> Self {
        Self {
            out_dir: default_evidence_dir(),
            seed: DEFAULT_SEED,
            scenario,
            hours: DEFAULT_HOURS,
        }
    }
}

/// Default output root under `examples/microgrid/evidence`.
pub fn default_evidence_dir() -> PathBuf {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest_dir.ancestors().nth(2).map_or_else(
        || manifest_dir.join("evidence"),
        |root| root.join("evidence"),
    )
}

fn timestamp(hour: usize) -> String {
    let day = 1 + hour / 24;
    let h = hour % 24;
    format!("2027-01-{day:02}T{h:02}:00:00Z")
}

fn write_csv(path: &Path, header: &str, rows: impl IntoIterator<Item = String>) -> io::Result<()> {
    let mut text = String::from(header);
    text.push('\n');
    for row in rows {
        text.push_str(&row);
        text.push('\n');
    }
    fs::write(path, text)
}

/// Generate all microgrid evidence CSV files into the configured output root.
pub fn run_sim(options: &SimOptions) -> io::Result<()> {
    fs::create_dir_all(&options.out_dir)?;
    let mut rng = Rng::new(options.seed);

    let mut load_rows = Vec::with_capacity(options.hours);
    let mut solar_rows = Vec::with_capacity(options.hours);
    let mut temp_rows = Vec::with_capacity(options.hours);

    for hour in 0..options.hours {
        let ts = timestamp(hour);
        let hour_of_day = (hour % 24) as f64;
        let diurnal = ((hour_of_day - 7.0) / 24.0 * std::f64::consts::TAU).sin();
        let mut load = 1.0 + 0.55 * diurnal + rng.range(-0.08, 0.08);
        if options.scenario == Scenario::Spike && hour == 72 {
            load += 12.0;
        }
        load = load.max(0.1);
        load_rows.push(format!("{ts},{load:.3}"));

        let daylight = ((hour_of_day - 12.0) / 12.0 * std::f64::consts::PI)
            .cos()
            .max(0.0);
        let cloud = rng.range(0.82, 1.0);
        let irradiance = daylight * 620.0 * cloud;
        let solar_kw = irradiance / 1000.0 * 4.2;
        solar_rows.push(format!("{ts},{irradiance:.2},{solar_kw:.3}"));

        let mut temperature = 22.0 + 3.0 * diurnal + rng.range(-0.2, 0.2);
        if options.scenario == Scenario::Heatwave {
            temperature += 28.0;
        }
        temp_rows.push(format!("{ts},{temperature:.2}"));
    }

    let outage_duration = if options.scenario == Scenario::LongOutage {
        72.0
    } else {
        6.0
    };
    let outage_rows = vec![format!("1,{},{}", timestamp(48), outage_duration)];

    write_csv(
        &options.out_dir.join("load.csv"),
        "timestamp,load_kw",
        load_rows,
    )?;
    write_csv(
        &options.out_dir.join("solar.csv"),
        "timestamp,irradiance_w_m2,solar_kw",
        solar_rows,
    )?;
    write_csv(
        &options.out_dir.join("outage.csv"),
        "event_id,start_timestamp,duration_hours",
        outage_rows,
    )?;
    write_csv(
        &options.out_dir.join("battery_temperature.csv"),
        "timestamp,temperature_c",
        temp_rows,
    )?;

    let mut critical_rows = Vec::new();
    let mut pilot_rows = Vec::new();
    if options.scenario == Scenario::PilotReady {
        for hour in 0..options.hours {
            let ts = timestamp(hour);
            let critical = 0.85 + rng.range(-0.02, 0.02);
            critical_rows.push(format!("{ts},{critical:.3}"));
            let daylight = (((hour % 24) as f64 - 12.0) / 12.0 * std::f64::consts::PI)
                .cos()
                .max(0.0);
            let irradiance = daylight * 610.0 + rng.range(-5.0, 5.0);
            pilot_rows.push(format!("{ts},{irradiance:.2}"));
        }
    }
    write_csv(
        &options.out_dir.join("critical_load_audit.csv"),
        "timestamp,critical_load_kw",
        critical_rows,
    )?;
    write_csv(
        &options.out_dir.join("pilot_irradiance.csv"),
        "timestamp,irradiance_w_m2",
        pilot_rows,
    )?;

    Ok(())
}

fn print_help() {
    println!(
        "microgrid-sim [--out <dir>] [--scenario baseline|spike|long-outage|heatwave|pilot-ready] [--seed <n>]"
    );
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<SimOptions, String> {
    let mut scenario = Scenario::Baseline;
    let mut out_dir = default_evidence_dir();
    let mut seed = DEFAULT_SEED;

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                print_help();
                std::process::exit(0);
            }
            "--out" | "--output-dir" => {
                let value = iter
                    .next()
                    .ok_or_else(|| format!("{arg} needs a directory"))?;
                out_dir = PathBuf::from(value);
            }
            "--scenario" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--scenario needs a name".to_string())?;
                scenario =
                    Scenario::parse(&value).ok_or_else(|| format!("unknown scenario: {value}"))?;
            }
            "--seed" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--seed needs a number".to_string())?;
                seed = value
                    .parse::<u64>()
                    .map_err(|_| format!("invalid seed: {value}"))?;
            }
            other if other.starts_with("--scenario=") => {
                let value = &other["--scenario=".len()..];
                scenario =
                    Scenario::parse(value).ok_or_else(|| format!("unknown scenario: {value}"))?;
            }
            other if other.starts_with("--out=") => {
                out_dir = PathBuf::from(&other["--out=".len()..]);
            }
            other if other.starts_with("--seed=") => {
                let value = &other["--seed=".len()..];
                seed = value
                    .parse::<u64>()
                    .map_err(|_| format!("invalid seed: {value}"))?;
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    Ok(SimOptions {
        out_dir,
        seed,
        scenario,
        hours: DEFAULT_HOURS,
    })
}

fn main() {
    let options = match parse_args(env::args().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("microgrid-sim: {error}");
            print_help();
            std::process::exit(2);
        }
    };

    if let Err(error) = run_sim(&options) {
        eprintln!("microgrid-sim: failed to write evidence: {error}");
        std::process::exit(1);
    }
    println!(
        "scenario={} seed={} out={}",
        options.scenario.as_str(),
        options.seed,
        options.out_dir.display()
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
        let dir = env::temp_dir().join(format!(
            "microgrid-sim-test-{}-{}-{}",
            std::process::id(),
            label,
            id
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn default_output_is_under_examples_microgrid_evidence() {
        let dir = default_evidence_dir();
        assert!(dir.ends_with(Path::new("examples/microgrid/evidence")));
    }

    #[test]
    fn writes_expected_files_and_headers() {
        let dir = temp_dir("headers");
        let options = SimOptions {
            out_dir: dir.clone(),
            seed: DEFAULT_SEED,
            scenario: Scenario::Baseline,
            hours: 24,
        };
        run_sim(&options).unwrap();
        assert_eq!(
            files(&dir),
            vec![
                "battery_temperature.csv",
                "critical_load_audit.csv",
                "load.csv",
                "outage.csv",
                "pilot_irradiance.csv",
                "solar.csv",
            ]
        );
        assert!(fs::read_to_string(dir.join("load.csv"))
            .unwrap()
            .starts_with("timestamp,load_kw\n"));
        assert!(fs::read_to_string(dir.join("solar.csv"))
            .unwrap()
            .starts_with("timestamp,irradiance_w_m2,solar_kw\n"));
        assert!(fs::read_to_string(dir.join("outage.csv"))
            .unwrap()
            .starts_with("event_id,start_timestamp,duration_hours\n"));
        assert!(fs::read_to_string(dir.join("battery_temperature.csv"))
            .unwrap()
            .starts_with("timestamp,temperature_c\n"));
        assert_eq!(
            fs::read_to_string(dir.join("critical_load_audit.csv")).unwrap(),
            "timestamp,critical_load_kw\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("pilot_irradiance.csv")).unwrap(),
            "timestamp,irradiance_w_m2\n"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn same_seed_is_byte_for_byte_deterministic() {
        let a = temp_dir("determinism-a");
        let b = temp_dir("determinism-b");
        for dir in [&a, &b] {
            run_sim(&SimOptions {
                out_dir: dir.clone(),
                seed: DEFAULT_SEED,
                scenario: Scenario::Baseline,
                hours: 72,
            })
            .unwrap();
        }
        for name in files(&a) {
            assert_eq!(
                fs::read(a.join(&name)).unwrap(),
                fs::read(b.join(&name)).unwrap(),
                "file {name} differs"
            );
        }
        let _ = fs::remove_dir_all(a);
        let _ = fs::remove_dir_all(b);
    }

    #[test]
    fn scenarios_produce_distinct_traces() {
        let base = temp_dir("base");
        let spike = temp_dir("spike");
        let outage = temp_dir("outage");
        let heatwave = temp_dir("heatwave");
        let pilot = temp_dir("pilot");
        for (dir, scenario) in [
            (&base, Scenario::Baseline),
            (&spike, Scenario::Spike),
            (&outage, Scenario::LongOutage),
            (&heatwave, Scenario::Heatwave),
            (&pilot, Scenario::PilotReady),
        ] {
            run_sim(&SimOptions {
                out_dir: dir.clone(),
                seed: DEFAULT_SEED,
                scenario,
                hours: 96,
            })
            .unwrap();
        }

        assert_ne!(
            fs::read(base.join("load.csv")).unwrap(),
            fs::read(spike.join("load.csv")).unwrap()
        );
        assert_ne!(
            fs::read(base.join("outage.csv")).unwrap(),
            fs::read(outage.join("outage.csv")).unwrap()
        );
        assert_ne!(
            fs::read(base.join("battery_temperature.csv")).unwrap(),
            fs::read(heatwave.join("battery_temperature.csv")).unwrap()
        );
        assert!(
            fs::read_to_string(pilot.join("critical_load_audit.csv"))
                .unwrap()
                .lines()
                .count()
                > 1
        );
        assert!(
            fs::read_to_string(pilot.join("pilot_irradiance.csv"))
                .unwrap()
                .lines()
                .count()
                > 1
        );

        for dir in [base, spike, outage, heatwave, pilot] {
            let _ = fs::remove_dir_all(dir);
        }
    }
}
