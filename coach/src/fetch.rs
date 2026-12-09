//! fetch.rs - builds the data snapshot from OpenDota's public API, and downloads the daily ready-made one from our GitHub release.
//!
//! Why two ways: building it yourself takes ~7 minutes (OpenDota allows about 60 requests a minute and we need ~380), so a
//! GitHub Action builds it once a day and publishes `dataset.json` + `dataset.json.sha256` under the release tag `data`.
//! The app downloads that one small file, checks its SHA-256 and validates it, and only builds its own as a fallback.
//! The parsers below take plain JSON values, so they are tested against samples shaped like OpenDota's real answers.

use coach_core::dataset::{Benchmarks, Dataset, HeroInfo, HeroStats, ItemInfo, ItemPop, Matchup, SCHEMA};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::time::Duration;

pub const DEFAULT_API: &str = "https://api.opendota.com/api";

fn agent(https_only: bool) -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(Duration::from_secs(30)).https_only(https_only).user_agent("dota-coach (github.com/damaso1123/dota-coach)").build()
}

/// How long to wait before retrying a "too many requests" answer: the server's Retry-After if it sent one, else 10 s, 20 s, 40 s...
/// Always between 1 and 90 seconds, so a bad header can never freeze the app.
fn retry_delay(retry_after: Option<&str>, attempt: u32) -> Duration {
    let secs = retry_after.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or_else(|| 10u64.saturating_mul(1u64 << attempt.min(6)));
    Duration::from_secs(secs.clamp(1, 90))
}

const MAX_TRIES: u32 = 6;

/// GET and parse JSON. Rate limits (429) and brief outages (503) are waited out and retried; anything else is an error at once.
fn get_json(a: &ureq::Agent, url: &str) -> Result<Value, String> {
    let mut attempt = 0;
    let r = loop {
        match a.get(url).call() {
            Ok(r) => break r,
            Err(ureq::Error::Status(c @ (429 | 503), resp)) => {
                if attempt + 1 >= MAX_TRIES {
                    return Err(format!("{url} answered {c}"));
                }
                std::thread::sleep(retry_delay(resp.header("retry-after"), attempt));
                attempt += 1;
            }
            Err(ureq::Error::Status(c, _)) => return Err(format!("{url} answered {c}")),
            Err(e) => return Err(e.to_string()),
        }
    };
    let mut buf = Vec::new();
    r.into_reader().take(30_000_000).read_to_end(&mut buf).map_err(|e| e.to_string())?;
    serde_json::from_slice(&buf).map_err(|e| format!("{url}: {e}"))
}

// ---------- parsers (pure functions, unit-tested) ----------

fn num(v: &Value) -> u64 {
    v.as_u64().or_else(|| v.as_f64().filter(|f| f.is_finite() && *f >= 0.0).map(|f| f as u64)).unwrap_or(0)
}

pub fn parse_hero_stats(v: &Value) -> Result<(BTreeMap<u32, HeroInfo>, BTreeMap<u32, HeroStats>), String> {
    let arr = v.as_array().ok_or("heroStats is not a list")?;
    let (mut heroes, mut stats) = (BTreeMap::new(), BTreeMap::new());
    for h in arr {
        let Some(id) = h["id"].as_u64().filter(|&i| i > 0 && i < 100_000) else { continue };
        let id = id as u32;
        let short = h["name"].as_str().unwrap_or("").trim_start_matches("npc_dota_hero_").to_string();
        if short.is_empty() || !short.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            continue; // the name is used in picture addresses, so it must be plain
        }
        heroes.insert(
            id,
            HeroInfo {
                name: short,
                localized: h["localized_name"].as_str().unwrap_or("?").chars().take(40).collect(),
                attr: h["primary_attr"].as_str().unwrap_or("").chars().take(8).collect(),
                melee: h["attack_type"].as_str() == Some("Melee"),
                roles: h["roles"].as_array().map(|r| r.iter().filter_map(|x| x.as_str()).take(12).map(|s| s.chars().take(20).collect()).collect()).unwrap_or_default(),
            },
        );
        let mut s = HeroStats::default();
        for b in 0..8 {
            let p = num(&h[format!("{}_pick", b + 1)]);
            let w = num(&h[format!("{}_win", b + 1)]).min(p);
            s.picks[b] = p;
            s.wins[b] = w;
        }
        stats.insert(id, s);
    }
    if heroes.len() < 50 {
        return Err(format!("heroStats only had {} usable heroes", heroes.len()));
    }
    Ok((heroes, stats))
}

pub fn parse_matchups(v: &Value) -> Vec<Matchup> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|m| {
                    let vs = m["hero_id"].as_u64()? as u32;
                    let games = num(&m["games_played"]).min(u32::MAX as u64) as u32;
                    let wins = (num(&m["wins"]).min(u32::MAX as u64) as u32).min(games);
                    Some(Matchup { vs, games, wins })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_item_pop(v: &Value) -> ItemPop {
    let phase = |key: &str| -> Vec<(u32, u32)> {
        let mut out: Vec<(u32, u32)> = v[key].as_object().map(|o| o.iter().filter_map(|(k, c)| Some((k.parse::<u32>().ok()?, num(c).min(u32::MAX as u64) as u32))).collect()).unwrap_or_default();
        out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        out.truncate(12);
        out
    };
    ItemPop { start: phase("start_game_items"), early: phase("early_game_items"), mid: phase("mid_game_items"), late: phase("late_game_items") }
}

/// OpenDota's lane-role scenarios: rows of { lane_role 1..4, games, wins, ... } (one row per game-time bucket). Adds up games per lane role.
pub fn parse_lane_roles(v: &Value) -> [u64; 4] {
    let mut out = [0u64; 4];
    for row in v.as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
        let role = row.get("lane_role").and_then(|x| x.as_u64().or_else(|| x.as_str().and_then(|s| s.parse().ok())));
        let games = row.get("games").and_then(|x| x.as_u64().or_else(|| x.as_str().and_then(|s| s.parse().ok())));
        if let (Some(r @ 1..=4), Some(g)) = (role, games) {
            out[r as usize - 1] += g.min(100_000_000);
        }
    }
    out
}

pub fn parse_benchmarks(v: &Value) -> Benchmarks {
    let table = |key: &str| -> Vec<(f64, f64)> {
        v["result"][key]
            .as_array()
            .map(|a| a.iter().filter_map(|e| Some((e["percentile"].as_f64()?, e["value"].as_f64()?))).filter(|(p, x)| (0.0..=1.0).contains(p) && x.is_finite() && *x >= 0.0).take(50).collect())
            .unwrap_or_default()
    };
    Benchmarks { gpm: table("gold_per_min"), xpm: table("xp_per_min"), lhpm: table("last_hits_per_min") }
}

pub fn parse_items(v: &Value) -> BTreeMap<u32, ItemInfo> {
    let mut out = BTreeMap::new();
    if let Some(o) = v.as_object() {
        for (name, it) in o {
            if name.starts_with("recipe_") || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                continue;
            }
            if let Some(id) = it["id"].as_u64().filter(|&i| i > 0 && i < 100_000) {
                out.insert(id as u32, ItemInfo { name: name.clone(), dname: it["dname"].as_str().unwrap_or(name).chars().take(40).collect(), cost: num(&it["cost"]).min(100_000) as u32 });
            }
        }
    }
    out
}

/// The latest entry of /constants/patch is the current patch.
pub fn parse_patch(v: &Value) -> Option<(String, String)> {
    let last = v.as_array()?.iter().filter(|p| p["name"].as_str().is_some()).max_by_key(|p| p["id"].as_u64().unwrap_or(0))?;
    let name = last["name"].as_str()?.to_string();
    let date = last["date"].as_str().unwrap_or("").chars().take(10).collect();
    Some((name, date))
}

// ---------- the builder ----------

pub struct Progress {
    pub done: usize,
    pub total: usize,
}

/// Build a dataset from `api` (OpenDota). `pause` is the wait between requests (1.1 s keeps us under 60 per minute).
/// `on_progress` is called after every hero. Takes minutes, so call it from a background thread.
pub fn build(api: &str, pause: Duration, now_unix: u64, mut on_progress: impl FnMut(Progress)) -> Result<Dataset, String> {
    let a = agent(api.starts_with("https://"));
    let step = |path: &str| -> Result<Value, String> {
        let v = get_json(&a, &format!("{api}{path}"));
        std::thread::sleep(pause);
        v
    };
    let (heroes, stats) = parse_hero_stats(&step("/heroStats")?)?;
    let items = parse_items(&step("/constants/items")?);
    if items.len() < 100 {
        return Err("item list looks incomplete".into());
    }
    let (patch, patch_date) = parse_patch(&step("/constants/patch")?).ok_or("could not read the current patch")?;

    let (mut matchups, mut item_pop, mut benchmarks) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    let mut lanes: BTreeMap<u32, [u64; 4]> = BTreeMap::new();
    let total = heroes.len();
    let mut failed = 0usize;
    for (n, &id) in heroes.keys().enumerate() {
        let r = (|| -> Result<(), String> {
            let m = parse_matchups(&step(&format!("/heroes/{id}/matchups"))?);
            let p = parse_item_pop(&step(&format!("/heroes/{id}/itemPopularity"))?);
            let b = parse_benchmarks(&step(&format!("/benchmarks?hero_id={id}"))?);
            // Which lane the hero is played in (safe / mid / off / jungle). Nice to have: if this one request fails, the rest still builds.
            if let Ok(v) = step(&format!("/scenarios/laneRoles?hero_id={id}")) {
                let l = parse_lane_roles(&v);
                if l.iter().sum::<u64>() > 0 {
                    lanes.insert(id, l);
                }
            }
            matchups.insert(id, m);
            item_pop.insert(id, p);
            benchmarks.insert(id, b);
            Ok(())
        })();
        if r.is_err() {
            failed += 1;
            if failed > total / 10 {
                return Err(format!("too many failed requests ({failed}); last error: {}", r.unwrap_err()));
            }
        }
        on_progress(Progress { done: n + 1, total });
    }
    // drop matchup rows that point at heroes we do not know (a brand-new hero not in heroStats yet)
    for list in matchups.values_mut() {
        list.retain(|m| heroes.contains_key(&m.vs));
    }
    let ds = Dataset { schema: SCHEMA, patch, patch_date, generated_unix: now_unix, demo: false, source: "OpenDota public API".into(), heroes, items, stats, matchups, item_pop, benchmarks, lanes };
    ds.validate()?;
    Ok(ds)
}

// ---------- the daily ready-made file ----------

/// Download `dataset.json` from the repo's `data` release. Same rules as the app updater: https only, fixed repo, SHA-256 must match.
pub fn download_release(repo: &str, base_override: Option<&str>) -> Result<Dataset, String> {
    if !crate::updater::valid_repo(repo) {
        return Err("bad repo name".into());
    }
    let base = base_override.map(String::from).unwrap_or_else(|| format!("https://github.com/{repo}/releases/download/data"));
    let a = agent(base_override.is_none());
    let grab = |name: &str, limit: u64| -> Result<Vec<u8>, String> {
        let r = a.get(&format!("{base}/{name}")).call().map_err(|e| e.to_string())?;
        let mut b = Vec::new();
        r.into_reader().take(limit).read_to_end(&mut b).map_err(|e| e.to_string())?;
        Ok(b)
    };
    let want = String::from_utf8_lossy(&grab("dataset.json.sha256", 4096)?).split_whitespace().next().unwrap_or("").to_lowercase();
    let body = grab("dataset.json", 40_000_000)?;
    let got: String = Sha256::digest(&body).iter().map(|b| format!("{b:02x}")).collect();
    if want.len() != 64 || got != want {
        return Err("dataset checksum does not match; ignoring the download".into());
    }
    Dataset::from_json(&String::from_utf8(body).map_err(|_| "dataset is not text")?)
}

// ---------- the file on disk ----------

pub fn save(ds: &Dataset, path: &std::path::Path) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(ds).map_err(std::io::Error::other)?)?;
    std::fs::rename(&tmp, path) // never leaves half a file behind
}

pub fn load(path: &std::path::Path) -> Result<Dataset, String> {
    Dataset::from_json(&std::fs::read_to_string(path).map_err(|e| e.to_string())?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn hero_stats_sample() -> Value {
        let mut v = vec![];
        for id in 1..=60u64 {
            v.push(json!({ "id": id, "name": format!("npc_dota_hero_h{id}"), "localized_name": format!("Hero {id}"), "primary_attr": "agi", "attack_type": if id % 2 == 0 { "Melee" } else { "Ranged" }, "roles": ["Carry", "Escape"],
                "1_pick": 100, "1_win": 50, "8_pick": 10, "8_win": 99 }));
        }
        json!(v)
    }

    #[test]
    fn retry_delay_follows_the_server_but_stays_bounded() {
        assert_eq!(retry_delay(Some("7"), 0), Duration::from_secs(7));
        assert_eq!(retry_delay(Some("100000"), 0), Duration::from_secs(90)); // never freeze the app
        assert_eq!(retry_delay(Some("0"), 0), Duration::from_secs(1));
        assert_eq!(retry_delay(None, 0), Duration::from_secs(10));
        assert_eq!(retry_delay(None, 2), Duration::from_secs(40));
        assert_eq!(retry_delay(Some("soon"), 1), Duration::from_secs(20)); // junk header: fall back to backoff
        assert_eq!(retry_delay(None, 30), Duration::from_secs(90));
    }

    #[test]
    fn hero_stats_parse_and_clamp() {
        let (h, s) = parse_hero_stats(&hero_stats_sample()).unwrap();
        assert_eq!(h.len(), 60);
        assert_eq!(h[&2].name, "h2");
        assert!(h[&2].melee && !h[&1].melee);
        assert_eq!(s[&1].picks[0], 100);
        assert_eq!(s[&1].wins[7], 10, "wins can never exceed picks");
        assert!(parse_hero_stats(&json!([{ "id": 1, "name": "npc_dota_hero_x" }])).is_err(), "too few heroes");
        assert!(parse_hero_stats(&json!({})).is_err());
    }

    #[test]
    fn unsafe_hero_names_are_skipped() {
        let mut v = hero_stats_sample();
        v.as_array_mut().unwrap().push(json!({ "id": 99, "name": "npc_dota_hero_../../x", "localized_name": "Bad" }));
        let (h, _) = parse_hero_stats(&v).unwrap();
        assert!(!h.contains_key(&99));
    }

    #[test]
    fn lane_roles_add_up_and_ignore_junk() {
        let l = parse_lane_roles(&json!([{ "lane_role": 1, "time": 300, "games": "40", "wins": "20" }, { "lane_role": 1, "games": 10 }, { "lane_role": 2, "games": 5 }, { "lane_role": 9, "games": 99 }, { "x": 1 }]));
        assert_eq!(l, [50, 5, 0, 0]);
        assert_eq!(parse_lane_roles(&json!({ "error": "nope" })), [0, 0, 0, 0]);
    }

    #[test]
    fn matchups_parse() {
        let m = parse_matchups(&json!([{ "hero_id": 17, "games_played": 72, "wins": 33, "advantage": 37 }, { "hero_id": 5, "games_played": 10, "wins": 99 }, { "nope": 1 }]));
        assert_eq!(m.len(), 2);
        assert_eq!((m[0].vs, m[0].games, m[0].wins), (17, 72, 33));
        assert_eq!(m[1].wins, 10, "wins clamp to games");
    }

    #[test]
    fn item_popularity_sorted_and_capped() {
        let mut o = serde_json::Map::new();
        for i in 1..=30 {
            o.insert(i.to_string(), json!(i * 3));
        }
        o.insert("abc".into(), json!(5));
        let p = parse_item_pop(&json!({ "start_game_items": o, "mid_game_items": { "1": 5 } }));
        assert_eq!(p.start.len(), 12);
        assert_eq!(p.start[0], (30, 90));
        assert!(p.early.is_empty());
        assert_eq!(p.mid, vec![(1, 5)]);
    }

    #[test]
    fn benchmarks_parse_and_filter() {
        let b = parse_benchmarks(&json!({ "hero_id": 1, "result": { "gold_per_min": [{ "percentile": 0.1, "value": 387 }, { "percentile": 7.0, "value": 5 }, { "percentile": 0.2, "value": 464 }], "xp_per_min": [], "last_hits_per_min": [{ "percentile": 0.5, "value": 5.1 }] } }));
        assert_eq!(b.gpm, vec![(0.1, 387.0), (0.2, 464.0)]);
        assert!(b.xpm.is_empty());
        assert_eq!(b.lhpm.len(), 1);
    }

    #[test]
    fn items_parse_and_skip_recipes() {
        let it = parse_items(&json!({ "blink": { "id": 1, "dname": "Blink Dagger", "cost": 2250 }, "recipe_blink": { "id": 2, "dname": "Recipe", "cost": 0 }, "bad name": { "id": 3 } }));
        assert_eq!(it.len(), 1);
        assert_eq!(it[&1].dname, "Blink Dagger");
    }

    #[test]
    fn patch_picks_the_newest() {
        let p = parse_patch(&json!([{ "id": 56, "name": "7.40", "date": "2026-06-01T00:00:00Z" }, { "id": 58, "name": "7.42", "date": "2026-11-18T00:00:00Z" }, { "id": 57, "name": "7.41", "date": "2026-09-01T00:00:00Z" }]));
        assert_eq!(p, Some(("7.42".into(), "2026-11-18".into())));
        assert_eq!(parse_patch(&json!([])), None);
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = std::env::temp_dir().join(format!("coach-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("dataset.json");
        let ds = Dataset::synthetic();
        save(&ds, &f).unwrap();
        assert_eq!(load(&f).unwrap().heroes.len(), 30);
        std::fs::write(&f, "{ broken").unwrap();
        assert!(load(&f).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
