use std::io::{Read, Write};

use serde_json::json;
use north_base::platform::shared_config;

use super::admission::{self, Facts};
use super::effects::Host;
use super::enrich::admit_enriched;
use super::{agent_load, carry, deadline, dev_shell, game_reserve, gaming, gate, host, laptop_auto, line, mode_command, native_hold, sandbox, seat_idle, seat_stall, unleased, warcraft, watchdog};

/// Fetches south's settings when the last fetch is due, from the two 30 s jobs one of which runs on every host that admits work, since a snapshot past its bound gives every host its defaults (north#1666).
fn tend_settings() {
    let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else { return };
    if let Some(Err(why)) = shared_config::refresh_if_due(&home, shared_config::now()) {
        eprintln!("north capacity: {why}");
    }
}

fn route(arguments: &[String], host: &Host) -> Option<u8> {
    let status = match arguments.first().map(String::as_str) {
        Some("admission") if arguments.len() == 1 => return None,
        Some("laptop-auto") => {
            let status = laptop_auto::run(&arguments[1..]);
            if arguments.len() == 1 {
                (host.tend_disk)();
                (host.tend_slots)();
                tend_settings();
            }
            status
        }
        Some("seat-idle-hint") => seat_idle::run(&arguments[1..]),
        Some("seat-probe") => seat_stall::probe_run(&arguments[1..]),
        Some("seat-stall") => seat_stall::run(&arguments[1..]),
        Some("offload") => line::or_offload(&arguments[1..], host),
        Some("reap-orphans") if arguments.len() == 1 => {
            let status = agent_load::reap_orphans_run();
            (host.tend_disk)();
            (host.tend_slots)();
            tend_settings();
            status
        }
        Some("gaming") => gaming::run(&arguments[1..]),
        Some("mode") => mode_command::run(&arguments[1..]),
        Some("game-reserve") => game_reserve::run(&arguments[1..]),
        Some("deadline") => deadline::run(&arguments[1..]),
        Some("dev-shell") => dev_shell::run(&arguments[1..]),
        Some("exec") => dev_shell::exec(&arguments[1..], &|command| gate::lease_class(command, host).is_some()),
        Some("sandbox") => sandbox::run(&arguments[1..]),
        Some("carry") => carry::run(&arguments[1..]),
        Some("warcraft-clients") if arguments.len() == 1 => warcraft::run(),
        Some("unleased") if arguments.len() == 1 => unleased::run(),
        Some("watchdog") => watchdog::run(&arguments[1..]),
        Some("quiet") if arguments.len() == 1 => native_hold::run(admission::quiet_idle_bound()),
        _ => {
            eprintln!("usage: north capacity admission < FACTS.json | laptop-auto [--dry-run] | seat-idle-hint [--seconds N] | seat-probe | seat-stall --since DURATION|resume | reap-orphans | mode status|tick|hold [--minutes N] [PHRASE]|extend|release | gaming on|off|status | game-reserve on [--auto]|off|playing|status | offload choose|free|run | deadline LEASE_FILE SECONDS -- COMMAND... | dev-shell -- COMMAND... | exec [--dev-shell DIRECTORY] -- COMMAND... | sandbox --lane DIR -- COMMAND... | carry --list [--into sandbox|fetch|offload] | warcraft-clients | warcraft-limit | disk-share SHARE | disk [keep] | unleased | watchdog sample|report|replay|rest-check|step | quiet < LEASES.json | host OPERATION ... | gate [--class] PROGRAM [ARG...]");
            2
        }
    };
    Some(status)
}

/// The host's configured Warcraft client cap, empty when it sets none.
pub fn limit_text(limit: Option<u32>) -> String {
    limit.map(|limit| limit.to_string()).unwrap_or_default()
}

pub fn run(arguments: &[String], host: Host) -> u8 {
    if arguments.first().map(String::as_str) == Some("host") {
        return host::run(&arguments[1..], &host);
    }
    if arguments.first().map(String::as_str) == Some("gate") {
        return gate::run(&arguments[1..], &host);
    }
    if arguments == ["warcraft-limit"] {
        println!("{}", limit_text((host.warcraft_clients)()));
        return 0;
    }
    if let [verb, share] = arguments && verb == "disk-share" {
        return disk_share(share);
    }
    if arguments == ["disk", "keep"] {
        (host.keep_disk)();
        return 0;
    }
    if arguments == ["disk"] {
        return disk_account();
    }
    if let Some(status) = route(arguments, &host) {
        return status;
    }
    let mut input = String::new();
    let outcome = std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| error.to_string())
        .and_then(|_| serde_json::from_str::<Facts>(&input).map_err(|error| error.to_string()));
    match outcome {
        Ok(facts) => {
            let _ = writeln!(std::io::stdout(), "{}", json!(admit_enriched(facts, &host)));
            0
        }
        Err(message) => {
            eprintln!("north capacity: {message}");
            2
        }
    }
}

/// `north capacity disk-share SHARE`: the GiB this host's `[hosts.NAME.disk_budget_gib]` gives the store, or nothing when it names none.
fn disk_share(name: &str) -> u8 {
    let Some(share) = north_base::platform::disk_budget::Share::parse(name) else {
        eprintln!("north capacity: disk-share is one of cargo_target, map_store, makgora_evidence, mutant_cargo, capture_batches");
        return 64;
    };
    if let Some(gib) = north_base::platform::disk_budget::DiskBudget::local().gib(share) {
        println!("{gib}");
    }
    0
}

/// `north capacity disk`: every store of this host's disk ledger with its kind, bytes, budget and trim, the home's unregistered folders, and the used bytes no store explains.
fn disk_account() -> u8 {
    let Some(account) = north_base::platform::disk_ledger::local() else {
        eprintln!("north capacity: cannot read the root disk under HOME");
        return 1;
    };
    for line in account.lines() {
        println!("{line}");
    }
    0
}
