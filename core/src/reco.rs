//! reco.rs - the recommender. Every suggestion carries the numbers and the plain-English reasons behind it.
//!
//! Method (kept simple on purpose so you can explain it):
//!  1. Win rates are "shrunk" toward 50%: a hero with 3 games at 100% is not really 100%. We add `PRIOR` imaginary
//!     games at 50% before dividing, so small samples barely move and big samples count fully.
//!  2. A pick is scored as   base win rate  +  the average, over the enemies already picked, of how much better or
//!     worse this hero does against that enemy than it does overall.  A hero-vs-hero row is pulled toward the hero's
//!     own win rate (not 50%) by `MATCHUP_PRIOR` games, because OpenDota's matchup samples are small (tens to hundreds
//!     of games). OpenDota has no "hero WITH hero" numbers, so we do not claim synergy numbers we do not have.
//!  3. A ban is scored by how strong and how common the hero is, plus how badly it beats the heroes you already have.
//!  4. Every score keeps its sample size, and heroes with too few games are skipped rather than guessed.

use crate::dataset::{Dataset, HeroStats};
use crate::live::{Draft, Team};
use serde::Serialize;
use std::collections::BTreeMap;

pub const PRIOR: f64 = 400.0; // imaginary 50% games added to every win-rate estimate
pub const MATCHUP_PRIOR: f64 = 100.0; // games of "this hero's normal win rate" mixed into each hero-vs-hero row
pub const MIN_MATCHUP_GAMES: u32 = 40; // below this a hero-vs-hero row is ignored
pub const MIN_HERO_GAMES: u64 = 2_000; // below this a hero is not suggested at all

/// Which rank brackets to use, as an inclusive range of indexes into BRACKETS (0 = Herald .. 7 = Immortal).
#[derive(Clone, Copy, Debug)]
pub struct Bracket {
    pub lo: usize,
    pub hi: usize,
}

impl Bracket {
    pub const ALL: Bracket = Bracket { lo: 0, hi: 7 };
    pub fn new(lo: usize, hi: usize) -> Bracket {
        let hi = hi.min(7);
        Bracket { lo: lo.min(hi), hi }
    }
    pub fn totals(&self, s: &HeroStats) -> (u64, u64) {
        (self.lo..=self.hi).fold((0, 0), |(p, w), i| (p + s.picks[i], w + s.wins[i]))
    }
}

/// Win rate pulled toward 50% by `PRIOR` imaginary games.
pub fn shrunk(wins: f64, games: f64) -> f64 {
    (wins + PRIOR * 0.5) / (games + PRIOR)
}

pub fn base_wr(ds: &Dataset, hero: u32, b: Bracket) -> Option<(f64, u64)> {
    let s = ds.stats.get(&hero)?;
    let (p, w) = b.totals(s);
    if p == 0 {
        return None;
    }
    Some((shrunk(w as f64, p as f64), p))
}

/// Win rate of `hero` against `enemy`, pulled toward the hero's own overall rate, with the games behind it.
pub fn vs_wr(ds: &Dataset, hero: u32, enemy: u32, b: Bracket) -> Option<(f64, u32)> {
    let m = ds.matchups.get(&hero)?.iter().find(|m| m.vs == enemy)?;
    if m.games < MIN_MATCHUP_GAMES {
        return None;
    }
    let (base, _) = base_wr(ds, hero, b)?;
    Some(((m.wins as f64 + MATCHUP_PRIOR * base) / (m.games as f64 + MATCHUP_PRIOR), m.games))
}

fn name(ds: &Dataset, id: u32) -> String {
    ds.heroes.get(&id).map(|h| h.localized.clone()).unwrap_or_else(|| format!("hero {id}"))
}

fn pct(x: f64) -> String {
    format!("{:.1}%", x * 100.0)
}

#[derive(Clone, Debug, Serialize)]
pub struct Reason {
    pub text: String,
    pub good: bool, // true = a reason to pick/ban it, false = a warning
}

#[derive(Clone, Debug, Serialize)]
pub struct Suggestion {
    pub hero: u32,
    pub name: String,
    pub score: f64,    // for picks: expected win rate; for bans: impact score
    pub base_wr: f64,  // overall win rate (shrunk)
    pub games: u64,    // sample size behind base_wr
    pub reasons: Vec<Reason>,
}

/// Roles of heroes in `ids`, counted. Roles come from OpenDota's tags (Carry, Support, Disabler, ...).
pub fn role_tally(ds: &Dataset, ids: &[u32]) -> BTreeMap<String, u32> {
    let mut m = BTreeMap::new();
    for id in ids {
        if let Some(h) = ds.heroes.get(id) {
            for r in &h.roles {
                *m.entry(r.clone()).or_insert(0) += 1;
            }
        }
    }
    m
}

/// Plain-language notes about a team: what it has and what it lacks.
pub fn comp_notes(ds: &Dataset, ids: &[u32]) -> Vec<Reason> {
    let t = role_tally(ds, ids);
    let n = |r: &str| t.get(r).copied().unwrap_or(0);
    let mut out = vec![];
    if ids.len() >= 3 {
        if n("Disabler") == 0 {
            out.push(Reason { text: "No disabler tagged yet: hard to lock down a target.".into(), good: false });
        }
        if n("Initiator") == 0 {
            out.push(Reason { text: "No initiator tagged: fights may start on the enemy's terms.".into(), good: false });
        }
        if n("Durable") == 0 {
            out.push(Reason { text: "No durable hero tagged: the team may be fragile up front.".into(), good: false });
        }
        let melee = ids.iter().filter(|i| ds.heroes.get(i).map(|h| h.melee).unwrap_or(false)).count();
        if melee == ids.len() {
            out.push(Reason { text: "All melee: easy to kite for a ranged lineup.".into(), good: false });
        }
    }
    if ids.len() >= 4 && n("Carry") == 0 {
        out.push(Reason { text: "No hero tagged Carry yet: who scales into the late game?".into(), good: false });
    }
    out
}

/// Best heroes to pick now. `my_picks` are allies already chosen, `enemy_picks` the enemy's.
/// How well a hero fits a position (1 = safe-lane carry ... 5 = hard support), 0..1, plus a short reason.
/// Uses where the hero is really played (lane data from OpenDota) together with its Carry / Support tags; hero tags alone if lane data is missing.
pub fn role_fit(ds: &Dataset, hero: u32, pos: u8) -> Option<(f64, String)> {
    let info = ds.heroes.get(&hero)?;
    let tag = |t: &str| info.roles.iter().any(|r| r == t);
    let (carry, support) = (tag("Carry"), tag("Support"));
    let lanes = ds.lanes.get(&hero).copied().filter(|l| l.iter().sum::<u64>() >= 300);
    if let Some(l) = lanes {
        let total = l.iter().sum::<u64>() as f64;
        let share = |i: usize| l[i] as f64 / total;
        let (safe, mid, off, other) = (share(0), share(1), share(2), share(3));
        let (fit, text) = match pos {
            1 => (safe * if carry { 1.0 } else { 0.35 }, format!("{:.0}% of its games are in the safe lane{}.", safe * 100.0, if carry { ", and it is tagged Carry" } else { "" })),
            2 => (mid, format!("{:.0}% of its games are in the mid lane.", mid * 100.0)),
            3 => (off * if support && !tag("Durable") { 0.5 } else { 1.0 }, format!("{:.0}% of its games are in the off lane.", off * 100.0)),
            4 => ((off + mid + other) * if support { 1.0 } else { 0.3 }, format!("Often played away from the safe lane ({:.0}% of games){}.", (off + mid + other) * 100.0, if support { ", tagged Support" } else { "" })),
            _ => (safe * if support { 1.0 } else { 0.3 }, format!("{:.0}% of its games are in the safe lane{}.", safe * 100.0, if support { ", tagged Support" } else { "" })),
        };
        return Some((fit.min(1.0), text));
    }
    let (fit, text) = match pos {
        1 => (if carry { 0.8 } else { 0.1 }, "Tagged Carry (lane data not downloaded yet)."),
        2 => (if support { 0.15 } else { 0.5 }, "Not a pure support (lane data not downloaded yet)."),
        3 => (if tag("Durable") || tag("Initiator") { 0.7 } else { 0.25 }, "Tagged Durable or Initiator (lane data not downloaded yet)."),
        _ => (if support { 0.8 } else { 0.1 }, "Tagged Support (lane data not downloaded yet)."),
    };
    Some((fit, text.to_string()))
}

/// Heroes that fit less than this are not offered for your position.
pub const MIN_ROLE_FIT: f64 = 0.30;

pub fn suggest_picks(ds: &Dataset, unavailable: &[u32], my_picks: &[u32], enemy_picks: &[u32], role: Option<u8>, b: Bracket, limit: usize) -> Vec<Suggestion> {
    let mut out = Vec::new();
    let ally_roles = role_tally(ds, my_picks);
    for (&h, info) in &ds.heroes {
        if unavailable.contains(&h) {
            continue;
        }
        let Some((base, games)) = base_wr(ds, h, b) else { continue };
        if games < MIN_HERO_GAMES {
            continue;
        }
        let fit = role.and_then(|p| role_fit(ds, h, p).map(|f| (p, f)));
        if let Some((_, (f, _))) = &fit {
            if *f < MIN_ROLE_FIT {
                continue;
            }
        }
        let mut reasons = vec![Reason { text: format!("{} overall win rate over {} games.", pct(base), games), good: base >= 0.5 }];
        let mut deltas = Vec::new();
        for &e in enemy_picks {
            if let Some((wr, g)) = vs_wr(ds, h, e, b) {
                let d = wr - base;
                deltas.push(d);
                let en = name(ds, e);
                if d >= 0.01 {
                    reasons.push(Reason { text: format!("Beats {en}: {} against it, {:+.1} points above its normal rate ({g} games).", pct(wr), d * 100.0), good: true });
                } else if d <= -0.01 {
                    reasons.push(Reason { text: format!("Struggles against {en}: {} ({:+.1} points, {g} games).", pct(wr), d * 100.0), good: false });
                }
            }
        }
        if let Some((p, (_, text))) = &fit {
            reasons.insert(0, Reason { text: format!("Fits position {p}: {text}"), good: true });
        }
        let mut score = base;
        if !deltas.is_empty() {
            score += deltas.iter().sum::<f64>() / deltas.len() as f64;
        }
        // gentle bonus for covering a missing job; kept small so statistics stay in charge
        let has = |r: &str| ally_roles.get(r).copied().unwrap_or(0) > 0;
        if my_picks.len() >= 2 {
            if !has("Disabler") && info.roles.iter().any(|r| r == "Disabler") {
                score += 0.004;
                reasons.push(Reason { text: "Adds a disabler your team does not have yet.".into(), good: true });
            }
            if !has("Initiator") && info.roles.iter().any(|r| r == "Initiator") {
                score += 0.004;
                reasons.push(Reason { text: "Adds an initiator your team does not have yet.".into(), good: true });
            }
            if my_picks.len() >= 3 && !has("Carry") && info.roles.iter().any(|r| r == "Carry") {
                score += 0.004;
                reasons.push(Reason { text: "Gives your team a hero tagged Carry.".into(), good: true });
            }
        }
        out.push(Suggestion { hero: h, name: info.localized.clone(), score, base_wr: base, games, reasons });
    }
    out.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    out.truncate(limit);
    out
}

/// Best heroes to ban: strong and common, or especially bad for the heroes you already have.
pub fn suggest_bans(ds: &Dataset, unavailable: &[u32], my_picks: &[u32], b: Bracket, limit: usize) -> Vec<Suggestion> {
    let total_picks: f64 = ds.stats.values().map(|s| b.totals(s).0 as f64).sum::<f64>().max(1.0);
    let mut out = Vec::new();
    for (&h, info) in &ds.heroes {
        if unavailable.contains(&h) {
            continue;
        }
        let Some((base, games)) = base_wr(ds, h, b) else { continue };
        if games < MIN_HERO_GAMES {
            continue;
        }
        let pick_share = games as f64 / total_picks * ds.heroes.len() as f64; // 1.0 = average popularity
        let impact = (base - 0.5) * pick_share;
        let mut reasons = vec![Reason { text: format!("{} win rate and {:.1}x the average pick rate ({} games).", pct(base), pick_share, games), good: base >= 0.5 }];
        let mut threat = 0.0;
        let mut n = 0.0;
        for &a in my_picks {
            if let Some((wr_ally, g)) = vs_wr(ds, a, h, b) {
                let edge = 0.5 - wr_ally; // positive = h beats the ally
                threat += edge;
                n += 1.0;
                if edge >= 0.02 {
                    reasons.push(Reason { text: format!("Counters your {}: they win only {} against it ({g} games).", name(ds, a), pct(wr_ally)), good: true });
                }
            }
        }
        let score = impact + if n > 0.0 { threat / n } else { 0.0 };
        out.push(Suggestion { hero: h, name: info.localized.clone(), score, base_wr: base, games, reasons });
    }
    out.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    out.truncate(limit);
    out
}

#[derive(Clone, Debug, Serialize)]
pub struct PlanItem {
    pub id: u32,
    pub short: String, // picture/lookup name, e.g. "blink"
    pub name: String,
    pub cost: u32,
    pub bought: u32, // times bought in that phase across the sampled games
    pub rel: f64,    // vs the most-bought item of the phase (1.0 = the top one)
}

#[derive(Clone, Debug, Serialize, Default)]
pub struct Plan {
    pub start: Vec<PlanItem>,
    pub early: Vec<PlanItem>,
    pub mid: Vec<PlanItem>,
    pub late: Vec<PlanItem>,
}

/// What players of this hero actually buy, by phase of the game. These are purchase counts, not win rates.
pub fn item_plan(ds: &Dataset, hero: u32, per_phase: usize) -> Plan {
    let Some(p) = ds.item_pop.get(&hero) else { return Plan::default() };
    let conv = |v: &Vec<(u32, u32)>| -> Vec<PlanItem> {
        let top = v.iter().map(|x| x.1).max().unwrap_or(1).max(1) as f64;
        v.iter()
            .filter_map(|&(id, c)| {
                let it = ds.items.get(&id)?;
                Some(PlanItem { id, short: it.name.clone(), name: it.dname.clone(), cost: it.cost, bought: c, rel: c as f64 / top })
            })
            .take(per_phase)
            .collect()
    };
    Plan { start: conv(&p.start), early: conv(&p.early), mid: conv(&p.mid), late: conv(&p.late) }
}

/// Where `value` sits among players of this hero. Table points are (percentile, value); returns 0..100.
pub fn percentile(table: &[(f64, f64)], value: f64) -> Option<f64> {
    if table.len() < 2 || !value.is_finite() {
        return None;
    }
    let mut t: Vec<(f64, f64)> = table.to_vec();
    t.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    if value <= t[0].1 {
        return Some(t[0].0 * 100.0);
    }
    let last = t[t.len() - 1];
    if value >= last.1 {
        return Some(last.0 * 100.0);
    }
    for w in t.windows(2) {
        let (p0, v0) = w[0];
        let (p1, v1) = w[1];
        if value >= v0 && value <= v1 {
            if v1 == v0 {
                return Some(p1 * 100.0);
            }
            return Some((p0 + (p1 - p0) * (value - v0) / (v1 - v0)) * 100.0);
        }
    }
    None
}

/// Picks and bans split into "mine" and "theirs" for a player on `team`.
pub fn sides(d: &Draft, team: Team) -> (Vec<u32>, Vec<u32>) {
    (d.picks(team).to_vec(), d.picks(team.other()).to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinkage_tames_small_samples() {
        assert!((shrunk(3.0, 3.0) - 0.5).abs() < 0.4); // 3/3 is NOT 100%
        assert!(shrunk(3.0, 3.0) < 0.6);
        assert!((shrunk(5_500.0, 10_000.0) - 0.5481).abs() < 0.001); // big samples barely move
    }

    #[test]
    fn picks_prefer_heroes_that_beat_the_enemy() {
        let mut ds = Dataset::synthetic();
        // make hero 8 (Juggernaut) crush hero 14 (Pudge) and hero 1 lose badly to it
        for m in ds.matchups.get_mut(&8).unwrap().iter_mut() {
            if m.vs == 14 {
                m.games = 5000;
                m.wins = 3200;
            }
        }
        for m in ds.matchups.get_mut(&1).unwrap().iter_mut() {
            if m.vs == 14 {
                m.games = 5000;
                m.wins = 1800;
            }
        }
        let picks = suggest_picks(&ds, &[], &[], &[14], None, Bracket::ALL, 30);
        let pos = |id| picks.iter().position(|s| s.hero == id).unwrap();
        assert!(pos(8) < pos(1));
        let jug = &picks[pos(8)];
        assert!(jug.reasons.iter().any(|r| r.text.contains("Beats Pudge") && r.good));
        let am = &picks[pos(1)];
        assert!(am.reasons.iter().any(|r| r.text.contains("Struggles against Pudge") && !r.good));
    }

    #[test]
    fn unavailable_heroes_are_never_suggested() {
        let ds = Dataset::synthetic();
        let picks = suggest_picks(&ds, &[8, 14], &[], &[], None, Bracket::ALL, 100);
        assert!(picks.iter().all(|s| s.hero != 8 && s.hero != 14));
        let bans = suggest_bans(&ds, &[8], &[], Bracket::ALL, 100);
        assert!(bans.iter().all(|s| s.hero != 8));
    }

    #[test]
    fn tiny_matchup_samples_are_ignored() {
        let mut ds = Dataset::synthetic();
        for m in ds.matchups.get_mut(&8).unwrap().iter_mut() {
            if m.vs == 14 {
                m.games = 10;
                m.wins = 10;
            }
        }
        assert!(vs_wr(&ds, 8, 14, Bracket::ALL).is_none());
    }

    #[test]
    fn bans_include_counters_to_my_heroes() {
        let mut ds = Dataset::synthetic();
        // hero 41 (Faceless Void) wrecks hero 8 (Juggernaut)
        for m in ds.matchups.get_mut(&8).unwrap().iter_mut() {
            if m.vs == 41 {
                m.games = 6000;
                m.wins = 2400;
            }
        }
        let bans = suggest_bans(&ds, &[], &[8], Bracket::ALL, 3);
        assert!(bans.iter().any(|s| s.hero == 41), "{:?}", bans.iter().map(|s| &s.name).collect::<Vec<_>>());
        assert!(bans.iter().find(|s| s.hero == 41).unwrap().reasons.iter().any(|r| r.text.contains("Counters your Juggernaut")));
    }

    #[test]
    fn comp_notes_flag_gaps() {
        let ds = Dataset::synthetic();
        // Sniper, Luna, Drow: ranged carries, no disabler tag on Sniper/Luna... Drow has Disabler, so test with Sniper+Luna+Zeus
        let notes = comp_notes(&ds, &[35, 48, 22]);
        assert!(notes.iter().any(|n| n.text.contains("No disabler")));
        assert!(notes.iter().any(|n| n.text.contains("No initiator")));
        assert!(comp_notes(&ds, &[35]).is_empty(), "not enough heroes to judge");
    }

    #[test]
    fn item_plan_uses_names_and_relative_share() {
        let ds = Dataset::synthetic();
        let plan = item_plan(&ds, 8, 3);
        assert_eq!(plan.early.len(), 3);
        assert_eq!(plan.early[0].name, "Power Treads");
        assert!((plan.early[0].rel - 1.0).abs() < 1e-9);
        assert!(plan.early[1].rel < 1.0);
        assert!(item_plan(&ds, 9999, 3).mid.is_empty());
    }

    #[test]
    fn percentile_interpolates_and_clamps() {
        let t = vec![(0.1, 300.0), (0.5, 450.0), (0.9, 650.0)];
        assert_eq!(percentile(&t, 450.0), Some(50.0));
        assert!((percentile(&t, 375.0).unwrap() - 30.0).abs() < 1e-9);
        assert_eq!(percentile(&t, 100.0), Some(10.0));
        assert_eq!(percentile(&t, 9999.0), Some(90.0));
        assert_eq!(percentile(&[], 1.0), None);
        assert_eq!(percentile(&t, f64::NAN), None);
    }

    #[test]
    fn bracket_range_is_sane() {
        let b = Bracket::new(5, 99);
        assert_eq!((b.lo, b.hi), (5, 7));
        let b = Bracket::new(6, 2);
        assert!(b.lo <= b.hi);
    }

    #[test]
    fn role_filter_keeps_only_heroes_that_fit_the_position() {
        let mut ds = Dataset::synthetic();
        let all: Vec<u32> = suggest_picks(&ds, &[], &[], &[], None, Bracket::ALL, 100).iter().map(|s| s.hero).collect();
        // tags only: a support position offers supports, a carry position offers carries
        let sup: Vec<u32> = suggest_picks(&ds, &[], &[], &[], Some(5), Bracket::ALL, 100).iter().map(|s| s.hero).collect();
        assert!(!sup.is_empty() && sup.len() < all.len());
        assert!(sup.iter().all(|h| ds.heroes[h].roles.iter().any(|r| r == "Support")));
        let carry: Vec<u32> = suggest_picks(&ds, &[], &[], &[], Some(1), Bracket::ALL, 100).iter().map(|s| s.hero).collect();
        assert!(carry.contains(&8) && !carry.contains(&5), "Juggernaut yes, Crystal Maiden no");
        // real lane data wins over tags: Mirana (tagged Carry and Support) played 90% mid
        ds.lanes.insert(9, [50, 900, 30, 20]);
        let mid: Vec<u32> = suggest_picks(&ds, &[], &[], &[], Some(2), Bracket::ALL, 100).iter().map(|s| s.hero).collect();
        let safe: Vec<u32> = suggest_picks(&ds, &[], &[], &[], Some(1), Bracket::ALL, 100).iter().map(|s| s.hero).collect();
        assert!(mid.contains(&9) && !safe.contains(&9));
        let first = &suggest_picks(&ds, &[], &[], &[], Some(2), Bracket::ALL, 100).into_iter().find(|s| s.hero == 9).unwrap();
        assert!(first.reasons[0].text.starts_with("Fits position 2"), "{:?}", first.reasons[0]);
    }
}
