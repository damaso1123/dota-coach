//! console.rs - lets the Windows exe run WITHOUT a black console window (it looks alarming to non-technical users).
//!
//! The exe is built as a "windows" program (see the first line of main.rs), so nothing is shown when you double-click it.
//! Two things the console used to do are replaced here:
//!   * messages for the person: a normal message box (`message`), instead of text in a window nobody can see
//!   * `--install-gsi` and friends still print when you start the exe from a terminal (`attach_parent`)
//! Quitting is done from Settings (Quit button), because there is no window to close any more.

#[cfg(windows)]
mod ffi {
    use core::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
        pub fn AttachConsole(process_id: u32) -> i32;
    }
    #[repr(C)]
    pub struct Msg {
        pub hwnd: *mut c_void,
        pub message: u32,
        pub wparam: usize,
        pub lparam: isize,
        pub time: u32,
        pub pt_x: i32,
        pub pt_y: i32,
        pub private: u32,
    }
    #[link(name = "user32")]
    extern "system" {
        pub fn RegisterHotKey(hwnd: *mut c_void, id: i32, modifiers: u32, vk: u32) -> i32;
        pub fn GetMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32) -> i32;
        pub fn GetAsyncKeyState(vkey: i32) -> i16;
        pub fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
        pub fn GetWindowLongPtrW(hwnd: *mut c_void, index: i32) -> isize;
        pub fn SetWindowLongPtrW(hwnd: *mut c_void, index: i32, value: isize) -> isize;
        pub fn MessageBoxW(hwnd: *mut c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }
}

/// If we were started from a terminal, print into that terminal. Harmless (does nothing) when double-clicked.
pub fn attach_parent() {
    #[cfg(windows)]
    unsafe {
        ffi::AttachConsole(0xFFFF_FFFF); // ATTACH_PARENT_PROCESS
    }
}

/// Show a short message to the person. Also written to stderr for anyone running from a terminal.
pub fn message(title: &str, text: &str) {
    eprintln!("{title}: {text}");
    #[cfg(windows)]
    {
        let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
        let (t, c) = (wide(text), wide(title));
        // MB_OK | MB_ICONERROR | MB_SETFOREGROUND | MB_TOPMOST
        unsafe {
            ffi::MessageBoxW(core::ptr::null_mut(), t.as_ptr(), c.as_ptr(), 0x0 | 0x10 | 0x10000 | 0x40000);
        }
    }
}

/// Is this key held down right now (any window)? Only asks Windows for the key's state, like any hotkey tool; it never sees what is typed.
#[cfg_attr(not(feature = "window"), allow(dead_code))] // only the Windows overlay window (hotkey) uses it
pub fn key_down(vkey: i32) -> bool {
    #[cfg(windows)]
    unsafe {
        return (ffi::GetAsyncKeyState(vkey) as u16) & 0x8000 != 0;
    }
    #[cfg(not(windows))]
    {
        let _ = vkey;
        false
    }
}

/// Register system-wide hotkeys (Ctrl + Alt + each key in `vks`) and call `on_press(key)` every time one is pressed, whatever program has focus
/// (Windows delivers it to us; the game never sees the keys). Blocks for ever once registered.
/// Returns false right away if Windows refused (another program already owns that key combination).
#[cfg_attr(not(feature = "window"), allow(dead_code))]
pub fn run_hotkeys(vks: &[u32], on_press: impl Fn(u32)) -> bool {
    #[cfg(windows)]
    unsafe {
        // MOD_ALT 0x1 | MOD_CONTROL 0x2 | MOD_NOREPEAT 0x4000 (arrow keys may repeat, so they use no NOREPEAT)
        for (i, &vk) in vks.iter().enumerate() {
            let mods = if i == 0 { 0x1 | 0x2 | 0x4000 } else { 0x1 | 0x2 };
            let ok = ffi::RegisterHotKey(core::ptr::null_mut(), vk as i32, mods, vk) != 0;
            if i == 0 && !ok {
                return false; // the first key (hide / show) is the one that matters; the scroll keys are a bonus
            }
        }
        let mut m: ffi::Msg = core::mem::zeroed();
        while ffi::GetMessageW(&mut m, core::ptr::null_mut(), 0, 0) > 0 {
            if m.message == 0x0312 {
                on_press(m.wparam as u32); // WM_HOTKEY: wParam is the id we registered, which is the key code
            }
        }
        true
    }
    #[cfg(not(windows))]
    {
        let _ = (vks, on_press);
        false
    }
}

/// Make the overlay window a "tool window that never takes focus": no taskbar button, no Alt-Tab entry, and showing it never pulls
/// the keyboard away from Dota. (Click-through itself is already set by the window library.)
#[cfg_attr(not(feature = "window"), allow(dead_code))]
pub fn overlay_style(hwnd: isize) {
    #[cfg(windows)]
    unsafe {
        let h = hwnd as *mut core::ffi::c_void;
        // GWL_EXSTYLE = -20 ; WS_EX_TOOLWINDOW 0x80 | WS_EX_NOACTIVATE 0x0800_0000
        let cur = ffi::GetWindowLongPtrW(h, -20);
        ffi::SetWindowLongPtrW(h, -20, cur | 0x80 | 0x0800_0000);
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
    }
}

/// Show (without activating, so Dota keeps the keyboard) or hide the overlay window.
#[cfg_attr(not(feature = "window"), allow(dead_code))]
pub fn show_window(hwnd: isize, show: bool) {
    #[cfg(windows)]
    unsafe {
        // SW_SHOWNOACTIVATE 4, SW_HIDE 0
        ffi::ShowWindow(hwnd as *mut core::ffi::c_void, if show { 4 } else { 0 });
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd, show);
    }
}
