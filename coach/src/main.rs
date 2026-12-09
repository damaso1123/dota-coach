// Release builds on Windows are "windows" programs: no black console window. See console.rs for what replaces it.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! Dota 2 Coach - single-exe version.
//!
//! Run:  dota-coach                 double-click: installs the Dota config, opens the overlay
//!       dota-coach --demo          built-in test data (clearly marked), no internet needed
//!       dota-coach --build-dataset FILE   build the data file from OpenDota and quit (what the daily GitHub job runs)
//!       dota-coach --install-gsi [dota cfg folder]
//! Flags: --port N  --data DIR  --no-open  --update-repo owner/name  --window (needs a build with the "window" feature)

mod console;
mod fetch;
mod installer;
mod screen;
mod server;
mod updater;
#[cfg(feature = "window")]
mod window;

use std::future::IntoFuture;
use std::time::Duration;

/// Is another copy of THIS app already answering on the port? (Its /api/version reply looks like {"version":"x.y.z"}.)
async fn already_running(port: u16) -> bool {
    tokio::task::spawn_blocking(move || {
        ureq::get(&format!("http://127.0.0.1:{port}/api/version")).timeout(Duration::from_secs(2)).call().ok().and_then(|r| r.into_string().ok()).map_or(false, |b| b.contains("\"version\""))
    })
    .await
    .unwrap_or(false)
}

#[tokio::main]
async fn main() {
    console::attach_parent();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let flag = |n: &str| argv.iter().any(|a| a == n);
    let opt = |n: &str| -> Option<String> {
        let i = argv.iter().position(|a| a == n)?;
        argv.get(i + 1).filter(|v| !v.starts_with("--")).cloned()
    };

    // Daily data job: build the dataset file and quit. No server, no window.
    if let Some(out) = opt("--build-dataset") {
        let api = std::env::var("OPENDOTA_API").unwrap_or_else(|_| fetch::DEFAULT_API.into());
        let pause = if api.starts_with("https://") { Duration::from_millis(1100) } else { Duration::ZERO };
        let r = fetch::build(&api, pause, server::now_ms() / 1000, |p| {
            if p.done % 10 == 0 || p.done == p.total {
                println!("  {}/{} heroes", p.done, p.total);
            }
        });
        match r {
            Ok(ds) => {
                fetch::save(&ds, std::path::Path::new(&out)).expect("could not write the dataset file");
                println!("Dataset for patch {} written to {out}", ds.patch);
                return;
            }
            Err(e) => {
                eprintln!("Could not build the dataset: {e}");
                std::process::exit(1);
            }
        }
    }

    let port: u16 = opt("--port").or_else(|| std::env::var("PORT").ok()).and_then(|p| p.parse().ok()).unwrap_or(3838);
    let host = "127.0.0.1".to_string(); // only this PC can reach the coach; there is deliberately no option to open it to the network
    let demo = flag("--demo");
    let restarted = flag("--restarted");
    let explicit = argv.iter().any(|a| a != "--restarted");
    let auto_install = flag("--auto-install") || !explicit;
    let open = (flag("--open") || !explicit) && !flag("--no-open") && !restarted;

    let data_dir = opt("--data")
        .or_else(|| std::env::var("DATA_DIR").ok())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.join("data"))).unwrap_or_else(|| "data".into()));
    let _ = std::fs::create_dir_all(&data_dir);
    updater::cleanup_old();

    let update_repo = opt("--update-repo").unwrap_or_else(|| updater::DEFAULT_REPO.to_string());
    if !updater::valid_repo(&update_repo) {
        eprintln!("--update-repo must look like owner/name");
        std::process::exit(2);
    }
    let od_api = std::env::var("OPENDOTA_API").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| fetch::DEFAULT_API.into());
    let cfg = server::Cfg {
        port,
        host: host.clone(),
        update_repo,
        demo,
        settings_file: data_dir.join(if demo { "settings.demo.json" } else { "settings.json" }),
        dataset_file: data_dir.join("dataset.json"),
        data_dir,
        od_api,
        release_base: std::env::var("COACH_RELEASE_BASE").ok().filter(|s| !s.is_empty()),
    };
    let app = server::new_app(cfg);

    if flag("--install-gsi") {
        let token = app.lock().settings.token.clone();
        let r = installer::install(port, &token, opt("--install-gsi").as_deref());
        if r["ok"] == true {
            println!("GSI config written to:\n  {}\nNow add  -gamestateintegration  to Dota 2's Steam launch options and restart Dota.", r["file"].as_str().unwrap_or(""));
        } else {
            println!("{}", r["error"].as_str().unwrap_or("failed"));
        }
        server::write_settings_now(&app);
        std::process::exit(if r["ok"] == true { 0 } else { 1 });
    }

    let addr = format!("{host}:{port}");
    let mut listener = None;
    for _ in 0..40 {
        match tokio::net::TcpListener::bind(&addr).await {
            Ok(l) => {
                listener = Some(l);
                break;
            }
            Err(_) if restarted => tokio::time::sleep(Duration::from_millis(250)).await,
            Err(e) => {
                // Started a second time? Then just reopen Settings of the copy that is already running.
                if already_running(port).await {
                    if open {
                        server::open_app(&format!("http://localhost:{port}/settings"));
                    }
                    std::process::exit(0);
                }
                console::message("Dota 2 Coach", &format!("Could not start on {addr}: {e}\n\nSomething else is using this port. Close it, or start the coach with --port 3839."));
                std::process::exit(1);
            }
        }
    }
    let Some(listener) = listener else { std::process::exit(1) };
    let serving = tokio::spawn(axum::serve(listener, server::router(app.clone())).into_future());
    server::write_settings_now(&app);

    {
        let a = app.clone();
        tokio::spawn(async move {
            let mut t = tokio::time::interval(Duration::from_secs(2));
            loop {
                t.tick().await;
                server::silence_check(&a);
            }
        });
        let a = app.clone();
        tokio::spawn(async move {
            // fresh data at start and whenever the file is older than ~20 h (checked every hour)
            let mut t = tokio::time::interval(Duration::from_secs(3600));
            loop {
                t.tick().await;
                if server::data_is_stale(&a) {
                    server::refresh_data(&a).await;
                }
            }
        });
        let a = app.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(4)).await;
            let mut t = tokio::time::interval(Duration::from_secs(6 * 3600));
            loop {
                t.tick().await;
                if !a.cfg.demo {
                    let info = server::check_update(&a).await;
                    // Install by itself, but only when you are not in a match, and never twice for the same version.
                    let idle = { let g = a.lock(); g.settings.auto_update && g.live.phase == coach_core::live::Phase::Idle };
                    if idle && info["available"] == true {
                        let _ = server::apply_update(&a).await; // restarts the app on success
                    }
                }
            }
        });
    }

    if auto_install && !demo {
        let token = app.lock().settings.token.clone();
        let r = installer::install(port, &token, None);
        match r["file"].as_str() {
            Some(f) if r["ok"] == true => println!("  GSI config installed: {f}"),
            _ => println!("  (Dota folder not found yet - open Settings and press 'Install Dota config')"),
        }
    }

    println!("\n  Dota 2 Coach v{} {}\n", updater::current_version(), if demo { "(DEMO DATA)" } else { "" });
    println!("  Overlay  : http://localhost:{port}/");
    println!("  Settings : http://localhost:{port}/settings\n");
    println!("  Running in the background. Stop it with the Quit button in Settings.\n");

    // Open Settings first (it explains the Dota setup), then the overlay window takes over this thread.
    if open {
        server::open_app(&format!("http://localhost:{port}/settings"));
    }
    #[cfg(feature = "window")]
    if flag("--window") || !explicit {
        // The window needs the main thread; the server keeps running on tokio's worker threads.
        window::run(&format!("http://localhost:{port}/?overlay=1")); // never returns
    }

    if let Ok(Err(e)) = serving.await {
        eprintln!("server stopped: {e}");
    }
}
