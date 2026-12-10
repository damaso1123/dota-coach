//! view.rs - builds the one JSON "snapshot" the overlay screens draw from.
//!
//! The screens contain no game logic at all: they only draw this value. That keeps every number testable here in Rust.

use crate::dataset::Dataset;
use crate::live::{Live, Phase, Team};
use crate::reco::{self, Bracket, Reason};
use crate::rules;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub token: String,
    pub bracket_lo: usize,
    pub bracket_hi: usize,
    pub team: Option<String>, // "radiant" / "dire": only needed if Dota does not say which team you are on
    pub manual_ally: Vec<u32>,
    pub manual_enemy: Vec<u32>,
    pub manual_bans: Vec<u32>,
    pub setup_done: bool,
    pub overlay_visible: bool, // the in-game panel can be hidden (Settings switch or the Ctrl+Alt+H hotkey)
    pub overlay_opacity: u8,   // 30..=100, percent
    pub role: Option<u8>,      // your position 1..=5, so picks fit it (None = any)
    pub auto_update: bool,     // install new versions by itself when you are not in a match, then restart
    pub quit_on_close: bool,   // closing the Settings window stops the whole app (no Quit button needed)
    pub auto_accept: bool,     // click ACCEPT for you when a match is found (off unless you turn it on)
    pub show_draft: bool,      // turn the hero-pick helper off entirely if you prefer to pick without suggestions
    pub overlay_auto: bool,    // show the panel only while Dota is sending match data (plug and play); off = always shown
    pub panel_left: bool,      // put the panel on the left edge instead of the right
}

impl Default for Settings {
    fn default() -> Self {
        Settings { token: String::new(), bracket_lo: 0, bracket_hi: 7, team: None, manual_ally: vec![], manual_enemy: vec![], manual_bans: vec![], setup_done: false, overlay_visible: true, overlay_opacity: 100, auto_accept: false, quit_on_close: true, role: None, auto_update: true, show_draft: true, overlay_auto: true, panel_left: false }
    }
}

impl Settings {
    /// Check a settings value (from disk or from the browser) before it is used. Unknown hero ids are rejected when a dataset is loaded.
    pub fn validate(&self, ds: Option<&Dataset>) -> Result<(), String> {
        if self.bracket_lo > 7 || self.bracket_hi > 7 || self.bracket_lo > self.bracket_hi {
            return Err("rank range is not valid".into());
        }
        if self.token.len() > 64 || !self.token.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err("token has odd characters".into());
        }
        if let Some(t) = &self.team {
            if Team::from_name(t).is_none() {
                return Err("team must be radiant or dire".into());
            }
        }
        if matches!(self.role, Some(r) if !(1..=5).contains(&r)) {
            return Err("role must be 1 to 5".into());
        }
        if !(30..=100).contains(&self.overlay_opacity) {
            return Err("opacity must be between 30 and 100".into());
        }
        for (what, v, max) in [("allies", &self.manual_ally, 5usize), ("enemies", &self.manual_enemy, 5), ("bans", &self.manual_bans, 16)] {
            if v.len() > max {
                return Err(format!("too many {what}"));
            }
            if let Some(ds) = ds {
                if v.iter().any(|id| !ds.heroes.contains_key(id)) {
                    return Err(format!("unknown hero in {what}"));
                }
            }
        }
        Ok(())
    }
    pub fn bracket(&self) -> Bracket {
        Bracket::new(self.bracket_lo, self.bracket_hi)
    }
    pub fn team_override(&self) -> Option<Team> {
        self.team.as_deref().and_then(Team::from_name)
    }
}

fn hero_card(ds: &Dataset, id: u32) -> Value {
    match ds.heroes.get(&id) {
        Some(h) => json!({ "id": id, "name": h.localized, "img": h.name, "attr": h.attr, "melee": h.melee, "roles": h.roles }),
        None => json!({ "id": id, "name": format!("Hero {id}"), "img": "", "attr": "", "melee": false, "roles": [] }),
    }
}

fn reasons_json(r: &[Reason]) -> Value {
    json!(r.iter().map(|x| json!({ "t": x.text, "good": x.good })).collect::<Vec<_>>())
}

fn sugg_json(ds: &Dataset, v: &[reco::Suggestion]) -> Value {
    json!(v
        .iter()
        .map(|s| json!({ "hero": hero_card(ds, s.hero), "score": (s.score * 1000.0).round() / 10.0, "wr": (s.base_wr * 1000.0).round() / 10.0, "games": s.games, "reasons": reasons_json(&s.reasons) }))
        .collect::<Vec<_>>())
}

fn data_info(ds: Option<&Dataset>, now: u64) -> Value {
    match ds {
        None => json!({ "ready": false }),
        Some(d) => {
            let age_h = if d.generated_unix == 0 { Value::Null } else { json!(now.saturating_sub(d.generated_unix) / 3600) };
            json!({ "ready": true, "demo": d.demo, "patch": d.patch, "patch_date": d.patch_date, "age_hours": age_h, "source": d.source })
        }
    }
}

pub fn build(ds: Option<&Dataset>, live: &Live, s: &Settings, connected: bool, now: u64) -> Value {
    let mut out = json!({ "connected": connected, "data": data_info(ds, now), "mode": "idle", "rules_patch": rules::VERIFIED_PATCH });
    let Some(ds) = ds else { return out };
    let b = s.bracket();

    let has_manual = !s.manual_ally.is_empty() || !s.manual_enemy.is_empty();
    let in_match = matches!(live.phase, Phase::PreGame | Phase::InGame | Phase::PostGame) && live.hero_id.is_some();
    let mode = if in_match {
        "game"
    } else if matches!(live.phase, Phase::Draft | Phase::Strategy) || !live.draft.is_empty() || has_manual {
        "draft"
    } else {
        "idle"
    };
    out["mode"] = json!(mode);

    if mode == "draft" {
        let team = live.team.or_else(|| s.team_override());
        // manual entries win over what Dota sent, so you can correct or fill gaps
        let (mut ally, mut enemy) = (live.draft.picks(team.unwrap_or(Team::Radiant)).to_vec(), live.draft.picks(team.unwrap_or(Team::Radiant).other()).to_vec());
        if team.is_none() {
            ally.clear();
            enemy.clear();
        }
        if !s.manual_ally.is_empty() {
            ally = s.manual_ally.clone();
        }
        if !s.manual_enemy.is_empty() {
            enemy = s.manual_enemy.clone();
        }
        let mut gone: Vec<u32> = live.draft.unavailable().into_iter().collect();
        gone.extend(&ally);
        gone.extend(&enemy);
        gone.extend(&s.manual_bans);
        gone.sort_unstable();
        gone.dedup();
        let bans: Vec<u32> = {
            let mut v: Vec<u32> = live.draft.radiant_bans.iter().chain(&live.draft.dire_bans).chain(&s.manual_bans).copied().collect();
            v.sort_unstable();
            v.dedup();
            v
        };
        let picking = live.draft.picking || (has_manual && !live.draft.picking);
        out["draft"] = json!({
            "team": team,
            "needs_team": team.is_none() && s.manual_ally.is_empty() && s.manual_enemy.is_empty(),
            "ally": ally.iter().map(|&i| hero_card(ds, i)).collect::<Vec<_>>(),
            "enemy": enemy.iter().map(|&i| hero_card(ds, i)).collect::<Vec<_>>(),
            "bans": bans.iter().map(|&i| hero_card(ds, i)).collect::<Vec<_>>(),
            "ally_notes": reasons_json(&reco::comp_notes(ds, &ally)),
            "enemy_notes": reasons_json(&reco::comp_notes(ds, &enemy)),
            "picks": sugg_json(ds, &reco::suggest_picks(ds, &gone, &ally, &enemy, s.role, b, 8)),
            "bans_suggested": sugg_json(ds, &reco::suggest_bans(ds, &gone, &ally, b, 8)),
            "active": live.draft.active_team,
            "picking": picking,
            "manual": has_manual || !s.manual_bans.is_empty(),
        });
    }

    if mode == "game" {
        let hero = live.hero_id.unwrap_or(0);
        let bench = ds.benchmarks.get(&hero);
        // GPM/XPM are noisy early on, so percentiles only appear after 10 minutes
        let pct = |t: Option<&Vec<(f64, f64)>>, v: i64| -> Value {
            if live.clock < 600 {
                return Value::Null;
            }
            match t.and_then(|t| reco::percentile(t, v as f64)) {
                Some(p) => json!(p.round()),
                None => Value::Null,
            }
        };
        let minutes = (live.clock as f64 / 60.0).max(0.0);
        let lhpm = if minutes >= 1.0 { json!(((live.last_hits as f64 / minutes) * 10.0).round() / 10.0) } else { Value::Null };
        let plan = reco::item_plan(ds, hero, 5);
        let mark = |v: &Vec<reco::PlanItem>| -> Value {
            json!(v.iter().map(|i| json!({ "name": i.name, "img": i.short, "cost": i.cost, "bought": i.bought, "rel": (i.rel * 100.0).round() / 100.0, "owned": live.items.contains(&i.short) })).collect::<Vec<_>>())
        };
        let timers: Vec<Value> = rules::upcoming(live.clock)
            .into_iter()
            .map(|t| json!({ "id": t.id, "label": t.label, "in": t.in_secs, "at": rules::fmt_clock(live.clock + t.in_secs), "urgent": t.urgent, "note": t.note }))
            .collect();
        let rosh = live.roshan_state.as_ref().map(|st| json!({ "state": st, "left": live.roshan_left }));
        out["game"] = json!({
            "hero": hero_card(ds, hero),
            "clock": live.clock,
            "clock_text": rules::fmt_clock(live.clock),
            "paused": live.paused,
            "daytime": live.daytime,
            "level": live.level,
            "alive": live.alive,
            "respawn": live.respawn_secs,
            "buyback": if live.buyback_cost > 0 { json!({ "cost": live.buyback_cost, "cooldown": live.buyback_cd, "short": (live.buyback_cost - live.gold).max(0) }) } else { Value::Null },
            "kda": [live.kills, live.deaths, live.assists],
            "gold": live.gold,
            "net_worth": live.net_worth,
            "score": [live.radiant_score, live.dire_score],
            "team": live.team,
            "gpm": { "value": live.gpm, "pct": pct(bench.map(|b| &b.gpm), live.gpm) },
            "xpm": { "value": live.xpm, "pct": pct(bench.map(|b| &b.xpm), live.xpm) },
            "lhpm": lhpm,
            "last_hits": live.last_hits,
            "denies": live.denies,
            "timers": timers,
            "roshan": rosh,
            "plan": { "start": mark(&plan.start), "early": mark(&plan.early), "mid": mark(&plan.mid), "late": mark(&plan.late) },
            "net_worth_diff": Value::Null, // Dota does not give a normal player the enemy team's gold, so there is nothing honest to show
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::{self, Draft};
    use serde_json::json;

    fn draft_live() -> Live {
        let mut l = Live::default();
        l.phase = Phase::Draft;
        l.team = Some(Team::Radiant);
        l.draft = Draft { radiant_picks: vec![8], dire_picks: vec![14, 41], radiant_bans: vec![1], dire_bans: vec![11], active_team: Some(Team::Radiant), picking: true };
        l
    }

    #[test]
    fn no_dataset_means_not_ready() {
        let v = build(None, &Live::default(), &Settings::default(), true, 0);
        assert_eq!(v["data"]["ready"], false);
        assert_eq!(v["mode"], "idle");
    }

    #[test]
    fn draft_view_lists_sides_and_never_suggests_taken_heroes() {
        let ds = Dataset::synthetic();
        let v = build(Some(&ds), &draft_live(), &Settings::default(), true, 0);
        assert_eq!(v["mode"], "draft");
        assert_eq!(v["draft"]["ally"][0]["name"], "Juggernaut");
        assert_eq!(v["draft"]["enemy"].as_array().unwrap().len(), 2);
        let taken = [8u64, 14, 41, 1, 11];
        for key in ["picks", "bans_suggested"] {
            for s in v["draft"][key].as_array().unwrap() {
                assert!(!taken.contains(&s["hero"]["id"].as_u64().unwrap()), "{key} suggested a taken hero");
                assert!(!s["reasons"].as_array().unwrap().is_empty());
            }
        }
        assert_eq!(v["draft"]["bans"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn unknown_team_asks_for_it_instead_of_guessing() {
        let ds = Dataset::synthetic();
        let mut l = draft_live();
        l.team = None;
        let v = build(Some(&ds), &l, &Settings::default(), true, 0);
        assert_eq!(v["draft"]["needs_team"], true);
        assert!(v["draft"]["ally"].as_array().unwrap().is_empty());
        let s = Settings { team: Some("dire".into()), ..Settings::default() };
        let v = build(Some(&ds), &l, &s, true, 0);
        assert_eq!(v["draft"]["needs_team"], false);
        assert_eq!(v["draft"]["ally"].as_array().unwrap().len(), 2); // dire picks 14, 41
    }

    #[test]
    fn manual_picks_work_without_any_game_connection() {
        let ds = Dataset::synthetic();
        let s = Settings { manual_ally: vec![8], manual_enemy: vec![14], ..Settings::default() };
        let v = build(Some(&ds), &Live::default(), &s, false, 0);
        assert_eq!(v["mode"], "draft");
        assert_eq!(v["draft"]["manual"], true);
        assert!(!v["draft"]["picks"].as_array().unwrap().is_empty());
    }

    #[test]
    fn game_view_has_timers_plan_and_honest_gaps() {
        let ds = Dataset::synthetic();
        let raw = json!({
            "map": { "matchid": "1", "game_state": "DOTA_GAMERULES_STATE_GAME_IN_PROGRESS", "clock_time": 725, "roshan_state": "respawn_base", "roshan_state_end_seconds": 200 },
            "player": { "team_name": "radiant", "kills": 3, "deaths": 1, "assists": 5, "last_hits": 70, "gold": 900, "gpm": 480, "xpm": 520, "net_worth": 5200 },
            "hero": { "id": 8, "level": 11, "alive": true },
            "items": { "slot0": { "name": "item_power_treads" } }
        });
        let l = live::parse(&raw);
        let v = build(Some(&ds), &l, &Settings::default(), true, 0);
        assert_eq!(v["mode"], "game");
        let g = &v["game"];
        assert_eq!(g["clock_text"], "12:05");
        assert!(g["net_worth_diff"].is_null(), "we must never invent the enemy's net worth");
        assert!(g["gpm"]["pct"].is_number());
        assert_eq!(g["roshan"]["left"], 200);
        assert_eq!(g["timers"][0]["in"], 115); // power rune and wisdom rune both come at 14:00; the table order breaks the tie
        let early = g["plan"]["early"].as_array().unwrap();
        assert!(early.iter().any(|i| i["img"] == "power_treads" && i["owned"] == true));
    }

    #[test]
    fn percentiles_hidden_in_the_first_ten_minutes() {
        let ds = Dataset::synthetic();
        let mut l = Live::default();
        l.phase = Phase::InGame;
        l.hero_id = Some(8);
        l.clock = 300;
        l.gpm = 500;
        let v = build(Some(&ds), &l, &Settings::default(), true, 0);
        assert!(v["game"]["gpm"]["pct"].is_null());
    }

    #[test]
    fn settings_validation() {
        let ds = Dataset::synthetic();
        assert!(Settings::default().validate(Some(&ds)).is_ok());
        let bad = [
            Settings { bracket_lo: 5, bracket_hi: 2, ..Settings::default() },
            Settings { bracket_hi: 9, ..Settings::default() },
            Settings { token: "a b".into(), ..Settings::default() },
            Settings { team: Some("both".into()), ..Settings::default() },
            Settings { manual_ally: vec![1, 2, 3, 5, 6, 7], ..Settings::default() },
            Settings { manual_enemy: vec![999_999], ..Settings::default() },
            Settings { overlay_opacity: 10, ..Settings::default() },
            Settings { role: Some(6), ..Settings::default() },
            Settings { overlay_opacity: 101, ..Settings::default() },
        ];
        for s in bad {
            assert!(s.validate(Some(&ds)).is_err(), "{s:?}");
        }
    }
}
