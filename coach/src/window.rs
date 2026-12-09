//! window.rs - the see-through, always-on-top, click-through overlay window (Windows build; compiled only with `--features window`).
//!
//! It is just a borderless transparent window that shows the coach page (http://localhost:PORT/). Mouse clicks pass straight
//! through it to Dota, so it never steals focus. Dota must be in Borderless Window mode, otherwise Windows will not draw
//! another window above a fullscreen game. Nothing here reads or draws into the game itself.

use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::window::WindowBuilder;
use wry::WebViewBuilder;

const WIDTH: f64 = 392.0 + 16.0;

/// Ctrl+Alt+H hides / shows the panel. A small thread watches those three keys and asks the local server to flip the setting.
/// Nothing is hooked into Dota or any other program; it is the same polling a normal hotkey tool does.
fn hotkey_thread(base: String) {
    std::thread::spawn(move || {
        // Left or right Ctrl / Alt both count: VK_LCONTROL 0xA2, VK_RCONTROL 0xA3, VK_LMENU 0xA4, VK_RMENU 0xA5, plus the generic ones, and 'H'
        let (ctrl, alt, h) = (0x11, 0x12, 0x48);
        let mut was_down = false;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(12)); // short polls so a quick keypress is never missed
            let ctrl_on = crate::console::key_down(ctrl) || crate::console::key_down(0xA2) || crate::console::key_down(0xA3);
            let alt_on = crate::console::key_down(alt) || crate::console::key_down(0xA4) || crate::console::key_down(0xA5);
            let down = ctrl_on && alt_on && crate::console::key_down(h);
            if down && !was_down {
                let _ = ureq::post(&format!("{base}api/overlay/toggle")).set("Origin", base.trim_end_matches('/')).timeout(std::time::Duration::from_secs(2)).send_string("{}");
            }
            was_down = down;
        }
    });
}

pub fn run(url: &str) -> ! {
    let base = url.split('?').next().unwrap_or(url).to_string();
    crate::screen::spawn_auto_accept(base.clone());
    hotkey_thread(base);
    let event_loop = EventLoop::new();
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
        if let Event::WindowEvent { event: WindowEvent::CloseRequested, .. } = event {
            *control_flow = ControlFlow::Exit;
        }
    })
}
