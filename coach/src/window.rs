//! window.rs - the see-through, always-on-top, click-through overlay window (Windows build; compiled only with `--features window`).
//!
//! It is just a borderless transparent window that shows the coach page (http://localhost:PORT/). Mouse clicks pass straight
//! through it to Dota, so it never steals focus. Dota must be in Borderless Window mode, otherwise Windows will not draw
//! another window above a fullscreen game. Nothing here reads or draws into the game itself.

use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use wry::WebViewBuilder;

const WIDTH: f64 = 392.0 + 16.0;

/// Ctrl+Alt+H hides / shows the panel, from inside Dota too. Uses a real Windows hotkey (works whichever program has focus);
/// only if Windows says that combination is taken does it fall back to watching the keys.
fn hotkey_thread(base: String) {
    std::thread::spawn(move || {
        let toggle = |base: &str| {
            let _ = ureq::post(&format!("{base}api/overlay/toggle")).set("Origin", base.trim_end_matches('/')).timeout(std::time::Duration::from_secs(2)).send_string("{}");
        };
        if crate::console::run_hotkey(0x48, || toggle(&base)) {
            return;
        }
        let mut was_down = false; // fallback: poll the keys
        loop {
            std::thread::sleep(std::time::Duration::from_millis(12));
            let on = |l: i32, r: i32, g: i32| crate::console::key_down(g) || crate::console::key_down(l) || crate::console::key_down(r);
            let down = on(0xA2, 0xA3, 0x11) && on(0xA4, 0xA5, 0x12) && crate::console::key_down(0x48);
            if down && !was_down {
                toggle(&base);
            }
            was_down = down;
        }
    });
}

pub fn run(url: &str) -> ! {
    // The helper threads talk to our own server by IP, never by the name "localhost": on Windows that name often tries IPv6 first, where
    // nothing listens, and the failed attempt eats the whole 2 s time limit, so the hotkey and the hide never reached the server.
    let base = url.split('?').next().unwrap_or(url).replace("//localhost:", "//127.0.0.1:");
    crate::screen::spawn_auto_accept(base.clone());
    hotkey_thread(base.clone());
    let event_loop = EventLoopBuilder::<bool>::with_user_event().build();
    // When the panel is hidden the whole window is hidden too, not just faded: a see-through window can still show as a pale box in
    // screenshots and recordings. The page fades out first (0.45 s), then the window goes; it comes back as soon as you show it again.
    let proxy = event_loop.create_proxy();
    std::thread::spawn(move || {
        let mut shown = true;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(250));
            let want = ureq::get(&format!("{base}api/overlay")).timeout(std::time::Duration::from_secs(2)).call().ok().and_then(|r| r.into_string().ok()).map(|t| !t.contains("\"visible\":false"));
            if let Some(w) = want {
                if w != shown {
                    if !w {
                        std::thread::sleep(std::time::Duration::from_millis(650)); // let the fade finish
                    }
                    shown = w;
                    let _ = proxy.send_event(w);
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

    // top-right corner of the main screen, a little below the top edge
    if let Some(m) = window.primary_monitor() {
        let size = m.size();
        let scale = m.scale_factor();
        let x = m.position().x + size.width as i32 - (WIDTH * scale) as i32 - 12;
        window.set_outer_position(PhysicalPosition::new(x, m.position().y + 40));
    }
    let _ = window.set_ignore_cursor_events(true); // clicks go to the game

    let allowed = url.to_string();
    let _webview = WebViewBuilder::new()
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
        .build(&window)
        .expect("could not create the web view (is the Microsoft Edge WebView2 runtime installed?)");

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => *control_flow = ControlFlow::Exit,
            Event::UserEvent(visible) => window.set_visible(visible),
            _ => {}
        }
    })
}
