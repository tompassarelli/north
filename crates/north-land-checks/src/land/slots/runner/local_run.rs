//! The words that run one land check on this host.
use north_foundation::foundation::carry::LAND_HEAD;
use north_foundation::foundation::offload::TREES_ENV;

use super::spawn::{confined_step, local_step, shell_deadline, under_capacity};
use super::{Config, Shared, check_north};
use crate::land::slots::unit_reuse;

const SERVING_ENV: &str = "NORTH_LAND_SERVING";
const HAND_IN_WAIT_SECONDS: &str = "3600";

/// The check command `observed` in its dependency box as a heavy `capacity host run`, whose lease decides whether it runs here, on a build host or waits; the check keeps its own deadline, which stops while its lease is frozen.
fn heavy_run(north: &str, timeout: u64, observed: String) -> Vec<String> {
    let seconds = timeout.to_string();
    let run = ["env", "-u", LAND_HEAD, "-u", TREES_ENV, north, "capacity", "host", "run", "--class", "heavy", "--owner", "hand-in", "--timeout-seconds", HAND_IN_WAIT_SECONDS, "--", north, "capacity", "deadline", "held", &seconds, "--", north, "depbox", "check", "--", "bash", "-euo", "pipefail", "-c", &observed];
    run.map(str::to_owned).into()
}

impl Shared {
    /// Whether `command` runs outside the candidate confinement: only a step of an after-landing run whose line the landing's base names machine-bound, as it reads this host's checkouts, user manager and agent state the confinement hides, and a landing cannot add to its base's list (south#138).
    fn machine_bound_after_landing(&self, command: &str) -> bool {
        self.arguments.after && !self.arguments.base.is_empty() && Config::load(&self.root, &self.arguments.base).machine_bound_reason(command).is_some()
    }

    pub(super) fn local_argv(&self, command: &str, leased: bool, timeout: u64) -> Vec<String> {
        let environment = &self.environment;
        let observed = check_north::own(&environment.north, command, self.wrapped(&unit_reuse::quote(&environment.north), command));
        let confined = std::env::var_os(SERVING_ENV).is_some_and(|serving| serving == "1") && !self.machine_bound_after_landing(command);
        if !confined && environment.leases_inferred && self.config.is_inferred(command) {
            return heavy_run(&environment.north, timeout, observed);
        }
        let local = if confined { confined_step(&environment.north, observed) } else { local_step(&environment.north, observed) };
        let capacity = if leased { "" } else { environment.capacity.as_str() };
        under_capacity(capacity, shell_deadline(&environment.north, timeout, &local))
    }
}
