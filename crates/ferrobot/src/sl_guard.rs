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

/// On Second Life the bot waits at least this long before it logs in again after a session
/// ends (FERRO_RELOG_DELAY, 60 s by default, is raised to it when lower, 0 included): a bot
/// that is kicked and back at once, again and again, is what the grid's bot policy is against.
pub const RELOG_DELAY_FLOOR: u64 = 10;

/// On Second Life the commands that change things are held to at most this many a minute
/// (FERRO_RATE_LIMIT is lowered to it when looser, 0 "no limit" included). It is the limit the
/// bot ships with (60 a minute, bursts of 20), so a bot left at its default sees no change.
pub const RATE_LIMIT_FLOOR: u32 = 60;

/// The relog delay on this grid, in seconds.
pub fn relog_delay(kind: GridKind, configured: u64) -> u64 {
    if kind.guarded() {
        configured.max(RELOG_DELAY_FLOOR)
    } else {
        configured
    }
}

/// The rate limit on this grid, commands per minute (0: no limit).
pub fn rate_limit(kind: GridKind, configured: u32) -> u32 {
    if kind.guarded() && (configured == 0 || configured > RATE_LIMIT_FLOOR) {
        RATE_LIMIT_FLOOR
    } else {
        configured
    }
}

/// The settings the guard changes on this grid, as the log line shows them.
fn changed(kind: GridKind, relog: u64, rate: u32) -> Vec<String> {
    let mut out = Vec::new();
    if relog_delay(kind, relog) != relog {
        out.push(format!(
            "FERRO_RELOG_DELAY {relog} s raised to {RELOG_DELAY_FLOOR} s"
        ));
    }
    if rate_limit(kind, rate) != rate {
        let was = if rate == 0 {
            "0 (no limit)".to_owned()
        } else {
            rate.to_string()
        };
        out.push(format!(
            "FERRO_RATE_LIMIT {was} lowered to {RATE_LIMIT_FLOOR} a minute"
        ));
    }
    if kind.guarded() {
        out.push(format!(
            "UpdateListOfParcels bounded to {} cell requests, {} ms apart",
            ferro_client::parcels::SL_SWEEP_REQUESTS,
            ferro_client::parcels::SL_SWEEP_SPACING.as_millis()
        ));
    }
    out
}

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

/// The log line at the login, when the guard is on: what it turns off, and the settings it
/// changes (`relog`, `rate`: FERRO_RELOG_DELAY and FERRO_RATE_LIMIT as configured).
pub fn announce(kind: GridKind, relog: u64, rate: u32) -> Option<String> {
    if !kind.guarded() {
        return None;
    }
    let limits = changed(kind, relog, rate);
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
        "Second Life guard active: this is {kind}; off here: {}; limits: {}",
        if off.is_empty() {
            "nothing".to_owned()
        } else {
            off.join("; ")
        },
        limits.join("; ")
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
        assert_eq!(announce(GridKind::OpenSim, 0, 0), None);
        let line = announce(GridKind::SecondLife, 0, 0).expect("a line");
        assert!(line.starts_with("Second Life guard active"), "{line}");
        assert!(line.contains("FERRO_REGION_TIMEOUT"), "{line}");
        assert!(
            line.contains("FERRO_RELOG_DELAY 0 s raised to 10 s"),
            "{line}"
        );
        assert!(
            line.contains("FERRO_RATE_LIMIT 0 (no limit) lowered to 60 a minute"),
            "{line}"
        );
        assert!(
            line.contains("UpdateListOfParcels bounded to 128"),
            "{line}"
        );
        // the defaults are within the floors: nothing said of them
        let line = announce(GridKind::Unknown, 60, 60).expect("a line");
        assert!(!line.contains("FERRO_RELOG_DELAY"), "{line}");
        assert!(!line.contains("FERRO_RATE_LIMIT"), "{line}");
    }

    #[test]
    fn floors_on_second_life_only() {
        for kind in [GridKind::SecondLife, GridKind::Unknown] {
            assert_eq!(relog_delay(kind, 0), 10);
            assert_eq!(relog_delay(kind, 9), 10);
            assert_eq!(relog_delay(kind, 10), 10);
            assert_eq!(relog_delay(kind, 60), 60);
            assert_eq!(rate_limit(kind, 0), 60, "no limit gets the floor");
            assert_eq!(rate_limit(kind, 1000), 60);
            assert_eq!(rate_limit(kind, 60), 60);
            assert_eq!(rate_limit(kind, 10), 10, "stricter is kept");
        }
        assert_eq!(relog_delay(GridKind::OpenSim, 0), 0);
        assert_eq!(rate_limit(GridKind::OpenSim, 0), 0);
        assert_eq!(rate_limit(GridKind::OpenSim, 1000), 1000);
    }
}
