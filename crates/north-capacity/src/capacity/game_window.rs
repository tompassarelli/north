//! Whether the owner's own game is the window in front on this host's Niri desktop, by the exact window titles `[hosts.NAME] game_windows` lists.

use std::process::Command;
use std::time::Duration;

use north_base::platform::process::run_command_within;

use super::host_table;

const ANSWER_WITHIN: Duration = Duration::from_secs(2);

pub fn titled(focused: &[u8], titles: &[String]) -> bool {
    let window = serde_json::from_slice::<serde_json::Value>(focused).unwrap_or_default();
    window["title"].as_str().is_some_and(|title| titles.iter().any(|game| game == title))
}

pub fn in_front() -> bool {
    let titles = host_table::config().map(|cfg| game_windows(&cfg, &north_base::platform::host::name())).unwrap_or_default();
    if titles.is_empty() {
        return false;
    }
    let mut niri = Command::new("niri");
    niri.args(["msg", "--json", "focused-window"]);
    run_command_within(niri, None, ANSWER_WITHIN).filter(|output| output.status.success()).is_some_and(|output| titled(&output.stdout, &titles))
}

fn game_windows(cfg: &toml_edit::DocumentMut, host: &str) -> Vec<String> {
    host_table::strings(cfg.get("hosts").and_then(|hosts| hosts.get(host)?.get("game_windows")))
}
