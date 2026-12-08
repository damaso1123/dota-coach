//! rules.rs - recurring game timers.
//!
//! Every number lives in ONE table with the patch it was checked against. When Valve changes a timer, you change one row
//! and the "verified" note, not logic spread across the app.
//!
//! Roshan is deliberately NOT computed here. Patch 7.42 changed his respawn (it shortens with each kill), so a hard-coded
//! guess would be wrong. Dota itself reports `roshan_state` and `roshan_state_end_seconds` in the game state, and the
//! overlay shows those instead (see live.rs).

use serde::Serialize;

pub const VERIFIED_PATCH: &str = "7.42";
pub const VERIFIED_NOTE: &str = "Rune and Tormentor times checked against the 7.42 patch notes and the Dota 2 wiki. If a timer looks off after a new patch, edit the table in core/src/rules.rs.";

#[derive(Clone, Copy, Debug)]
pub struct Recurring {
    pub id: &'static str,
    pub label: &'static str,
    pub first: i64,    // game-clock second of the first spawn
    pub every: i64,    // seconds between spawns (0 = one-off)
    pub warn: i64,     // start nagging this many seconds before
    pub note: &'static str,
}

pub const TABLE: [Recurring; 4] = [
    Recurring { id: "bounty", label: "Bounty runes", first: 0, every: 180, warn: 20, note: "Every 3:00 on all four spots. Grab your side first." },
    Recurring { id: "power", label: "Power rune", first: 360, every: 120, warn: 20, note: "Every 2:00 from 6:00, alternating top and bottom river." },
    Recurring { id: "wisdom", label: "Wisdom rune", first: 420, every: 420, warn: 30, note: "Every 7:00 from 7:00, near each team's outpost side." },
    Recurring { id: "tormentor", label: "Tormentor", first: 900, every: 0, warn: 60, note: "First spawns at 15:00 in 7.42 (was 20:00)." },
];

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Timer {
    pub id: &'static str,
    pub label: &'static str,
    pub in_secs: i64,   // seconds until the next spawn; 0 = just spawned
    pub urgent: bool,   // inside its warning window
    pub note: &'static str,
}

/// Timers for the current game clock, soonest first. Before the horn (negative clock) the first spawns are shown as countdowns too.
pub fn upcoming(clock: i64) -> Vec<Timer> {
    let mut out: Vec<Timer> = TABLE
        .iter()
        .filter_map(|r| {
            let next = if clock <= r.first {
                r.first
            } else if r.every > 0 {
                let n = (clock - r.first + r.every - 1) / r.every; // spawns already passed, rounded up
                r.first + n * r.every
            } else {
                return None; // one-off timer already past
            };
            let in_secs = next - clock;
            Some(Timer { id: r.id, label: r.label, in_secs, urgent: in_secs <= r.warn, note: r.note })
        })
        .collect();
    out.sort_by_key(|t| t.in_secs);
    out
}

/// "m:ss" for the UI and for tests.
pub fn fmt_clock(secs: i64) -> String {
    let s = secs.abs();
    format!("{}{}:{:02}", if secs < 0 { "-" } else { "" }, s / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next(clock: i64, id: &str) -> Option<i64> {
        upcoming(clock).into_iter().find(|t| t.id == id).map(|t| t.in_secs)
    }

    #[test]
    fn bounty_runes_every_three_minutes() {
        assert_eq!(next(1, "bounty"), Some(179));
        assert_eq!(next(180, "bounty"), Some(0));
        assert_eq!(next(181, "bounty"), Some(179));
    }

    #[test]
    fn power_rune_starts_at_six_then_every_two() {
        assert_eq!(next(0, "power"), Some(360));
        assert_eq!(next(360, "power"), Some(0));
        assert_eq!(next(361, "power"), Some(119));
        assert_eq!(next(600, "power"), Some(0)); // 10:00 is a spawn
    }

    #[test]
    fn wisdom_every_seven() {
        assert_eq!(next(100, "wisdom"), Some(320));
        assert_eq!(next(421, "wisdom"), Some(420 - 1));
    }

    #[test]
    fn tormentor_is_one_off() {
        assert_eq!(next(800, "tormentor"), Some(100));
        assert_eq!(next(901, "tormentor"), None);
    }

    #[test]
    fn countdown_before_the_horn_and_sorting() {
        let t = upcoming(-90);
        assert!(t.windows(2).all(|w| w[0].in_secs <= w[1].in_secs));
        assert_eq!(t[0].id, "bounty");
        assert_eq!(t[0].in_secs, 90);
    }

    #[test]
    fn urgency_flag() {
        assert!(upcoming(170).iter().find(|t| t.id == "bounty").unwrap().urgent);
        assert!(!upcoming(100).iter().find(|t| t.id == "bounty").unwrap().urgent);
    }

    #[test]
    fn clock_format() {
        assert_eq!(fmt_clock(754), "12:34");
        assert_eq!(fmt_clock(-5), "-0:05");
    }
}
