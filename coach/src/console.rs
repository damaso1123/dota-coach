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

/// Register a system-wide hotkey (Ctrl + Alt + `vk`) and call `on_press` every time it is pressed, whatever program has focus
/// (Windows delivers it to us; the game never sees the keys). Blocks for ever once registered.
/// Returns false right away if Windows refused (another program already owns that key combination).
#[cfg_attr(not(feature = "window"), allow(dead_code))]
pub fn run_hotkey(vk: u32, on_press: impl Fn()) -> bool {
    #[cfg(windows)]
    unsafe {
        // MOD_ALT 0x1 | MOD_CONTROL 0x2 | MOD_NOREPEAT 0x4000
        if ffi::RegisterHotKey(core::ptr::null_mut(), 1, 0x1 | 0x2 | 0x4000, vk) == 0 {
            return false;
        }
        let mut m: ffi::Msg = core::mem::zeroed();
        while ffi::GetMessageW(&mut m, core::ptr::null_mut(), 0, 0) > 0 {
            if m.message == 0x0312 {
                on_press(); // WM_HOTKEY
            }
        }
        true
    }
    #[cfg(not(windows))]
    {
        let _ = (vk, on_press);
        false
    }
}
