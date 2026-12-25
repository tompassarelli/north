#![cfg(test)]

use super::gate::{Class, class_of};

#[test]
fn heavy_command_fixture_rows_take_their_gate_class_through_nix_and_shell_wrappers() {
    let rows: Vec<(String, String, String)> = serde_json::from_str(include_str!("../../../north-guard/src/guard/fixtures/heavy_command.json")).unwrap();
    let quote = |text: &str| format!("'{}'", text.replace('\'', "'\\''"));
    let mut wrong = Vec::new();
    for (command, _hook, expected) in &rows {
        for argv in [
            vec!["bash".to_owned(), "-c".to_owned(), command.clone()],
            vec!["bash".to_owned(), "-c".to_owned(), format!("echo ready && {command}")],
            north_base::shell::words(&format!("env FLAG=1 nix -L develop -c bash -lc {}", quote(command))).unwrap(),
        ] {
            let observed = class_of(&argv, 0).map_or("none", |class| match class {
                Class::Heavy => "heavy",
                Class::Moderate => "moderate",
            });
            if observed != expected {
                wrong.push(format!("{argv:?}: {observed}, fixture {expected}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn two_installs_of_the_shim_never_hand_a_program_back_and_forth() {
    use north_foundation::foundation::shim::{copy_executable, write_script};
    let scratch = tempfile::tempdir().unwrap();
    let homes = ["first", "second", "real"].map(|home| scratch.path().join(home));
    homes.iter().for_each(|home| std::fs::create_dir_all(home).unwrap());
    for home in &homes[..2] {
        copy_executable(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../bin/cargo")), home.join("rustc"));
    }
    let run = || {
        let mut shim = std::process::Command::new(homes[0].join("rustc"));
        shim.arg("-vV").env("PATH", std::env::join_paths(&homes).unwrap()).env("AGENT_CAPACITY_NORTH", "/no/north").env_remove("CARGO_MANIFEST_DIR");
        north_base::platform::process::run_command_within(shim, None, std::time::Duration::from_secs(10)).expect("a shim with no working north handed rustc to the other install and back for four days, at 41% of a core (2026-12-22)")
    };
    assert_eq!(run().status.code(), Some(75));
    write_script(&homes[2].join("rustc"), "echo real \"$@\"\n");
    assert_eq!(String::from_utf8_lossy(&run().stdout), "real -vV\n");
}
