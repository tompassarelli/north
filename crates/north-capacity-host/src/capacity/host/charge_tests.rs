use super::json::round2;
use super::policy::charged_resources;
use crate::capacity::admission::{Class, Reason, decide};
use crate::capacity::cpus::aggregate_cpus;
use crate::capacity::fixtures::facts;

#[test]
fn a_second_heavy_lease_whose_runs_measured_quota_jitter_fits_beside_the_first_in_an_attended_12_cpu_limit() {
    assert_eq!(aggregate_cpus("attended", 24.0, Some(12.0)), 12.0);
    let charge = charged_resources("heavy", 24.0, &[6.02; 20], &[1391.0; 20]).expect("heavy is a class");
    let second = crate::capacity::admission::Facts { slice_cpus: Some(12.0), leased_batch_cpus: 6.0, peer_batch_runs: 1, requested_cpus: round2(charge.cpus), ..facts(Class::Heavy) };
    assert_eq!(decide(&second), Reason::Run, "charged {} CPUs", second.requested_cpus);
}
