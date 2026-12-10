//! server.rs - local HTTP server: receives Dota's game state, serves the overlay screens, streams updates.
//!
//!   Dota 2 --POST /gsi--> [ this server ] --SSE /events--> overlay window / browser page
//!                              |  ^
//!                              |  +-- settings, data refresh, update buttons call /api/*
//!                              +----- data file (OpenDota snapshot) + GitHub Releases (updates)
//!
//! Rules used everywhere: lock, change, unlock, and never `.await` while holding the lock.
//! Security model is the same as the stream overlay: Host + Origin checks, a secret token for Dota, a strict
//! content-security-policy, bodies capped at 1 MB, update source fixed at start-up, files written atomically.

use crate::{fetch, installer, updater};
use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, HOST, IF_NONE_MATCH, ORIGIN};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use coach_core::dataset::Dataset;
use coach_core::live::{self, Live};
use coach_core::view::{self, Settings};
use futures_util::{Stream, StreamExt};
use rand::RngCore;
use rust_embed::RustEmbed;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;
use tokio_stream::wrappers::BroadcastStream;

#[derive(RustEmbed)]
#[folder = "../ui/"]
struct Assets;

pub struct Cfg {
    pub port: u16,
    pub host: String,
    pub update_repo: String, // the ONLY place updates and the daily data file come from (set at start-up, never by a web page)
    pub demo: bool,
    pub data_dir: PathBuf,
    pub settings_file: PathBuf,
    pub dataset_file: PathBuf,
    pub od_api: String,                // OpenDota base address
    pub release_base: Option<String>, // tests only: where the daily data file lives
}

#[derive(Clone)]
pub enum Msg {
    Snapshot(String),
}

pub struct Inner {
    pub settings: Settings,
    pub dataset: Option<Arc<Dataset>>,
    pub live: Live,
    pub last_gsi_at: u64, // ms
    pub last_raw: Value,
    pub update_info: Value,
    pub data_status: Value,
    pub accept_last: u64, // unix seconds of the last automatic ACCEPT click, 0 = never this session
    shapes: HashSet<String>,
    recorded: usize,
    bc_pending: bool,
    save_pending: bool,
    data_busy: bool,
}

pub struct App {
    pub cfg: Cfg,
    pub inner: Mutex<Inner>,
    pub tx: broadcast::Sender<Msg>,
    sse_clients: AtomicUsize,
    ui_open: AtomicUsize, // Settings windows currently open (the overlay window does not count)
}

impl App {
    /// If an earlier task panicked while holding the lock, keep going with the data instead of crashing every later request.
    pub fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
pub type Shared = Arc<App>;

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}
fn now_s() -> u64 {
    now_ms() / 1000
}

fn new_token() -> String {
    let mut b = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut b); // 128 random bits
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn load_settings(path: &std::path::Path) -> Settings {
    let mut s: Settings = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    if s.validate(None).is_err() {
        s = Settings { token: s.token.clone(), ..Settings::default() }; // a damaged file never blocks start-up
        if s.validate(None).is_err() {
            s.token.clear();
        }
    }
    if s.token.len() < 16 {
        s.token = new_token();
    }
    s
}

pub fn new_app(cfg: Cfg) -> Shared {
    let settings = load_settings(&cfg.settings_file);
    let dataset = if cfg.demo { Some(Arc::new(Dataset::synthetic())) } else { fetch::load(&cfg.dataset_file).ok().map(Arc::new) };
    let (tx, _) = broadcast::channel(16);
    let status = if dataset.is_some() { json!({ "state": "idle" }) } else { json!({ "state": "none" }) };
    Arc::new(App {
        cfg,
        inner: Mutex::new(Inner {
            settings,
            dataset,
            live: Live::default(),
            last_gsi_at: 0,
            last_raw: Value::Null,
            update_info: json!({ "current": updater::current_version() }),
            data_status: status,
            accept_last: 0,
            shapes: HashSet::new(),
            recorded: 0,
            bc_pending: false,
            save_pending: false,
            data_busy: false,
        }),
        tx,
        sse_clients: AtomicUsize::new(0),
        ui_open: AtomicUsize::new(0),
    })
}

// ---------- who may talk to us ----------
fn request_allowed(cfg: &Cfg, h: &HeaderMap) -> bool {
    let host = h.get(HOST).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    let any = matches!(cfg.host.as_str(), "0.0.0.0" | "::");
    let p = cfg.port;
    let own = if cfg.host.contains(':') { format!("[{}]:{p}", cfg.host) } else { format!("{}:{p}", cfg.host) };
    let allowed = [format!("localhost:{p}"), format!("127.0.0.1:{p}"), format!("[::1]:{p}"), own.to_ascii_lowercase()];
    if !any && !allowed.contains(&host) {
        return false; // DNS rebinding: a web page pointing its own name at 127.0.0.1 has the wrong Host
    }
    match h.get(ORIGIN) {
        None => true, // not a cross-site browser request (Dota itself, curl, the overlay window loading its own page)
        Some(o) => {
            let Some(rest) = o.to_str().ok().and_then(|o| o.strip_prefix("http://")) else { return false };
            let oh = rest.trim_end_matches('/').to_ascii_lowercase();
            !oh.contains('/') && if any { oh == host } else { allowed.contains(&oh) }
        }
    }
}

// Pictures come from Valve's CDN (https), scripts only from ourselves.
const CSP: &str = "default-src 'self'; img-src 'self' data: https:; style-src 'self' 'unsafe-inline'; script-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

async fn guard(State(app): State<Shared>, req: Request, next: Next) -> Response {
    let mut resp = if request_allowed(&app.cfg, req.headers()) { next.run(req).await } else { (StatusCode::FORBIDDEN, "Forbidden").into_response() };
    let is_html = resp.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).map_or(false, |v| v.starts_with("text/html"));
    let h = resp.headers_mut();
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    if is_html {
        h.insert("content-security-policy", HeaderValue::from_static(CSP));
    }
    resp
}

fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

// ---------- files ----------
fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)?.write_all(data)
}

pub fn write_settings_now(app: &Shared) {
    let text = {
        let mut g = app.lock();
        g.save_pending = false;
        serde_json::to_string_pretty(&g.settings).unwrap_or_default()
    };
    let tmp = app.cfg.settings_file.with_extension("json.tmp");
    if write_private(&tmp, text.as_bytes()).is_ok() {
        let _ = std::fs::rename(&tmp, &app.cfg.settings_file); // never leaves half a file behind
    }
}

fn save_settings(app: &Shared) {
    {
        let mut g = app.lock();
        if g.save_pending {
            return;
        }
        g.save_pending = true;
    }
    let app = app.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        write_settings_now(&app);
    });
}

// ---------- snapshot + Server-Sent Events ----------
fn snapshot(g: &Inner, cfg: &Cfg) -> Value {
    let connected = g.last_gsi_at > 0 && now_ms().saturating_sub(g.last_gsi_at) < 15_000;
    let mut v = view::build(g.dataset.as_deref(), &g.live, &g.settings, connected, now_s());
    let s = &g.settings;
    v["version"] = json!(updater::current_version());
    v["demo_mode"] = json!(cfg.demo);
    v["update"] = g.update_info.clone();
    v["data_status"] = g.data_status.clone();
    v["settings"] = json!({ "bracket_lo": s.bracket_lo, "bracket_hi": s.bracket_hi, "team": s.team, "manual_ally": s.manual_ally, "manual_enemy": s.manual_enemy, "manual_bans": s.manual_bans, "setup_done": s.setup_done, "overlay_visible": s.overlay_visible, "overlay_opacity": s.overlay_opacity, "show_draft": s.show_draft, "auto_accept": s.auto_accept, "quit_on_close": s.quit_on_close, "auto_update": s.auto_update, "overlay_auto": s.overlay_auto, "panel_left": s.panel_left, "role": s.role, "auto_accept_last": g.accept_last });
    v
}

pub fn broadcast(app: &Shared) {
    {
        let mut g = app.lock();
        if g.bc_pending {
            return;
        }
        g.bc_pending = true;
    }
    let app = app.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(120)).await; // bursts become one push
        send_now(&app);
    });
}

fn send_now(app: &Shared) {
    let msg = {
        let mut g = app.lock();
        g.bc_pending = false;
        snapshot(&g, &app.cfg).to_string()
    };
    let _ = app.tx.send(Msg::Snapshot(msg)); // Err just means nobody is listening
}

struct SseSlot(Shared);
impl Drop for SseSlot {
    fn drop(&mut self) {
        self.0.sse_clients.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn events(State(app): State<Shared>) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, StatusCode> {
    if app.sse_clients.fetch_add(1, Ordering::SeqCst) >= 50 {
        app.sse_clients.fetch_sub(1, Ordering::SeqCst);
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    let slot = SseSlot(app.clone());
    let rx = app.tx.subscribe();
    let first = snapshot(&app.lock(), &app.cfg).to_string();
    let updates = BroadcastStream::new(rx).filter_map(|m| async move {
        match m {
            Ok(Msg::Snapshot(s)) => Some(Ok(Event::default().data(s))),
            Err(_) => None, // this client lagged; the next snapshot catches it up
        }
    });
    let stream = futures_util::stream::once(async move { Ok(Event::default().data(first)) }).chain(updates).map(move |e| {
        let _keep = &slot;
        e
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("ping")))
}

// ---------- helpers ----------
fn json_resp(code: StatusCode, v: Value) -> Response {
    (code, [(CONTENT_TYPE, "application/json"), (CACHE_CONTROL, "no-store")], v.to_string()).into_response()
}
fn bad(msg: &str) -> Response {
    json_resp(StatusCode::BAD_REQUEST, json!({ "ok": false, "error": msg }))
}

// ---------- Dota game state ----------
/// Keep a copy of each NEW shape of game-state message (first draft payload, first in-game payload, ...) so the real fields can be checked.
fn record_shape(app: &Shared, raw: &Value) {
    let keys = |v: &Value| -> String { v.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>().join(",")).unwrap_or_default() };
    let sig = format!("{}|{}|{}|{}|{}", keys(raw), keys(&raw["map"]), keys(&raw["draft"]), keys(&raw["draft"]["team2"]), raw["map"]["game_state"].as_str().unwrap_or(""));
    let n = {
        let mut g = app.lock();
        if g.recorded >= 40 || !g.shapes.insert(sig) {
            return;
        }
        g.recorded += 1;
        g.recorded
    };
    let dir = app.cfg.data_dir.join("raw");
    let _ = std::fs::create_dir_all(&dir);
    let _ = write_private(&dir.join(format!("gsi-{n:02}.json")), serde_json::to_string_pretty(raw).unwrap_or_default().as_bytes());
}

async fn gsi_route(State(app): State<Shared>, body: Bytes) -> StatusCode {
    let mut raw: Value = match serde_json::from_slice(&body) {
        Ok(v @ Value::Object(_)) => v,
        _ => return StatusCode::BAD_REQUEST,
    };
    let sent = raw["auth"]["token"].as_str().unwrap_or("").to_string();
    {
        let g = app.lock();
        if !same_secret(&sent, &g.settings.token) {
            return StatusCode::UNAUTHORIZED; // not Dota (or an old config file): ignore
        }
    }
    if let Some(o) = raw.as_object_mut() {
        o.remove("auth"); // the token must never be stored, recorded or sent to a page
    }
    record_shape(&app, &raw);
    {
        let mut g = app.lock();
        g.live = live::parse(&raw);
        g.last_gsi_at = now_ms();
        g.last_raw = raw;
    }
    broadcast(&app);
    StatusCode::OK
}

/// GSI went quiet (Dota closed / back in the menu): go idle. Called every 2 s from main.
pub fn silence_check(app: &Shared) {
    let changed = {
        let mut g = app.lock();
        if g.last_gsi_at > 0 && now_ms().saturating_sub(g.last_gsi_at) > 15_000 && g.live.phase != live::Phase::Idle {
            g.live = Live::default();
            true
        } else {
            false
        }
    };
    if changed {
        broadcast(app);
    }
}

// ---------- API ----------
async fn api_version() -> Response {
    json_resp(StatusCode::OK, json!({ "version": updater::current_version() }))
}

/// The Windows exe has no console window to close, so Settings' Quit button ends the program (settings are saved first).
async fn api_quit(State(app): State<Shared>) -> Response {
    write_settings_now(&app);
    tokio::spawn(async {
        tokio::time::sleep(Duration::from_millis(300)).await; // let this reply reach the browser first
        std::process::exit(0);
    });
    json_resp(StatusCode::OK, json!({ "ok": true }))
}

/// The overlay window asks this to know whether to show or hide itself.
async fn api_overlay(State(app): State<Shared>) -> Response {
    let g = app.lock();
    // "active" = Dota sent match data within the last 30 s. The window uses it to show itself only during a match.
    let active = g.last_gsi_at > 0 && now_ms().saturating_sub(g.last_gsi_at) < 30_000;
    json_resp(StatusCode::OK, json!({ "visible": g.settings.overlay_visible, "auto": g.settings.overlay_auto, "active": active }))
}

/// A Settings window just loaded.
async fn api_ui_open(State(app): State<Shared>) -> Response {
    app.ui_open.fetch_add(1, Ordering::SeqCst);
    json_resp(StatusCode::OK, json!({ "ok": true }))
}

/// A Settings window is closing (sent by the page itself as it goes away). If it was the last one and nobody opens another within a few
/// seconds (a page refresh opens one straight away), the whole app stops, overlay window included.
async fn api_ui_closing(State(app): State<Shared>) -> Response {
    let was_last = app.ui_open.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).map_or(false, |prev| prev == 1);
    if was_last && app.lock().settings.quit_on_close {
        let app = app.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(4)).await;
            if app.ui_open.load(Ordering::SeqCst) == 0 && app.lock().settings.quit_on_close {
                write_settings_now(&app);
                std::process::exit(0);
            }
        });
    }
    json_resp(StatusCode::OK, json!({ "ok": true }))
}

async fn api_state(State(app): State<Shared>) -> Response {
    json_resp(StatusCode::OK, snapshot(&app.lock(), &app.cfg))
}

async fn api_heroes(State(app): State<Shared>) -> Response {
    let g = app.lock();
    let Some(ds) = &g.dataset else { return json_resp(StatusCode::OK, json!([])) };
    let mut v: Vec<(&u32, &coach_core::dataset::HeroInfo)> = ds.heroes.iter().collect();
    v.sort_by(|a, b| a.1.localized.cmp(&b.1.localized));
    json_resp(StatusCode::OK, json!(v.iter().map(|(id, h)| json!({ "id": id, "name": h.localized, "img": h.name, "attr": h.attr })).collect::<Vec<_>>()))
}

async fn api_raw(State(app): State<Shared>) -> Response {
    let g = app.lock();
    json_resp(StatusCode::OK, if g.last_raw.is_null() { json!({}) } else { g.last_raw.clone() })
}

const SETTABLE: [&str; 16] = ["bracket_lo", "bracket_hi", "team", "manual_ally", "manual_enemy", "manual_bans", "setup_done", "overlay_visible", "overlay_opacity", "show_draft", "auto_accept", "quit_on_close", "auto_update", "overlay_auto", "panel_left", "role"];

async fn api_settings(State(app): State<Shared>, body: Bytes) -> Response {
    let Ok(Value::Object(patch)) = serde_json::from_slice::<Value>(&body) else { return bad("send a JSON object") };
    let result = {
        let mut g = app.lock();
        let mut cur = serde_json::to_value(&g.settings).unwrap_or(Value::Null);
        for k in SETTABLE {
            if let Some(v) = patch.get(k) {
                cur[k] = v.clone(); // only these keys; the token can never be changed from a web page
            }
        }
        match serde_json::from_value::<Settings>(cur) {
            Err(_) => Err("a setting has the wrong type".to_string()),
            Ok(new) => match new.validate(g.dataset.as_deref()) {
                Err(e) => Err(e),
                Ok(()) => {
                    g.settings = new;
                    Ok(())
                }
            },
        }
    };
    match result {
        Err(e) => bad(&e),
        Ok(()) => {
            save_settings(&app);
            broadcast(&app);
            json_resp(StatusCode::OK, json!({ "ok": true }))
        }
    }
}

/// Hide / show the in-game panel. Called by the Ctrl+Alt+H hotkey thread of the overlay window, and usable by any local tool.
async fn api_overlay_toggle(State(app): State<Shared>) -> Response {
    {
        let mut g = app.lock();
        g.settings.overlay_visible = !g.settings.overlay_visible;
    }
    save_settings(&app);
    broadcast(&app);
    json_resp(StatusCode::OK, json!({ "ok": true }))
}

/// The helper thread of the exe asks this once in a while: is auto accept switched on?
async fn api_autoaccept(State(app): State<Shared>) -> Response {
    let on = app.lock().settings.auto_accept;
    json_resp(StatusCode::OK, json!({ "on": on }))
}

/// The helper tells us it just clicked ACCEPT, so Settings can show "last accepted ... ago".
async fn api_autoaccept_done(State(app): State<Shared>) -> Response {
    app.lock().accept_last = now_s();
    broadcast(&app);
    json_resp(StatusCode::OK, json!({ "ok": true }))
}

async fn api_install_gsi(State(app): State<Shared>, body: Bytes) -> Response {
    let _ = body; // no options accepted: a web page must never choose where files get written
    let token = app.lock().settings.token.clone();
    json_resp(StatusCode::OK, installer::install(app.cfg.port, &token, None))
}

/// Setup checklist for the Settings page: is the Dota config file there, is the launch option set (read-only look at Steam's file)?
async fn api_setup(State(app): State<Shared>) -> Response {
    let _ = &app;
    let (cfg, launch) = tokio::task::spawn_blocking(|| (installer::cfg_installed(), installer::launch_option_state())).await.unwrap_or((false, "unknown"));
    let autostart = tokio::task::spawn_blocking(installer::autostart_on).await.unwrap_or(false);
    json_resp(StatusCode::OK, json!({ "cfg": cfg, "launch_option": launch, "autostart": autostart }))
}

/// Switch "start with Windows" on or off: {"on": true|false}.
async fn api_autostart(State(app): State<Shared>, body: Bytes) -> Response {
    let _ = &app;
    let on = serde_json::from_slice::<Value>(&body).ok().and_then(|v| v["on"].as_bool());
    let Some(on) = on else { return bad("send {\"on\": true or false}") };
    let r = tokio::task::spawn_blocking(move || installer::set_autostart(on)).await.unwrap_or_else(|_| json!({ "ok": false, "error": "internal error" }));
    json_resp(StatusCode::OK, r)
}

/// Adds -gamestateintegration to Dota's launch options in Steam's own settings file (only while Steam is closed).
async fn api_launch_option(State(app): State<Shared>) -> Response {
    let _ = &app;
    let r = tokio::task::spawn_blocking(installer::set_launch_option).await.unwrap_or_else(|_| json!({ "ok": false, "error": "internal error" }));
    json_resp(StatusCode::OK, r)
}

// ---------- data refresh ----------
fn set_status(app: &Shared, v: Value) {
    app.lock().data_status = v;
    send_now(app);
}

/// Get a fresh dataset: first the daily ready-made file from our GitHub release, otherwise build it from OpenDota (slow).
pub async fn refresh_data(app: &Shared) {
    if app.cfg.demo {
        return;
    }
    {
        let mut g = app.lock();
        if g.data_busy {
            return;
        }
        g.data_busy = true;
    }
    set_status(app, json!({ "state": "downloading" }));
    let repo = app.cfg.update_repo.clone();
    let base = app.cfg.release_base.clone();
    let r = tokio::task::spawn_blocking(move || fetch::download_release(&repo, base.as_deref())).await.unwrap_or_else(|e| Err(e.to_string()));
    let result = match r {
        Ok(ds) => Ok(ds),
        Err(first) => {
            set_status(app, json!({ "state": "building", "done": 0, "total": 0, "note": format!("No ready-made data file ({first}). Building from OpenDota, this takes several minutes.") }));
            let api = app.cfg.od_api.clone();
            let pause = if api.starts_with("https://") { Duration::from_millis(1100) } else { Duration::from_millis(0) };
            let a2 = app.clone();
            tokio::task::spawn_blocking(move || {
                fetch::build(&api, pause, now_s(), |p| {
                    if p.done % 4 == 0 || p.done == p.total {
                        a2.lock().data_status = json!({ "state": "building", "done": p.done, "total": p.total });
                        send_now(&a2);
                    }
                })
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()))
        }
    };
    match result {
        Ok(ds) => {
            let _ = fetch::save(&ds, &app.cfg.dataset_file);
            {
                let mut g = app.lock();
                g.dataset = Some(Arc::new(ds));
                g.data_status = json!({ "state": "idle" });
                g.data_busy = false;
            }
        }
        Err(e) => {
            let mut g = app.lock();
            g.data_status = json!({ "state": "error", "error": e.chars().take(200).collect::<String>() });
            g.data_busy = false;
        }
    }
    send_now(app);
}

pub fn data_is_stale(app: &Shared) -> bool {
    let g = app.lock();
    match &g.dataset {
        None => true,
        Some(d) => d.generated_unix == 0 || now_s().saturating_sub(d.generated_unix) > 20 * 3600,
    }
}

async fn api_data_refresh(State(app): State<Shared>) -> Response {
    if app.cfg.demo {
        return bad("demo mode uses built-in test data");
    }
    let a = app.clone();
    tokio::spawn(async move { refresh_data(&a).await });
    json_resp(StatusCode::OK, json!({ "ok": true }))
}

// ---------- app updates ----------
pub async fn check_update(app: &Shared) -> Value {
    let repo = app.cfg.update_repo.clone();
    let r = tokio::task::spawn_blocking(move || updater::check(&repo)).await.unwrap_or_else(|e| Err(e.to_string()));
    let info = match r {
        Ok(v) => v,
        Err(e) => json!({ "configured": true, "current": updater::current_version(), "error": e }),
    };
    app.lock().update_info = info.clone();
    broadcast(app);
    info
}
async fn api_update_check(State(app): State<Shared>) -> Response {
    json_resp(StatusCode::OK, check_update(&app).await)
}
/// Download, check and swap the exe, then start the new copy and stop this one. Returns the new version.
pub async fn apply_update(app: &Shared) -> Result<(String, bool), String> {
    let repo = app.cfg.update_repo.clone();
    let version = tokio::task::spawn_blocking(move || updater::apply(&repo)).await.unwrap_or_else(|e| Err(e.to_string()))?;
    let updated = version != updater::current_version();
    if updated {
        write_settings_now(app);
        tokio::spawn(async {
            tokio::time::sleep(Duration::from_millis(800)).await;
            updater::spawn_new_copy();
            std::process::exit(0);
        });
    }
    Ok((version, updated))
}

async fn api_update_apply(State(app): State<Shared>) -> Response {
    match apply_update(&app).await {
        Ok((version, updated)) => json_resp(StatusCode::OK, json!({ "ok": true, "restarting": updated, "version": version })),
        Err(e) => json_resp(StatusCode::INTERNAL_SERVER_ERROR, json!({ "ok": false, "error": e })),
    }
}

// ---------- static pages (embedded in the exe) ----------
fn mime_of(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}

async fn static_files(method: Method, uri: Uri, headers: HeaderMap) -> Response {
    if method != Method::GET {
        return StatusCode::NOT_FOUND.into_response();
    }
    let rel = match uri.path() {
        "/" | "/overlay" => "overlay.html",
        "/settings" => "settings.html",
        p => p.trim_start_matches('/'),
    };
    match Assets::get(rel) {
        Some(f) => {
            let etag = format!("\"{}\"", f.metadata.sha256_hash().iter().take(8).map(|b| format!("{b:02x}")).collect::<String>());
            let mut resp = if headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok()) == Some(etag.as_str()) {
                StatusCode::NOT_MODIFIED.into_response()
            } else {
                let mut r = f.data.into_response();
                r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static(mime_of(rel)));
                r
            };
            resp.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            if let Ok(v) = HeaderValue::from_str(&etag) {
                resp.headers_mut().insert(ETAG, v);
            }
            resp
        }
        None => (StatusCode::NOT_FOUND, "Not found").into_response(),
    }
}

pub fn router(app: Shared) -> Router {
    Router::new()
        .route("/gsi", post(gsi_route))
        .route("/events", get(events))
        .route("/api/state", get(api_state))
        .route("/api/version", get(api_version))
        .route("/api/quit", post(api_quit))
        .route("/api/ui/open", post(api_ui_open))
        .route("/api/ui/closing", post(api_ui_closing))
        .route("/api/overlay", get(api_overlay))
        .route("/api/overlay/toggle", post(api_overlay_toggle))
        .route("/api/autoaccept", get(api_autoaccept))
        .route("/api/autoaccept/done", post(api_autoaccept_done))
        .route("/api/heroes", get(api_heroes))
        .route("/api/raw", get(api_raw))
        .route("/api/settings", post(api_settings))
        .route("/api/install-gsi", post(api_install_gsi))
        .route("/api/setup", get(api_setup))
        .route("/api/autostart", post(api_autostart))
        .route("/api/steam/launch-option", post(api_launch_option))
        .route("/api/data/refresh", post(api_data_refresh))
        .route("/api/update/check", get(api_update_check))
        .route("/api/update/apply", post(api_update_apply))
        .fallback(static_files)
        .layer(axum::extract::DefaultBodyLimit::max(1_000_000))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

/// Open a page in an app-style window (Edge --app mode = no tabs).
pub fn open_app(url: &str) {
    use std::process::Command;
    if cfg!(windows) {
        let edge = installer::quiet(Command::new("cmd").args(["/c", "start", "", "msedge", &format!("--app={url}")])).status();
        if edge.map(|s| !s.success()).unwrap_or(true) {
            let _ = installer::quiet(Command::new("cmd").args(["/c", "start", "", url])).status();
        }
    } else if cfg!(target_os = "macos") {
        let _ = Command::new("open").arg(url).spawn();
    } else {
        let _ = Command::new("xdg-open").arg(url).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(host: &str) -> Cfg {
        Cfg { port: 3838, host: host.into(), update_repo: updater::DEFAULT_REPO.into(), demo: true, data_dir: ".".into(), settings_file: "x.json".into(), dataset_file: "d.json".into(), od_api: String::new(), release_base: None }
    }
    fn headers(host: Option<&str>, origin: Option<&str>) -> HeaderMap {
        let mut h = HeaderMap::new();
        if let Some(v) = host {
            h.insert(HOST, v.parse().unwrap());
        }
        if let Some(v) = origin {
            h.insert(ORIGIN, v.parse().unwrap());
        }
        h
    }

    #[test]
    fn host_and_origin_rules() {
        let c = cfg("127.0.0.1");
        assert!(request_allowed(&c, &headers(Some("localhost:3838"), None)));
        assert!(request_allowed(&c, &headers(Some("127.0.0.1:3838"), Some("http://localhost:3838"))));
        assert!(!request_allowed(&c, &headers(Some("evil.example:3838"), None)), "DNS rebinding");
        assert!(!request_allowed(&c, &headers(Some("localhost:3838"), Some("http://evil.example"))), "cross-site page");
        assert!(!request_allowed(&c, &headers(Some("localhost:3838"), Some("null"))));
        assert!(!request_allowed(&c, &headers(Some("localhost:3838"), Some("https://localhost:3838"))));
        assert!(!request_allowed(&c, &headers(None, None)), "no Host header");
    }

    #[test]
    fn secrets_compare_exactly() {
        assert!(same_secret("abc", "abc"));
        assert!(!same_secret("abc", "abd"));
        assert!(!same_secret("abc", "ab"));
    }

    #[test]
    fn tokens_are_random_hex() {
        let (a, b) = (new_token(), new_token());
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn damaged_settings_file_does_not_stop_start_up() {
        let dir = std::env::temp_dir().join(format!("coach-set-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("s.json");
        std::fs::write(&f, "{ not json").unwrap();
        let s = load_settings(&f);
        assert!(s.token.len() >= 16);
        std::fs::write(&f, r#"{"token":"short","bracket_lo":9}"#).unwrap();
        let s = load_settings(&f);
        assert!(s.validate(None).is_ok() && s.token.len() >= 16);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
