use std::sync::LazyLock;

use serde_json::{Value, json};
use toml_edit::DocumentMut;

use super::json::num;
use crate::capacity::cpus::{aggregate_cpus, reserved_cpus};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resources {
    pub cpus: f64,
    pub memory_mib: f64,
}

impl Resources {
    pub fn json(self) -> Value {
        json!({ "cpus": num(self.cpus), "memoryMiB": num(self.memory_mib) })
    }
}

static DEFAULTS: LazyLock<&DocumentMut> = LazyLock::new(|| north_base::platform::harness::document(north_base::platform::harness::DEFAULTS));

pub(super) fn default_number(name: &str) -> f64 {
    let value = &DEFAULTS[name]["value"];
    value.as_float().or_else(|| value.as_integer().map(|whole| whole as f64)).unwrap_or_else(|| panic!("harness/defaults.toml has no number for {name}"))
}

pub(super) fn default_strings(name: &str) -> Vec<String> {
    let value = &DEFAULTS[name]["value"];
    let list = value.as_array().unwrap_or_else(|| panic!("harness/defaults.toml has no list for {name}"));
    list.iter().map(|item| item.as_str().unwrap_or_else(|| panic!("harness/defaults.toml {name} holds a non-string")).to_owned()).collect()
}

pub const CLASS_NAMES: [&str; 9] = ["agent", "native", "moderate", "heavy", "exclusive", "gpu", "critical", "tom", "runtime"];
pub const GPU_BUSY_LIMIT_PERCENT: f64 = 85.0;
const LEARNED_MINIMUM_RUNS: usize = 3;

/// The CPUs a cgroup v2 `cpu.max` line ("QUOTA PERIOD") allows, or None for "max" or an unreadable line.
pub fn cpu_max_cpus(cpu_max: &str) -> Option<f64> {
    let mut fields = cpu_max.split_whitespace();
    let quota = fields.next()?.parse::<f64>().ok()?;
    let period = fields.next().map_or(Some(100_000.0), |period| period.parse::<f64>().ok())?;
    (quota > 0.0 && period > 0.0).then_some(quota / period)
}

pub fn grantable_maximum(profile: &str, cores: f64, slice_cpus: Option<f64>, memory_total_mib: f64) -> Resources {
    Resources { cpus: aggregate_cpus(profile, cores, slice_cpus), memory_mib: (memory_total_mib * 3.0 / 4.0).floor() }
}

/// A batch class's default memory, unmeasured on this host, cut to a quarter of the host so a small host whose memory is half free admits it.
pub fn declared_memory_ceiling(kind: &str, memory_total_mib: f64) -> Option<f64> {
    batch_class(kind).then(|| (memory_total_mib / 4.0).floor())
}

/// The request cut to what may be granted, with each cut field as `[requested, granted]`.
pub fn clamp_to_grantable(request: Resources, maximum: Resources) -> (Resources, Option<Value>) {
    let granted = Resources { cpus: request.cpus.min(maximum.cpus), memory_mib: request.memory_mib.min(maximum.memory_mib) };
    let mut clamped = serde_json::Map::new();
    if granted.cpus != request.cpus {
        clamped.insert("cpus".to_owned(), json!([num(request.cpus), num(granted.cpus)]));
    }
    if granted.memory_mib != request.memory_mib {
        clamped.insert("memoryMiB".to_owned(), json!([num(request.memory_mib), num(granted.memory_mib)]));
    }
    (granted, (!clamped.is_empty()).then_some(Value::Object(clamped)))
}

pub fn resource_class(kind: &str, cores: f64) -> Option<Resources> {
    let pair = if cores > 1.0 { 2.0 } else { 1.0 };
    let (cpus, memory_mib) = match kind {
        "agent" => (0.0, 768.0),
        "native" => (pair, 4096.0),
        "moderate" => (pair, 2048.0),
        "heavy" if cores < 8.0 => (cores, 8192.0),
        "heavy" => (if cores > 8.0 { 6.0 } else { 3.0 }, 8192.0),
        "gpu" => (1.0, 2048.0),
        "runtime" => (if cores > 8.0 { 10.0 } else { pair }, 8192.0),
        "critical" | "tom" if cores < 8.0 => (cores, 16384.0),
        "critical" | "tom" => (cores - reserved_cpus("attended", cores), 16384.0),
        "exclusive" => (cores, 16384.0),
        _ => return None,
    };
    Some(Resources { cpus, memory_mib })
}

pub fn landing_check(cores: f64) -> Resources {
    let critical = resource_class("critical", cores).unwrap_or(Resources { cpus: cores, memory_mib: 16384.0 });
    let heavy = resource_class("heavy", cores).map_or(critical.cpus, |heavy| heavy.cpus);
    Resources { cpus: critical.cpus.max(heavy), ..critical }
}

pub fn measured_request(kind: &str, cores: f64, memory_gib: Option<f64>, cpus: Option<f64>) -> Result<Resources, &'static str> {
    let mut resources = resource_class(kind, cores).ok_or("Unknown resource class")?;
    if let Some(memory_gib) = memory_gib {
        if !matches!(kind, "native" | "gpu") || memory_gib.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
            return Err("--memory-gib requires a positive native or gpu memory request");
        }
        resources.memory_mib = memory_gib * 1024.0;
    }
    if let Some(cpus) = cpus {
        if kind != "gpu" || !(cpus >= 1.0 && cpus.fract() == 0.0 && cpus <= cores) {
            return Err("--cpus requires a whole gpu CPU request between 1 and the host's cores");
        }
        resources.cpus = cpus;
    }
    Ok(resources)
}

pub fn batch_class(kind: &str) -> bool {
    matches!(kind, "moderate" | "heavy" | "exclusive" | "gpu" | "critical" | "tom" | "runtime")
}

pub fn maximum_seconds(kind: &str) -> u64 {
    if kind == "exclusive" { 900 } else { 3600 }
}

pub fn session_seconds(kind: &str) -> u64 {
    match kind {
        "exclusive" => 900,
        kind if batch_class(kind) => 1800,
        _ => 0,
    }
}

/// When the GPU first crossed the busy limit and how long it has stayed there.
pub fn gpu_busy_observation(now: f64, busy_percent: f64, since: Option<f64>) -> (Option<f64>, f64) {
    let since = (busy_percent >= GPU_BUSY_LIMIT_PERCENT).then(|| since.unwrap_or(now));
    (since, since.map_or(0.0, |since| (now - since).max(0.0) / 1000.0))
}

pub fn sized_class(gpu_share: f64, cpus: f64, memory_mib: f64) -> &'static str {
    if gpu_share >= 0.2 {
        "gpu"
    } else if cpus <= 2.0 && memory_mib <= 2048.0 {
        "moderate"
    } else {
        "heavy"
    }
}

/// The smallest value at or above which nine tenths of the values fall, or -1 for none.
pub fn p90(values: &[f64]) -> f64 {
    let mut best = -1.0;
    for &value in values {
        let below = values.iter().filter(|&&other| other <= value).count();
        if below * 10 >= values.len() * 9 && (best < 0.0 || value < best) {
            best = value;
        }
    }
    best
}

pub fn learned_minimum_runs() -> usize {
    LEARNED_MINIMUM_RUNS
}

pub fn memory_margin() -> f64 {
    default_number("capacity_memory_margin")
}

pub fn task_cap() -> u64 {
    default_number("capacity_task_cap") as u64
}

pub fn sizing_runs() -> usize {
    default_number("capacity_sizing_runs") as usize
}

pub fn quiet_idle_cores() -> f64 {
    default_number("quiet_idle_cores")
}

pub fn high_confidence_runs() -> usize {
    default_number("capacity_high_confidence_runs") as usize
}

/// What a declared class is charged once enough of its own runs measured it: a class whose scope CPUQuota is its declared CPUs is never charged more than that quota.
pub fn charged_resources(kind: &str, cores: f64, run_cores: &[f64], run_memory_mib: &[f64]) -> Option<Resources> {
    let declared = resource_class(kind, cores)?;
    let measured = |runs: &[f64]| runs.iter().copied().filter(|value| value.is_finite() && *value > 0.0).collect::<Vec<f64>>();
    let (run_cores, run_memory_mib) = (measured(run_cores), measured(run_memory_mib));
    if run_cores.len() < LEARNED_MINIMUM_RUNS || run_memory_mib.len() < LEARNED_MINIMUM_RUNS {
        return Some(declared);
    }
    let memory_mib = p90(&run_memory_mib) * memory_margin();
    match kind {
        "native" => Some(Resources { cpus: p90(&run_cores).min(declared.cpus * 1.5).max(1.0), memory_mib }),
        "heavy" => Some(Resources { cpus: declared.cpus, memory_mib }),
        "moderate" | "gpu" => Some(Resources { cpus: p90(&run_cores).min(declared.cpus).max(1.0), memory_mib }),
        "tom" | "critical" => Some(Resources { cpus: declared.cpus, memory_mib: memory_mib.min(declared.memory_mib) }),
        _ => Some(declared),
    }
}

/// What a heavy shape is charged once enough of its own runs all peaked below its declared cores: its highest peak, never less than one core.
pub fn heavy_peak_charge(declared_cpus: f64, run_peaks: &[f64]) -> Option<f64> {
    let highest = run_peaks.iter().copied().fold(0.0, f64::max);
    let measured = run_peaks.iter().all(|peak| peak.is_finite() && *peak > 0.0);
    (measured && run_peaks.len() >= default_number("heavy_peak_charge_runs") as usize && highest < declared_cpus).then(|| highest.max(1.0))
}

/// The MiB a running lease holds against the 75% memory line: a tom, critical, moderate or gpu lease past the memory ramp holds its measured peak with margin, never more than it was charged; heavy, exclusive and runtime builds keep their charge, since their peak comes late at link time.
pub fn running_memory_charge(kind: &str, charged_mib: f64, age_seconds: f64, peak_mib: Option<f64>) -> f64 {
    let ramp = crate::capacity::admission::default_mib("admit_memory_ramp_seconds");
    match peak_mib {
        Some(peak) if matches!(kind, "tom" | "critical" | "moderate" | "gpu") && age_seconds >= ramp && peak.is_finite() && peak > 0.0 => (peak * memory_margin()).min(charged_mib),
        _ => charged_mib,
    }
}

/// One run of a landing command as the day's usage log recorded it: its time, the CPU-seconds it used, the cores its scope was held to, and whether it passed.
#[derive(Clone, Copy, Debug)]
pub struct ChargedRun {
    pub wall_seconds: f64,
    pub cpu_seconds: f64,
    pub charged_cpus: f64,
    pub passed: bool,
}

impl ChargedRun {
    /// The longest the run could have taken held to `cpus`: its own time when held to no fewer, else the lesser of its time stretched by the cut and its time plus its CPU-seconds spread over `cpus`, Brent's bound with the whole run as its critical path.
    pub fn wall_at(self, cpus: f64) -> f64 {
        if cpus >= self.charged_cpus { self.wall_seconds } else { (self.wall_seconds * self.charged_cpus / cpus).min(self.wall_seconds + self.cpu_seconds / cpus) }
    }

    fn measured(&self) -> bool {
        [self.wall_seconds, self.cpu_seconds].iter().all(|value| value.is_finite() && *value >= 0.0) && self.charged_cpus.is_finite() && self.charged_cpus > 0.0
    }
}

/// The cores a landing command is charged from its runs of the day: the fewest whole cores below `heavy` at which the slowest of them would finish inside `deadline_seconds` with `land_charge_deadline_margin`, else `heavy`; None, so the heavy charge stands, until `land_charge_runs` of them passed.
pub fn landing_charge(runs: &[ChargedRun], heavy: f64, deadline_seconds: f64) -> Option<f64> {
    let runs: Vec<ChargedRun> = runs.iter().filter(|run| run.measured()).copied().collect();
    if runs.iter().filter(|run| run.passed).count() < default_number("land_charge_runs") as usize || !(deadline_seconds > 0.0 && heavy >= 1.0) {
        return None;
    }
    let within = deadline_seconds / default_number("land_charge_deadline_margin");
    let lighter = (1..heavy.ceil() as u32).map(f64::from).find(|&cpus| runs.iter().all(|run| run.wall_at(cpus) <= within));
    Some(lighter.unwrap_or(heavy))
}

/// The cores a landing command is charged while its kind has too few runs today for `landing_charge`: the 90th percentile of the mean cores this host's land checks of every kind used today, rounded up, no fewer than `land_charge_floor_cpus` nor more than `heavy`; None, so the heavy charge stands, until `land_charge_runs` of them passed.
pub fn host_landing_charge(runs: &[ChargedRun], heavy: f64) -> Option<f64> {
    let used: Vec<f64> = runs.iter().filter(|run| run.measured() && run.wall_seconds > 0.0).map(|run| run.cpu_seconds / run.wall_seconds).collect();
    if used.is_empty() || runs.iter().filter(|run| run.passed).count() < default_number("land_charge_runs") as usize {
        return None;
    }
    Some(percentile(&used, 0.9).ceil().max(default_number("land_charge_floor_cpus")).min(heavy))
}

pub fn owner_prefix(owner: &str) -> &str {
    let end = owner.find(|character: char| !character.is_ascii_alphabetic()).unwrap_or(owner.len());
    &owner[..end]
}

pub fn disk_busy_share(before: &[(String, f64)], after: &[(String, f64)], wall_milliseconds: f64) -> Option<f64> {
    let deltas: Vec<f64> = after
        .iter()
        .filter_map(|(disk, ticks)| before.iter().find(|(name, _)| name == disk).filter(|(_, earlier)| ticks >= earlier).map(|(_, earlier)| ticks - earlier))
        .collect();
    (wall_milliseconds > 0.0 && !deltas.is_empty()).then(|| (deltas.iter().copied().fold(f64::MIN, f64::max) / wall_milliseconds).min(1.0))
}

pub fn scope_cpu_quota(kind: &str, charged_cpus: f64, declared_cpus: Option<f64>) -> Option<f64> {
    (kind != "native").then(|| declared_cpus.unwrap_or(charged_cpus))
}

/// The CPUs a running lease holds against the aggregate, and which evidence set it.
pub fn running_cpu_commitment(kind: &str, measured: Option<f64>, estimate_p50: Option<f64>, reserved: f64, quota: Option<f64>) -> (f64, &'static str) {
    let measured = measured.filter(|value| value.is_finite() && *value >= 0.0);
    let predicted = estimate_p50.filter(|value| value.is_finite() && *value >= 0.0).unwrap_or(reserved);
    let cpus = match (kind, measured) {
        ("native", Some(measured)) => measured * 1.25,
        ("heavy", _) => (measured.unwrap_or(predicted) * 1.25).max(reserved),
        _ => measured.unwrap_or(0.0).max(predicted) * 1.25,
    };
    match quota {
        Some(quota) if cpus > quota => (quota, "scope-quota"),
        _ if measured.is_none() => (cpus, "estimate-missing-measurement"),
        _ if kind == "native" => (cpus, "native-measured"),
        _ => (cpus, "measured-or-estimate"),
    }
}

/// `percentile` over the values: the ceil(share × n)-th smallest.
pub fn percentile(values: &[f64], share: f64) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let index = ((share * sorted.len() as f64).ceil() as usize).saturating_sub(1).min(sorted.len() - 1);
    sorted[index]
}
