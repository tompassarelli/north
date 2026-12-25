//! Which game the owner has running on this host, whether or not its window is in front: a Windows game under Wine or Proton, a native game Steam started, a gamescope session, Warcraft III or the Wisp window.

/// A process outside the agents' slices: its name, its program as started and its cgroup.
#[derive(Clone, Copy)]
pub struct Seen<'a> {
    pub comm: &'a str,
    pub program: &'a str,
    pub cgroup: &'a str,
}

const STEAM_SCOPE: &str = "app-steam-app";
/// The programs a game store or Proton leaves open beside a game or without one.
const NOT_GAMES: [&str; 4] = ["battle.net.exe", "battle.net launcher.exe", "agent.exe", "xalia.exe"];

fn windows_program<'a>(seen: &Seen<'a>) -> Option<&'a str> {
    let (program, name) = (seen.program, seen.program.rsplit(['\\', '/']).next()?);
    program.to_ascii_lowercase().ends_with(".exe").then_some(name)
}

fn windows_game<'a>(seen: &Seen<'a>) -> Option<&'a str> {
    let name = windows_program(seen)?;
    let part_of_wine = seen.program.to_ascii_lowercase().replace('\\', "/").contains(":/windows/");
    (!part_of_wine && !NOT_GAMES.contains(&name.to_ascii_lowercase().as_str())).then_some(name)
}

fn steam_scope<'a>(seen: &Seen<'a>) -> Option<&'a str> {
    seen.cgroup.split('/').find(|part| part.starts_with(STEAM_SCOPE))
}

pub fn running(seen: &[Seen]) -> Option<String> {
    if let Some(name) = seen.iter().find_map(windows_game) {
        return Some(name.to_owned());
    }
    if let Some(session) = seen.iter().find(|one| one.comm.starts_with("gamescope")) {
        return Some(session.comm.to_owned());
    }
    let native = |scope: &&str| !seen.iter().any(|one| steam_scope(one) == Some(*scope) && windows_program(one).is_some());
    seen.iter().filter_map(steam_scope).find(native).map(|_| "a Steam game".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_game_the_owner_runs_counts_while_it_runs_and_its_open_launcher_does_not_north_1675() {
        let steam = |program| Seen { comm: "", program, cgroup: "/user.service/app.slice/app-steam-app3775098022-1750500.scope" };
        let mut seen = [r"C:\windows\system32\services.exe", r"c:\windows\system32\steam.exe", r"\\?\S:\compatibilitytools.d\GE-Proton11-7-x86_64\files\share\wine/../xalia/xalia.exe", r"C:\Program Files (x86)\Battle.net\Battle.net.exe", "C:/ProgramData/Battle.net/Agent/Agent.9922/Agent.exe"].map(steam).to_vec();
        assert_eq!(running(&seen), None, "Battle.net stays open for days after the game closes");
        seen.push(steam(r"C:\Program Files (x86)\World of Warcraft\_forever_\Wow.exe"));
        assert_eq!(running(&seen).as_deref(), Some("Wow.exe"));
        assert_eq!(running(&[steam("/home/tom/.local/share/Steam/steamrt64/reaper"), steam("./portal2_linux")]).as_deref(), Some("a Steam game"));
    }
}
