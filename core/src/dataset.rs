//! dataset.rs - the snapshot of public Dota data the recommender works from.
//!
//! It is built from OpenDota's public API (see coach/src/fetch.rs) and saved as one JSON file. Because it is just a file,
//! the app works offline, starts fast, and a damaged or tampered file is caught by `validate` before anything uses it.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const SCHEMA: u32 = 1;

/// Rank brackets in OpenDota's order: 1 = Herald ... 8 = Immortal.
pub const BRACKETS: [&str; 8] = ["Herald", "Guardian", "Crusader", "Archon", "Legend", "Ancient", "Divine", "Immortal"];

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct HeroInfo {
    pub name: String,      // short name used for pictures, e.g. "antimage"
    pub localized: String, // "Anti-Mage"
    pub attr: String,      // str / agi / int / all
    pub melee: bool,
    pub roles: Vec<String>, // Carry, Support, Nuker, Disabler, Jungler, Durable, Escape, Pusher, Initiator
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct ItemInfo {
    pub name: String,  // short name, e.g. "blink"
    pub dname: String, // "Blink Dagger"
    pub cost: u32,
}

/// Picks and wins per rank bracket (index 0 = Herald ... 7 = Immortal).
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct HeroStats {
    pub picks: [u64; 8],
    pub wins: [u64; 8],
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Matchup {
    pub vs: u32,
    pub games: u32,
    pub wins: u32,
}

/// (item id, times bought) per phase of the game, most popular first.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct ItemPop {
    pub start: Vec<(u32, u32)>,
    pub early: Vec<(u32, u32)>,
    pub mid: Vec<(u32, u32)>,
    pub late: Vec<(u32, u32)>,
}

/// (percentile 0..1, value) points for one hero.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Benchmarks {
    pub gpm: Vec<(f64, f64)>,
    pub xpm: Vec<(f64, f64)>,
    pub lhpm: Vec<(f64, f64)>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Dataset {
    pub schema: u32,
    pub patch: String,      // e.g. "7.42"
    pub patch_date: String, // ISO date of that patch
    pub generated_unix: u64,
    #[serde(default)]
    pub demo: bool, // true = made-up numbers for testing the screens; the UI says so loudly
    #[serde(default)]
    pub source: String,
    pub heroes: BTreeMap<u32, HeroInfo>,
    pub items: BTreeMap<u32, ItemInfo>,
    pub stats: BTreeMap<u32, HeroStats>,
    pub matchups: BTreeMap<u32, Vec<Matchup>>,
    pub item_pop: BTreeMap<u32, ItemPop>,
    pub benchmarks: BTreeMap<u32, Benchmarks>,
    /// Games per lane role for each hero: [safe lane, mid, off lane, jungle/roam]. Missing in older data files; the role filter then uses hero tags only.
    #[serde(default)]
    pub lanes: BTreeMap<u32, [u64; 4]>,
}

impl Dataset {
    /// Reject anything that is not a sane dataset (wrong version, impossible numbers, absurd sizes).
    /// A file on disk is data, not code, but a corrupt one must never crash or mislead the overlay.
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != SCHEMA {
            return Err(format!("dataset schema {} is not supported (expected {SCHEMA})", self.schema));
        }
        if self.heroes.is_empty() || self.heroes.len() > 400 {
            return Err("hero list has an odd size".into());
        }
        if self.patch.len() > 12 || !self.patch.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.') {
            return Err("odd patch name".into());
        }
        for (id, s) in &self.stats {
            if !self.heroes.contains_key(id) {
                return Err(format!("stats for unknown hero {id}"));
            }
            if s.picks.iter().zip(s.wins.iter()).any(|(p, w)| w > p) {
                return Err(format!("hero {id} has more wins than picks"));
            }
        }
        let mut total = 0usize;
        for (id, list) in &self.matchups {
            if !self.heroes.contains_key(id) || list.len() > 400 {
                return Err(format!("odd matchup list for hero {id}"));
            }
            total += list.len();
            if list.iter().any(|m| m.wins > m.games || !self.heroes.contains_key(&m.vs)) {
                return Err(format!("bad matchup row for hero {id}"));
            }
        }
        if total > 200_000 {
            return Err("too many matchup rows".into());
        }
        for (_, p) in &self.item_pop {
            for v in [&p.start, &p.early, &p.mid, &p.late] {
                if v.len() > 200 {
                    return Err("item list too long".into());
                }
            }
        }
        for (_, b) in &self.benchmarks {
            for t in [&b.gpm, &b.xpm, &b.lhpm] {
                if t.len() > 50 || t.iter().any(|(p, v)| !(0.0..=1.0).contains(p) || !v.is_finite() || *v < 0.0) {
                    return Err("bad benchmark table".into());
                }
            }
        }
        Ok(())
    }

    pub fn from_json(text: &str) -> Result<Dataset, String> {
        if text.len() > 40_000_000 {
            return Err("dataset file is too large".into());
        }
        let ds: Dataset = serde_json::from_str(text).map_err(|e| format!("could not read dataset: {e}"))?;
        ds.validate()?;
        Ok(ds)
    }

    /// Made-up numbers for 30 real heroes, so the screens can be developed and tested without internet.
    /// The numbers mean nothing: `demo = true` makes the overlay show a DEMO ribbon.
    pub fn synthetic() -> Dataset {
        // (id, short name, localized name, attr, melee, roles)
        let rows: [(u32, &str, &str, &str, bool, &str); 30] = [
            (1, "antimage", "Anti-Mage", "agi", true, "Carry,Escape,Nuker"),
            (2, "axe", "Axe", "str", true, "Initiator,Durable,Disabler,Carry"),
            (3, "bane", "Bane", "all", false, "Support,Disabler,Nuker,Durable"),
            (5, "crystal_maiden", "Crystal Maiden", "int", false, "Support,Disabler,Nuker"),
            (6, "drow_ranger", "Drow Ranger", "agi", false, "Carry,Disabler,Pusher"),
            (7, "earthshaker", "Earthshaker", "str", true, "Support,Initiator,Disabler,Nuker"),
            (8, "juggernaut", "Juggernaut", "agi", true, "Carry,Pusher,Escape"),
            (9, "mirana", "Mirana", "all", false, "Carry,Support,Escape,Nuker,Disabler"),
            (11, "nevermore", "Shadow Fiend", "agi", false, "Carry,Nuker"),
            (14, "pudge", "Pudge", "str", true, "Disabler,Initiator,Durable,Nuker"),
            (16, "sand_king", "Sand King", "all", true, "Initiator,Disabler,Support,Nuker,Escape"),
            (18, "sven", "Sven", "str", true, "Carry,Disabler,Initiator,Durable,Nuker"),
            (19, "tiny", "Tiny", "str", true, "Carry,Nuker,Pusher,Initiator,Durable,Disabler"),
            (22, "zuus", "Zeus", "int", false, "Nuker"),
            (23, "kunkka", "Kunkka", "str", true, "Carry,Support,Disabler,Initiator,Durable,Nuker"),
            (25, "lina", "Lina", "int", false, "Support,Carry,Nuker,Disabler"),
            (26, "lion", "Lion", "int", false, "Support,Disabler,Nuker,Initiator"),
            (29, "tidehunter", "Tidehunter", "str", true, "Initiator,Durable,Disabler,Nuker"),
            (30, "witch_doctor", "Witch Doctor", "int", false, "Support,Nuker,Disabler"),
            (35, "sniper", "Sniper", "agi", false, "Carry,Nuker"),
            (41, "faceless_void", "Faceless Void", "agi", true, "Carry,Initiator,Disabler,Escape,Durable"),
            (44, "phantom_assassin", "Phantom Assassin", "agi", true, "Carry,Escape"),
            (47, "viper", "Viper", "agi", false, "Carry,Durable,Initiator,Disabler"),
            (48, "luna", "Luna", "agi", false, "Carry,Nuker,Pusher"),
            (50, "dazzle", "Dazzle", "all", false, "Support,Nuker,Disabler"),
            (53, "furion", "Nature's Prophet", "all", false, "Carry,Pusher,Escape,Nuker"),
            (74, "invoker", "Invoker", "all", false, "Carry,Nuker,Disabler,Escape,Pusher"),
            (86, "rubick", "Rubick", "all", false, "Support,Disabler,Nuker"),
            (96, "centaur", "Centaur Warrunner", "str", true, "Durable,Initiator,Disabler,Escape,Nuker"),
            (104, "legion_commander", "Legion Commander", "str", true, "Carry,Disabler,Initiator,Durable,Nuker"),
        ];
        let mut heroes = BTreeMap::new();
        for (id, name, loc, attr, melee, roles) in rows {
            heroes.insert(id, HeroInfo { name: name.into(), localized: loc.into(), attr: attr.into(), melee, roles: roles.split(',').map(String::from).collect() });
        }
        // a tiny deterministic "random" so tests are repeatable
        let noise = |a: u32, b: u32, salt: u32| -> f64 {
            let mut x = (a as u64).wrapping_mul(0x9E37_79B9).wrapping_add((b as u64).wrapping_mul(0x85EB_CA6B)).wrapping_add(salt as u64 * 0xC2B2_AE35);
            x ^= x >> 15;
            x = x.wrapping_mul(0x2C1B_3C6D);
            x ^= x >> 12;
            (x % 10_000) as f64 / 10_000.0 // 0..1
        };
        let ids: Vec<u32> = heroes.keys().copied().collect();
        let mut stats = BTreeMap::new();
        let mut matchups = BTreeMap::new();
        let mut item_pop = BTreeMap::new();
        let mut benchmarks = BTreeMap::new();
        for &h in &ids {
            let mut s = HeroStats::default();
            let strength = 0.47 + noise(h, 0, 1) * 0.07; // 47%..54%
            for b in 0..8 {
                s.picks[b] = 12_000 + (noise(h, b as u32, 2) * 40_000.0) as u64;
                s.wins[b] = (s.picks[b] as f64 * (strength + (b as f64 - 3.5) * 0.002)) as u64;
            }
            stats.insert(h, s);
            let mut list = Vec::new();
            for &e in &ids {
                if e == h {
                    continue;
                }
                let games = 900 + (noise(h, e, 3) * 9_000.0) as u32;
                let wr = 0.50 + (noise(h, e, 4) - 0.5) * 0.14; // 43%..57%
                list.push(Matchup { vs: e, games, wins: (games as f64 * wr) as u32 });
            }
            matchups.insert(h, list);
            // item ids from the real game: 1 blink, 63 power_treads, 116 black_king_bar, 50 phase_boots, 137 desolator, 135 mjollnir
            let mk = |ids: &[u32], base: u32| -> Vec<(u32, u32)> { ids.iter().enumerate().map(|(i, &id)| (id, base - (i as u32) * (base / 8))).collect() };
            item_pop.insert(h, ItemPop { start: mk(&[44, 34], 2000), early: mk(&[63, 50, 77, 29], 1800), mid: mk(&[116, 1, 137, 135], 1500), late: mk(&[116, 135, 1, 137], 1200) });
            let g0 = 330.0 + noise(h, 0, 5) * 120.0;
            let tab = |base: f64| -> Vec<(f64, f64)> { (1..=9).map(|i| (i as f64 / 10.0, (base * (0.62 + 0.09 * i as f64 + 0.01 * (i * i) as f64 / 9.0)).round())).collect() };
            benchmarks.insert(h, Benchmarks { gpm: tab(g0 + 150.0), xpm: tab(g0 + 200.0), lhpm: tab(4.5) });
        }
        let mut items = BTreeMap::new();
        for (id, name, dname, cost) in [
            (44u32, "tango", "Tango", 90u32),
            (34, "magic_stick", "Magic Stick", 200),
            (63, "power_treads", "Power Treads", 1400),
            (50, "phase_boots", "Phase Boots", 1500),
            (77, "wraith_band", "Wraith Band", 505),
            (29, "bottle", "Bottle", 675),
            (116, "black_king_bar", "Black King Bar", 4050),
            (1, "blink", "Blink Dagger", 2250),
            (137, "desolator", "Desolator", 3500),
            (135, "mjollnir", "Mjollnir", 5600),
        ] {
            items.insert(id, ItemInfo { name: name.into(), dname: dname.into(), cost });
        }
        Dataset {
            schema: SCHEMA,
            patch: "7.42".into(),
            patch_date: "2026-11-18".into(),
            generated_unix: 0,
            demo: true,
            source: "synthetic test data".into(),
            heroes,
            items,
            stats,
            matchups,
            item_pop,
            benchmarks,
            lanes: BTreeMap::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_dataset_is_valid_and_survives_json() {
        let ds = Dataset::synthetic();
        ds.validate().unwrap();
        let back = Dataset::from_json(&serde_json::to_string(&ds).unwrap()).unwrap();
        assert_eq!(back.heroes.len(), 30);
        assert!(back.demo);
    }

    #[test]
    fn broken_datasets_are_rejected() {
        let mut ds = Dataset::synthetic();
        ds.stats.get_mut(&1).unwrap().wins[0] = ds.stats[&1].picks[0] + 1;
        assert!(ds.validate().is_err(), "more wins than picks");

        let mut ds = Dataset::synthetic();
        ds.matchups.get_mut(&1).unwrap()[0].wins = u32::MAX;
        assert!(ds.validate().is_err(), "more wins than games");

        let mut ds = Dataset::synthetic();
        ds.schema = 99;
        assert!(ds.validate().is_err(), "unknown schema");

        let mut ds = Dataset::synthetic();
        ds.patch = "7.42<script>".into();
        assert!(ds.validate().is_err(), "odd patch name");

        assert!(Dataset::from_json("{ not json").is_err());
        assert!(Dataset::from_json(&" ".repeat(41_000_000)).is_err(), "huge file");
    }
}
