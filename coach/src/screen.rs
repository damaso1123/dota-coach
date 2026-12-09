//! screen.rs - the optional "auto accept match" helper (Windows only, off by default).
//!
//! Every 1.5 s, and ONLY while the Dota 2 window is the one in front, it takes a picture of the screen (the same call a screenshot
//! tool uses), looks for the green ACCEPT button (core/src/accept.rs), and clicks it with a normal mouse click, then puts the
//! mouse back where it was. It never opens, reads or changes Dota's process or memory.

#[cfg(windows)]
mod win {
    use core::ffi::c_void;
    #[repr(C)]
    pub struct Point { pub x: i32, pub y: i32 }
    #[repr(C)]
    pub struct BitmapInfoHeader {
        pub size: u32, pub width: i32, pub height: i32, pub planes: u16, pub bit_count: u16,
        pub compression: u32, pub size_image: u32, pub xppm: i32, pub yppm: i32, pub clr_used: u32, pub clr_important: u32,
    }
    #[link(name = "user32")]
    extern "system" {
        pub fn GetDC(hwnd: *mut c_void) -> *mut c_void;
        pub fn ReleaseDC(hwnd: *mut c_void, dc: *mut c_void) -> i32;
        pub fn GetSystemMetrics(index: i32) -> i32;
        pub fn GetForegroundWindow() -> *mut c_void;
        pub fn GetWindowTextW(hwnd: *mut c_void, text: *mut u16, max: i32) -> i32;
        pub fn GetCursorPos(p: *mut Point) -> i32;
        pub fn SetCursorPos(x: i32, y: i32) -> i32;
        pub fn mouse_event(flags: u32, dx: u32, dy: u32, data: u32, extra: usize);
    }
    #[link(name = "gdi32")]
    extern "system" {
        pub fn CreateCompatibleDC(dc: *mut c_void) -> *mut c_void;
        pub fn CreateCompatibleBitmap(dc: *mut c_void, w: i32, h: i32) -> *mut c_void;
        pub fn SelectObject(dc: *mut c_void, obj: *mut c_void) -> *mut c_void;
        pub fn BitBlt(dst: *mut c_void, x: i32, y: i32, w: i32, h: i32, src: *mut c_void, sx: i32, sy: i32, rop: u32) -> i32;
        pub fn GetDIBits(dc: *mut c_void, bmp: *mut c_void, start: u32, lines: u32, bits: *mut c_void, info: *mut BitmapInfoHeader, usage: u32) -> i32;
        pub fn DeleteObject(obj: *mut c_void) -> i32;
        pub fn DeleteDC(dc: *mut c_void) -> i32;
    }

    pub fn dota_in_front() -> bool {
        unsafe {
            let w = GetForegroundWindow();
            if w.is_null() { return false; }
            let mut buf = [0u16; 128];
            let n = GetWindowTextW(w, buf.as_mut_ptr(), 128).max(0) as usize;
            String::from_utf16_lossy(&buf[..n]) == "Dota 2"
        }
    }

    /// The whole primary screen as top-down BGRA bytes.
    pub fn screenshot() -> Option<(usize, usize, Vec<u8>)> {
        unsafe {
            let (w, h) = (GetSystemMetrics(0), GetSystemMetrics(1)); // SM_CXSCREEN, SM_CYSCREEN
            if w <= 0 || h <= 0 { return None; }
            let screen = GetDC(core::ptr::null_mut());
            if screen.is_null() { return None; }
            let mem = CreateCompatibleDC(screen);
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(mem, bmp);
            let ok = BitBlt(mem, 0, 0, w, h, screen, 0, 0, 0x00CC_0020) != 0; // SRCCOPY
            let mut out = vec![0u8; (w * h * 4) as usize];
            let mut info = BitmapInfoHeader { size: 40, width: w, height: -h, planes: 1, bit_count: 32, compression: 0, size_image: 0, xppm: 0, yppm: 0, clr_used: 0, clr_important: 0 };
            let lines = if ok { GetDIBits(mem, bmp, 0, h as u32, out.as_mut_ptr() as *mut c_void, &mut info, 0) } else { 0 };
            SelectObject(mem, old);
            DeleteObject(bmp);
            DeleteDC(mem);
            ReleaseDC(core::ptr::null_mut(), screen);
            if lines == h { Some((w as usize, h as usize, out)) } else { None }
        }
    }

    /// Left click at (x, y), then put the mouse back where it was.
    pub fn click(x: i32, y: i32) {
        unsafe {
            let mut old = Point { x: 0, y: 0 };
            GetCursorPos(&mut old);
            SetCursorPos(x, y);
            std::thread::sleep(std::time::Duration::from_millis(80));
            mouse_event(0x0002, 0, 0, 0, 0); // LEFTDOWN
            std::thread::sleep(std::time::Duration::from_millis(60));
            mouse_event(0x0004, 0, 0, 0, 0); // LEFTUP
            std::thread::sleep(std::time::Duration::from_millis(80));
            SetCursorPos(old.x, old.y);
        }
    }
}

/// Start the watcher. `base` is the local server, e.g. http://127.0.0.1:3838/ ; the on/off switch lives in Settings.
#[cfg_attr(not(feature = "window"), allow(dead_code))]
pub fn spawn_auto_accept(base: String) {
    #[cfg(windows)]
    std::thread::spawn(move || {
        use coach_core::accept::{find_accept_button, Shot};
        let mut last_hit: Option<(usize, usize)> = None;
        let mut cooldown = 0u32;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            if cooldown > 0 { cooldown -= 1; last_hit = None; continue; }
            let on = ureq::get(&format!("{base}api/autoaccept")).timeout(std::time::Duration::from_secs(2)).call().ok().and_then(|r| r.into_string().ok()).map_or(false, |t| t.contains("\"on\":true"));
            if !on || !win::dota_in_front() { last_hit = None; continue; }
            let Some((w, h, px)) = win::screenshot() else { continue };
            match find_accept_button(&Shot { w, h, bgra: &px }) {
                // two looks in a row at the same spot, so one odd frame never clicks
                Some(p) if last_hit.map_or(false, |q| (q.0 as i32 - p.0 as i32).abs() < 12 && (q.1 as i32 - p.1 as i32).abs() < 12) => {
                    win::click(p.0 as i32, p.1 as i32);
                    let _ = ureq::post(&format!("{base}api/autoaccept/done")).set("Origin", base.trim_end_matches('/')).timeout(std::time::Duration::from_secs(2)).send_string("{}");
                    last_hit = None;
                    cooldown = 20; // about 30 s before it will look again
                }
                other => last_hit = other,
            }
        }
    });
    #[cfg(not(windows))]
    let _ = base;
}
