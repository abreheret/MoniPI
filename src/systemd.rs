//! Unit states, from one `systemctl show` call for every unit.

use std::process::Command;

use crate::Result;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UnitState {
    /// `active`, `inactive`, `failed`, `activating`...
    pub active: String,
    /// `running`, `exited`, `dead`...
    pub sub: String,
    /// Automatic restarts done by systemd (`Restart=`) since the unit was loaded.
    pub restarts: u64,
    /// Cgroup of the unit (`/system.slice/plex.service`), empty when it has none.
    pub cgroup: String,
}

/// States in the order of `units`.
pub fn show(units: &[&str]) -> Result<Vec<UnitState>> {
    if units.is_empty() {
        return Ok(Vec::new());
    }
    let out = Command::new("systemctl")
        .arg("show")
        .arg("--property=ActiveState,SubState,NRestarts,ControlGroup")
        .arg("--")
        .args(units)
        .output()?;
    if !out.status.success() {
        return Err(format!("systemctl show: {}", String::from_utf8_lossy(&out.stderr).trim()).into());
    }
    let states = parse_show(&String::from_utf8_lossy(&out.stdout));
    if states.len() != units.len() {
        return Err(format!("systemctl show: {} answers for {} units", states.len(), units.len()).into());
    }
    Ok(states)
}

/// One block of `key=value` lines per unit, blocks separated by an empty line, in the order asked.
pub fn parse_show(text: &str) -> Vec<UnitState> {
    text.split("\n\n")
        .filter(|b| !b.trim().is_empty())
        .map(|block| {
            let mut s = UnitState::default();
            for line in block.lines() {
                match line.split_once('=') {
                    Some(("ActiveState", v)) => s.active = v.to_string(),
                    Some(("SubState", v)) => s.sub = v.to_string(),
                    Some(("NRestarts", v)) => s.restarts = v.parse().unwrap_or(0),
                    Some(("ControlGroup", v)) => s.cgroup = v.to_string(),
                    _ => {}
                }
            }
            s
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_in_order() {
        let s = parse_show(
            "NRestarts=0\nActiveState=active\nSubState=exited\nControlGroup=\n\nNRestarts=2\nActiveState=active\nSubState=running\nControlGroup=/system.slice/music-server.service\n",
        );
        assert_eq!(s.len(), 2);
        assert_eq!(s[0], UnitState { active: "active".into(), sub: "exited".into(), restarts: 0, cgroup: "".into() });
        assert_eq!(s[1].restarts, 2);
        assert_eq!(s[1].cgroup, "/system.slice/music-server.service");
    }
}
