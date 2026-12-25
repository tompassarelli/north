#![cfg(test)]

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use super::agent_load::{Host, Lease, Observed, plan};
use super::game_reserve_tests::settings;
use super::mode::{self, Limits, Mode};
use super::mode_tick::{self, Power, Seat};

const BUILD_HOST_QUOTA: &str = "systemctl --user set-property --runtime agent.slice CPUQuota=2200%";
const PLAY_QUOTA: &str = "systemctl --user set-property --runtime agent.slice CPUQuota=1200%";

fn host(root: &Path) -> Host {
    Host { proc: root.join("proc"), cgroup: root.join("cgroup"), capacity: root.join("capacity"), game_reserve: root.join("game-reserve.json"), systemctl: root.join("systemctl").display().to_string(), uid: 1000 }
}

fn tick(root: &Path, idle: Option<bool>, now: u64) -> Vec<String> {
    tick_with(root, idle, None, now)
}

fn tick_with(root: &Path, idle: Option<bool>, battery: Option<u8>, now: u64) -> Vec<String> {
    mode_tick::tick_in(&host(root), Seat { idle, game_in_front: false }, Power { battery, cpu_celsius: None }, settings(root), &root.join("mode"), now);
    fs::read_to_string(root.join("calls.log")).unwrap_or_default().lines().map(str::to_owned).collect()
}

#[test]
fn agent_slice_quota_is_the_12_cpu_bound_at_the_desk_and_22_only_while_away() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("mode");
    let limits = Limits::bundled();
    let quotas = |calls: &[String]| calls.iter().filter(|call| call.contains("CPUQuota=")).cloned().collect::<Vec<_>>();
    assert_eq!(quotas(&tick(root.path(), Some(true), 1_000)), [BUILD_HOST_QUOTA]);
    let away = mode::read(&dir);
    assert!(mode::builds_here_at(&away, &limits, 1_010), "away takes land checks");
    assert_eq!(quotas(&tick(root.path(), Some(false), 1_030)), [PLAY_QUOTA], "sitting down at the desk caps agents at 12 CPUs");
    let desk = mode::read(&dir);
    assert_eq!(desk.mode, Mode::Desktop);
    assert!(!mode::builds_here_at(&desk, &limits, 1_040), "the desk takes no heavy land checks");
    assert!(!mode::leases_own_builds_at(false, &desk, &limits, 1_040));
    mode::write(&dir, &mode::hold(&desk, 1_050, "playtest", 30, &limits)).unwrap();
    assert_eq!(quotas(&tick(root.path(), Some(false), 1_060)), Vec::<String>::new(), "a playtest hold keeps the same bound");
    assert!(!mode::builds_here_at(&mode::read(&dir), &limits, 1_070));
    mode::write(&dir, &mode::release(&mode::read(&dir), 1_080)).unwrap();
    assert_eq!(quotas(&tick(root.path(), Some(false), 1_090)), Vec::<String>::new(), "releasing the hold at the desk stays at 12");
    assert_eq!(quotas(&tick(root.path(), Some(true), 1_120)), [BUILD_HOST_QUOTA], "leaving the desk returns 22");
}

fn heavy(id: &str, owner: &str) -> Lease {
    Lease { id: id.to_owned(), kind: "run".to_owned(), class: "heavy".to_owned(), aggregate_slice: None, wrapper_pid: None, wrapper_start: Some("1".to_owned()), owner: owner.to_owned() }
}

#[test]
fn on_battery_the_landers_own_checks_keep_running_while_other_heavy_work_freezes_north_1650() {
    let leases = [heavy("a", "land-check"), heavy("b", "gate:worker"), heavy("c", "land-offload")];
    let frozen = BTreeSet::from([leases[2].unit()]);
    let observed = Observed { gaming: false, pause_heavy: true, pause_all: false, processes: &[], leases: &leases, frozen: &frozen };
    let planned = plan(&observed, |_| true, |_| true);
    assert_eq!(planned.freeze, BTreeSet::from([leases[1].unit()]), "on 2026-11-18 battery shedding froze the lander's after-landing checks, so three runs passed their deadline");
    assert_eq!(planned.thaw, BTreeSet::from([leases[2].unit()]));
    assert!(planned.stop.is_empty());
}

#[test]
fn the_owners_game_in_front_clears_the_laptop_and_leaving_it_gives_everything_back() {
    use super::admission::{Class, Reason, decide};
    let root = tempfile::tempdir().unwrap();
    let (dir, limits) = (root.path().join("mode"), Limits::bundled());
    let seen = |idle: bool, focused: &str, now: u64| {
        let game_in_front = super::game_window::titled(focused.as_bytes(), &["Game 5 - Google Chrome".to_owned()]);
        mode_tick::tick_in(&host(root.path()), Seat { idle: Some(idle), game_in_front }, Power::default(), settings(root.path()), &dir, now);
        mode::read(&dir)
    };
    let leases = ["heavy", "moderate", "gpu", "native"].map(|class| Lease { class: class.to_owned(), ..heavy(class, "lane") });
    let units = leases.iter().map(Lease::unit).collect::<BTreeSet<_>>();
    let planned = |state: &mode::State, frozen: &BTreeSet<String>| {
        let effects = limits.effects(state.mode);
        plan(&Observed { gaming: false, pause_heavy: effects.pause_heavy, pause_all: effects.pause_all, processes: &[], leases: &leases, frozen }, |_| true, |_| true)
    };
    let admits = |state: &mode::State, class: Class, now: u64| {
        let mut facts = super::fixtures::facts(class);
        facts.game_in_front = mode::pauses_all_at(state, &limits, now);
        decide(&facts) != Reason::DeferGaming
    };
    let playing = seen(false, r#"{"title":"Game 5 - Google Chrome"}"#, 1_000);
    assert_eq!(playing.mode, Mode::Game);
    assert!([Class::Heavy, Class::Moderate, Class::Gpu, Class::Native, Class::Tom].into_iter().all(|class| !admits(&playing, class, 1_010)));
    assert!([Class::Agent, Class::Critical].into_iter().all(|class| admits(&playing, class, 1_010)));
    let paused = planned(&playing, &BTreeSet::new());
    assert_eq!((&paused.freeze, paused.stop.len(), paused.kill.len()), (&units, 0, 0), "running work pauses and nothing is ended");
    assert!(admits(&playing, Class::Heavy, 1_000 + 3_600), "a stopped tick never leaves the host held");
    let left = seen(false, r#"{"title":"Issue 9 - Game 5 tracker - Google Chrome"}"#, 1_030);
    assert_eq!((left.mode, planned(&left, &units).thaw), (Mode::Desktop, units.clone()));
    assert!(admits(&left, Class::Heavy, 1_031));
    assert_eq!(seen(true, r#"{"title":"Game 5 - Google Chrome"}"#, 1_060).mode, Mode::Away, "a game left open while he is gone holds nothing");
}
