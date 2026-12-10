//! window.rs - the see-through, always-on-top, click-through overlay window (Windows build; compiled only with `--features window`).
//!
//! It is just a borderless transparent window that shows the coach page (http://localhost:PORT/). Mouse clicks pass straight
//! through it to Dota, so it never steals focus. Dota must be in Borderless Window mode, otherwise Windows will not draw
//! another window above a fullscreen game. Nothing here reads or draws into the game itself.

use tao::dpi::{LogicalSize, PhysicalSize};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use wry::WebViewBuilder;

const WIDTH: f64 = 408.0; // only the first size; the window is then stretched over the whole screen

/// What the helper threads ask the window to do (the window itself may only be touched from the main thread).
enum Cmd {
    Show(bool),
    Scroll(i32),
}

const VK_H: u32 = 0x48;
const VK_UP: u32 = 0x26;
const VK_DOWN: u32 = 0x28;
const VK_PGUP: u32 = 0x21; // Ctrl+Alt+PageUp / PageDown also scroll: some graphics drivers own Ctrl+Alt+arrows
const VK_PGDN: u32 = 0x22;
const SCROLL_STEP: i32 = 260;

/// Ctrl+Alt+H hides / shows the panel, Ctrl+Alt+Up / Down scroll it (the window ignores the mouse, so the mouse wheel goes to the game).
/// Uses real Windows hotkeys (work whichever program has focus); only if Windows says Ctrl+Alt+H is taken does it fall back to watching the keys.
fn hotkey_thread(base: String, proxy: tao::event_loop::EventLoopProxy<Cmd>) {
    std::thread::spawn(move || {
        let toggle = |base: &str| {
            let _ = ureq::post(&format!("{base}api/overlay/toggle")).set("Origin", base.trim_end_matches('/')).timeout(std::time::Duration::from_secs(2)).send_string("{}");
        };
        let scroll_proxy = proxy.clone();
        if crate::console::run_hotkeys(&[VK_H, VK_UP, VK_DOWN, VK_PGUP, VK_PGDN], |vk| match vk {
            VK_H => toggle(&base),
            VK_UP | VK_PGUP => {
                let _ = scroll_proxy.send_event(Cmd::Scroll(-SCROLL_STEP));
            }
            VK_DOWN | VK_PGDN => {
                let _ = scroll_proxy.send_event(Cmd::Scroll(SCROLL_STEP));
            }
            _ => {}
        }) {
            return;
        }
        let mut was = [false; 5]; // fallback: poll the keys
        loop {
            std::thread::sleep(std::time::Duration::from_millis(12));
            let on = |l: i32, r: i32, g: i32| crate::console::key_down(g) || crate::console::key_down(l) || crate::console::key_down(r);
            let mods = on(0xA2, 0xA3, 0x11) && on(0xA4, 0xA5, 0x12);
            for (i, vk) in [VK_H, VK_UP, VK_DOWN, VK_PGUP, VK_PGDN].into_iter().enumerate() {
                let down = mods && crate::console::key_down(vk as i32);
                if down && !was[i] {
                    match vk {
                        VK_H => toggle(&base),
                        VK_UP | VK_PGUP => {
                            let _ = proxy.send_event(Cmd::Scroll(-SCROLL_STEP));
                        }
                        _ => {
                            let _ = proxy.send_event(Cmd::Scroll(SCROLL_STEP));
                        }
                    }
                }
                was[i] = down;
            }
        }
    });
}

pub fn run(url: &str) -> ! {
    // The helper threads talk to our own server by IP, never by the name "localhost": on Windows that name often tries IPv6 first, where
    // nothing listens, and the failed attempt eats the whole 2 s time limit, so the hotkey and the hide never reached the server.
    let base = url.split('?').next().unwrap_or(url).replace("//localhost:", "//127.0.0.1:");
    crate::screen::spawn_auto_accept(base.clone());
    let event_loop = EventLoopBuilder::<Cmd>::with_user_event().build();
    hotkey_thread(base.clone(), event_loop.create_proxy());
    // The window is shown only when it should be: the panel is switched on AND (Dota is sending match data, or "always show" is chosen,
    // or the app has only just started, so you can see that it works). Otherwise the whole window is hidden, not just faded: a see-through
    // window can show as a pale box in screenshots. The page fades out first (0.45 s) when you hide it yourself.
    let proxy = event_loop.create_proxy();
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let mut shown = true;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(250));
            let st = ureq::get(&format!("{base}api/overlay")).timeout(std::time::Duration::from_secs(2)).call().ok().and_then(|r| r.into_json::<serde_json::Value>().ok());
            if let Some(st) = st {
                let visible = st["visible"].as_bool().unwrap_or(true);
                let auto = st["auto"].as_bool().unwrap_or(false);
                let active = st["active"].as_bool().unwrap_or(false);
                let w = visible && (!auto || active || started.elapsed().as_secs() < 25);
                if w != shown {
                    if !w && !visible {
                        std::thread::sleep(std::time::Duration::from_millis(650)); // let the fade finish
                    }
                    shown = w;
                    let _ = proxy.send_event(Cmd::Show(w));
                }
            }
        }
    });
    let window = WindowBuilder::new()
        .with_title("Dota 2 Coach")
        .with_transparent(true)
        .with_decorations(false)
        .with_always_on_top(true)
        .with_resizable(false)
        .with_inner_size(LogicalSize::new(WIDTH, 900.0))
        .build(&event_loop)
        .expect("could not create the overlay window");

    // Cover the whole main screen like a real in-game overlay (see-through and click-through everywhere); the panel itself sits in the
    // top corner, drawn by the page. One pixel short of the full height so Windows never treats it as a full-screen program.
    if let Some(m) = window.primary_monitor() {
        window.set_outer_position(m.position());
        let size = m.size();
        window.set_inner_size(PhysicalSize::new(size.width, size.height.saturating_sub(1)));
    }
    let _ = window.set_ignore_cursor_events(true); // clicks go to the game
    #[cfg(windows)]
    {
        use tao::platform::windows::WindowExtWindows;
        crate::console::overlay_style(window.hwnd()); // no taskbar button, never takes the keyboard from Dota
        crate::console::show_window(window.hwnd(), false); // hide and show once so Windows applies the tool-window style (drops the taskbar button)
        crate::console::show_window(window.hwnd(), true);
    }

    let allowed = url.to_string();
    let webview = WebViewBuilder::new()
        .with_url(url)
        .with_transparent(true)
        // the window may only ever show our own local page
        .with_navigation_handler(move |u| u.starts_with(&allowed))
        .with_new_window_req_handler(|u| {
            // links such as "Settings" open in a normal app window, not inside the overlay
            if u.starts_with("http://localhost:") {
                crate::server::open_app(&u);
            }
            false
        })
        .build(&window);
    let webview = match webview {
        Ok(w) => w,
        Err(e) => {
            // No WebView2 (older Windows 10): say so once, then keep the coach running so Settings (in the browser) and updates still work.
            crate::console::message("Dota 2 Coach", &format!("The in-game panel needs the Microsoft Edge WebView2 runtime, which could not start ({e}).\n\nInstall it from https://developer.microsoft.com/microsoft-edge/webview2/ (Evergreen Standalone Installer), then start the coach again. Settings still work in the meantime."));
            window.set_visible(false);
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3600));
            }
        }
    };

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => *control_flow = ControlFlow::Exit,
            Event::UserEvent(Cmd::Show(visible)) => {
                #[cfg(windows)]
                {
                    use tao::platform::windows::WindowExtWindows;
                    crate::console::show_window(window.hwnd(), visible); // shown without taking focus from Dota
                }
                #[cfg(not(windows))]
                window.set_visible(visible);
            }
            Event::UserEvent(Cmd::Scroll(dy)) => {
                let _ = webview.evaluate_script(&format!("window.__coachScroll&&window.__coachScroll({dy})"));
            }
            _ => {}
        }
    })
}
