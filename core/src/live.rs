//! live.rs - turns Dota's Game State Integration (GSI) JSON into a typed `Live` value.
//!
//! GSI only ever tells a normal player about THEIR OWN hero (gold, items, stats), plus the draft while it runs.
//! Enemy gold, enemy items and team net worth are not part of it, so nothing here pretends to know them.
//! Every field is read defensively: a missing or odd value becomes "unknown", never a crash.

use serde::Serialize;
use serde_json::Value;
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Team {
    Radiant,
    Dire,
}

impl Team {
    pub fn other(self) -> Team {
        match self {
            Team::Radiant => Team::Dire,
            Team::Dire => Team::Radiant,
        }
    }
    /// Dota numbers the teams 2 (Radiant) and 3 (Dire).
    pub fn from_id(id: i64) -> Option<Team> {
        match id {
            2 => Some(Team::Radiant),
            3 => Some(Team::Dire),
            _ => None,
        }
    }
    pub fn from_name(n: &str) -> Option<Team> {
        match n.to_ascii_lowercase().as_str() {
            "radiant" => Some(Team::Radiant),
            "dire" => Some(Team::Dire),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Idle,
    Draft,
    Strategy,
    PreGame,
    InGame,
    PostGame,
}

/// The pick/ban screen.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Draft {
    pub radiant_picks: Vec<u32>,
    pub dire_picks: Vec<u32>,
    pub radiant_bans: Vec<u32>,
    pub dire_bans: Vec<u32>,
    pub active_team: Option<Team>,
    pub picking: bool, // true = a pick is being made, false = a ban
}

impl Draft {
    pub fn picks(&self, t: Team) -> &[u32] {
        match t {
            Team::Radiant => &self.radiant_picks,
            Team::Dire => &self.dire_picks,
        }
    }
    pub fn bans(&self, t: Team) -> &[u32] {
        match t {
            Team::Radiant => &self.radiant_bans,
            Team::Dire => &self.dire_bans,
        }
    }
    /// Heroes nobody can pick any more.
    pub fn unavailable(&self) -> HashSet<u32> {
        self.radiant_picks.iter().chain(&self.dire_picks).chain(&self.radiant_bans).chain(&self.dire_bans).copied().collect()
    }
    pub fn is_empty(&self) -> bool {
        self.radiant_picks.is_empty() && self.dire_picks.is_empty() && self.radiant_bans.is_empty() && self.dire_bans.is_empty()
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Live {
    pub phase: Phase,
    pub match_id: String,
    pub clock: i64,     // game clock in seconds (negative before the horn)
    pub paused: bool,
    pub daytime: Option<bool>,
    pub team: Option<Team>,
    pub hero_id: Option<u32>,
    pub level: i64,
    pub alive: bool,
    pub respawn_secs: i64,  // seconds until you respawn (0 while alive), reported by Dota
    pub buyback_cost: i64,  // gold a buyback costs right now, reported by Dota
    pub buyback_cd: i64,    // seconds until buyback is usable again (0 = off cooldown)
    pub kills: i64,
    pub deaths: i64,
    pub assists: i64,
    pub last_hits: i64,
    pub denies: i64,
    pub gold: i64,
    pub gpm: i64,
    pub xpm: i64,
    pub net_worth: Option<i64>,
    pub items: Vec<String>, // short names of what you carry (backpack included), e.g. "blink"
    pub draft: Draft,
    pub roshan_state: Option<String>, // alive / respawn_base / respawn_variable (Dota's own field)
    pub roshan_left: Option<i64>,     // seconds until that state ends (Dota's own field; the recorder in the app lets you verify it)
    pub radiant_score: i64,
    pub dire_score: i64,
}

impl Default for Live {
    fn default() -> Self {
        Live {
            phase: Phase::Idle,
            match_id: String::new(),
            clock: 0,
            paused: false,
            daytime: None,
            team: None,
            hero_id: None,
            level: 0,
            alive: true,
            respawn_secs: 0,
            buyback_cost: 0,
            buyback_cd: 0,
            kills: 0,
            deaths: 0,
            assists: 0,
            last_hits: 0,
            denies: 0,
            gold: 0,
            gpm: 0,
            xpm: 0,
            net_worth: None,
            items: vec![],
            draft: Draft::default(),
            roshan_state: None,
            roshan_left: None,
            radiant_score: 0,
            dire_score: 0,
        }
    }
}

fn int(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_f64().filter(|f| f.is_finite()).map(|f| f as i64)).or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

fn parse_draft(d: &Value) -> Draft {
    let mut out = Draft::default();
    out.active_team = int(&d["activeteam"]).and_then(Team::from_id);
    out.picking = d["pick"].as_bool().unwrap_or(false);
    for (key, team) in [("team2", Team::Radiant), ("team3", Team::Dire)] {
        let t = &d[key];
        let (picks, bans) = match team {
            Team::Radiant => (&mut out.radiant_picks, &mut out.radiant_bans),
            Team::Dire => (&mut out.dire_picks, &mut out.dire_bans),
        };
        for n in 0..5 {
            if let Some(id) = int(&t[format!("pick{n}_id")]).filter(|&i| i > 0 && i < 100_000) {
                picks.push(id as u32);
            }
        }
        for n in 0..8 {
            if let Some(id) = int(&t[format!("ban{n}_id")]).filter(|&i| i > 0 && i < 100_000) {
                bans.push(id as u32);
            }
        }
    }
    out
}

pub fn parse(raw: &Value) -> Live {
    let mut l = Live::default();
    let map = &raw["map"];
    l.match_id = map["matchid"].as_str().map(String::from).or_else(|| int(&map["matchid"]).map(|i| i.to_string())).unwrap_or_default();
    l.phase = match map["game_state"].as_str().unwrap_or("") {
        "DOTA_GAMERULES_STATE_HERO_SELECTION" => Phase::Draft,
        "DOTA_GAMERULES_STATE_STRATEGY_TIME" => Phase::Strategy,
        "DOTA_GAMERULES_STATE_TEAM_SHOWCASE" | "DOTA_GAMERULES_STATE_WAIT_FOR_MAP_TO_LOAD" | "DOTA_GAMERULES_STATE_PRE_GAME" => Phase::PreGame,
        "DOTA_GAMERULES_STATE_GAME_IN_PROGRESS" => Phase::InGame,
        "DOTA_GAMERULES_STATE_POST_GAME" => Phase::PostGame,
        _ => Phase::Idle,
    };
    l.clock = int(&map["clock_time"]).unwrap_or(0);
    l.paused = map["paused"].as_bool().unwrap_or(false);
    l.daytime = map["daytime"].as_bool();
    l.radiant_score = int(&map["radiant_score"]).unwrap_or(0);
    l.dire_score = int(&map["dire_score"]).unwrap_or(0);
    l.roshan_state = map["roshan_state"].as_str().filter(|s| !s.is_empty()).map(String::from);
    l.roshan_left = int(&map["roshan_state_end_seconds"]).filter(|&s| s > 0);

    let p = &raw["player"];
    l.team = p["team_name"].as_str().and_then(Team::from_name);
    l.kills = int(&p["kills"]).unwrap_or(0);
    l.deaths = int(&p["deaths"]).unwrap_or(0);
    l.assists = int(&p["assists"]).unwrap_or(0);
    l.last_hits = int(&p["last_hits"]).unwrap_or(0);
    l.denies = int(&p["denies"]).unwrap_or(0);
    l.gold = int(&p["gold"]).unwrap_or(0);
    l.gpm = int(&p["gpm"]).unwrap_or(0);
    l.xpm = int(&p["xpm"]).unwrap_or(0);
    l.net_worth = int(&p["net_worth"]);

    let h = &raw["hero"];
    l.hero_id = int(&h["id"]).filter(|&i| i > 0).map(|i| i as u32);
    l.level = int(&h["level"]).unwrap_or(0);
    l.alive = h["alive"].as_bool().unwrap_or(true);
    l.respawn_secs = int(&h["respawn_seconds"]).unwrap_or(0).clamp(0, 600);
    l.buyback_cost = int(&h["buyback_cost"]).unwrap_or(0).clamp(0, 100_000);
    l.buyback_cd = int(&h["buyback_cooldown"]).unwrap_or(0).clamp(0, 3600);

    if let Some(items) = raw["items"].as_object() {
        for n in 0..9 {
            if let Some(name) = items.get(&format!("slot{n}")).and_then(|s| s["name"].as_str()) {
                if name != "empty" {
                    l.items.push(name.trim_start_matches("item_").to_string());
                }
            }
        }
    }
    if raw["draft"].is_object() {
        l.draft = parse_draft(&raw["draft"]);
    }
    l
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_a_draft_payload() {
        let raw = json!({
            "map": { "matchid": "8123", "game_state": "DOTA_GAMERULES_STATE_HERO_SELECTION", "clock_time": 0 },
            "player": { "team_name": "dire" },
            "draft": {
                "activeteam": 2, "pick": true,
                "team2": { "pick0_id": 8, "pick1_id": 14, "pick2_id": 0, "ban0_id": 1, "ban1_id": 11 },
                "team3": { "pick0_id": 2, "ban0_id": 41 }
            }
        });
        let l = parse(&raw);
        assert_eq!(l.phase, Phase::Draft);
        assert_eq!(l.team, Some(Team::Dire));
        assert_eq!(l.draft.radiant_picks, vec![8, 14]);
        assert_eq!(l.draft.dire_picks, vec![2]);
        assert_eq!(l.draft.radiant_bans, vec![1, 11]);
        assert_eq!(l.draft.dire_bans, vec![41]);
        assert_eq!(l.draft.active_team, Some(Team::Radiant));
        assert!(l.draft.picking);
        assert_eq!(l.draft.unavailable().len(), 6);
    }

    #[test]
    fn parses_an_in_game_payload() {
        let raw = json!({
            "map": { "matchid": 99, "game_state": "DOTA_GAMERULES_STATE_GAME_IN_PROGRESS", "clock_time": 754, "paused": false, "daytime": true,
                     "roshan_state": "respawn_base", "roshan_state_end_seconds": 262 },
            "player": { "team_name": "radiant", "kills": 4, "deaths": 1, "assists": 7, "last_hits": 88, "denies": 5, "gold": 1520, "gpm": 487, "xpm": 560 },
            "hero": { "id": 8, "level": 12, "alive": false, "respawn_seconds": 31, "buyback_cost": 379, "buyback_cooldown": 0 },
            "items": { "slot0": { "name": "item_power_treads" }, "slot1": { "name": "empty" }, "slot2": { "name": "item_blink" }, "stash0": { "name": "item_tango" } }
        });
        let l = parse(&raw);
        assert_eq!(l.phase, Phase::InGame);
        assert_eq!(l.match_id, "99");
        assert_eq!((l.clock, l.gold, l.gpm, l.xpm, l.last_hits), (754, 1520, 487, 560, 88));
        assert_eq!(l.hero_id, Some(8));
        assert_eq!(l.items, vec!["power_treads", "blink"]);
        assert_eq!(l.roshan_state.as_deref(), Some("respawn_base"));
        assert_eq!(l.roshan_left, Some(262));
        assert!(!l.alive);
        assert_eq!((l.respawn_secs, l.buyback_cost, l.buyback_cd), (31, 379, 0));
    }

    #[test]
    fn junk_does_not_crash() {
        for raw in [json!({}), json!(null), json!([1, 2]), json!({ "map": 5, "player": "x", "hero": [], "items": 3, "draft": "no" }), json!({ "draft": { "team2": { "pick0_id": "abc", "pick1_id": -4, "pick2_id": 1e30 } } })] {
            let l = parse(&raw);
            assert_eq!(l.phase, Phase::Idle);
            assert!(l.draft.is_empty());
        }
    }
}
