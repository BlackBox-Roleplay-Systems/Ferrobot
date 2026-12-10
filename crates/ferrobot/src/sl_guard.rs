//! The Second Life guard, as the bot applies it. The client decides the grid's kind
//! (`ferro_client::grid`): from the login address before the login, then stricter from what the
//! grid says. Nothing in the settings turns it off.
//!
//! Ferrobot is meant for Second Life: its SecondBot features stay on there. What the guard turns
//! off is what is for tests and OpenSim only. A command turned off answers that it is unavailable
//! on this grid; the log says once, at the login, that the guard is on and what it turns off.

use ferro_client::GridKind;

/// What is off on Second Life, and why. Shown in the log line at the login.
pub const OFF_FEATURES: &[(&str, &str)] = &[(
    "FERRO_REGION_TIMEOUT, FERRO_EVENT_QUEUE_ERRORS",
    "shorter timeouts are for tests: the viewer's are used",
)];

/// The commands off on Second Life, with why. None today: every command Ferrobot has is
/// SecondBot's, meant for Second Life. An OpenSim-only command (RemoteAdmin, OSSL, a region
/// console) goes here when one is added.
pub const OFF_COMMANDS: &[(&str, &str)] = &[];

/// The refusal a command gets on this grid, `None` when it may run.
pub fn command_off(kind: GridKind, command: &str) -> Option<String> {
    command_off_in(kind, command, OFF_COMMANDS)
}

fn command_off_in(kind: GridKind, command: &str, off: &[(&str, &str)]) -> Option<String> {
    if !kind.guarded() {
        return None;
    }
    off.iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(command))
        .map(|(_, why)| format!("Unavailable on this grid ({kind}): {why}"))
}

/// The log line at the login, when the guard is on.
pub fn announce(kind: GridKind) -> Option<String> {
    if !kind.guarded() {
        return None;
    }
    let off: Vec<String> = OFF_FEATURES
        .iter()
        .map(|(what, why)| format!("{what} ({why})"))
        .chain(
            OFF_COMMANDS
                .iter()
                .map(|(name, _)| format!("command {name}")),
        )
        .collect();
    Some(format!(
        "Second Life guard active: this is {kind}; off here: {}",
        if off.is_empty() {
            "nothing".to_owned()
        } else {
            off.join("; ")
        }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listed_command_is_off_on_second_life_only() {
        let off = [("RegionConsole", "an OpenSim console command")];
        for kind in [GridKind::SecondLife, GridKind::Unknown] {
            let why = command_off_in(kind, "regionconsole", &off).expect("off");
            assert!(why.starts_with("Unavailable on this grid"), "{why}");
            assert_eq!(command_off_in(kind, "Say", &off), None);
        }
        assert_eq!(
            command_off_in(GridKind::OpenSim, "RegionConsole", &off),
            None
        );
    }

    #[test]
    fn every_command_listed_exists() {
        for (name, _) in OFF_COMMANDS {
            assert!(crate::commands::known(name).is_some(), "{name}");
        }
    }

    #[test]
    fn the_login_line() {
        assert_eq!(announce(GridKind::OpenSim), None);
        let line = announce(GridKind::SecondLife).expect("a line");
        assert!(line.starts_with("Second Life guard active"), "{line}");
        assert!(line.contains("FERRO_REGION_TIMEOUT"), "{line}");
        assert!(announce(GridKind::Unknown).is_some());
    }
}
