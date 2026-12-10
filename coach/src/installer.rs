//! installer.rs - finds your Dota 2 folder and drops the GSI config file in it.
//! Dota reads gamestate_integration_*.cfg files on startup and starts POSTing to the "uri" inside.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "gamestate_integration_dotacoach.cfg";

pub fn cfg_text(port: u16, token: &str) -> String {
    format!(
        "\"Dota 2 Coach\"\n{{\n    \"uri\"       \"http://127.0.0.1:{port}/gsi\"\n    \"timeout\"   \"5.0\"\n    \"buffer\"    \"0.1\"\n    \"throttle\"  \"0.5\"\n    \"heartbeat\" \"10.0\"\n    \"data\"\n    {{\n        \"provider\"  \"1\"\n        \"map\"       \"1\"\n        \"player\"    \"1\"\n        \"hero\"      \"1\"\n        \"items\"     \"1\"\n        \"draft\"     \"1\"\n    }}\n    \"auth\"\n    {{\n        \"token\" \"{token}\"\n    }}\n}}\n"
    )
}

/// Run a command without flashing a console window on Windows.
#[cfg(windows)]
pub fn quiet(cmd: &mut std::process::Command) -> &mut std::process::Command {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000) // CREATE_NO_WINDOW
}
#[cfg(not(windows))]
pub fn quiet(cmd: &mut std::process::Command) -> &mut std::process::Command {
    cmd
}

/// Steam's main folder + any extra library folders listed in libraryfolders.vdf
fn steam_libraries() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default();

    if cfg!(windows) {
        // Steam stores its folder in the registry; `reg query` is the dependency-free way to read it
        if let Ok(out) = quiet(std::process::Command::new("reg").args(["query", r"HKCU\Software\Valve\Steam", "/v", "SteamPath"])).output() {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(line) = text.lines().find(|l| l.contains("SteamPath")) {
                if let Some(idx) = line.find("REG_SZ") {
                    roots.push(PathBuf::from(line[idx + 6..].trim()));
                }
            }
        }
        for var in ["ProgramFiles(x86)", "ProgramFiles"] {
            if let Some(p) = std::env::var_os(var) {
                roots.push(Path::new(&p).join("Steam"));
            }
        }
    } else if cfg!(target_os = "macos") {
        roots.push(home.join("Library/Application Support/Steam"));
    } else {
        roots.push(home.join(".steam/steam"));
        roots.push(home.join(".local/share/Steam"));
        roots.push(home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"));
    }

    // libraryfolders.vdf lists every drive where games are installed: lines like   "path"   "D:\\SteamLibrary"
    for r in roots.clone() {
        if let Ok(vdf) = std::fs::read_to_string(r.join("steamapps").join("libraryfolders.vdf")) {
            for line in vdf.lines() {
                let parts: Vec<&str> = line.split('"').collect();
                // a line like  <spaces>"path"<tabs>"D:\\SteamLibrary"  splits into ["<sp>", "path", "<tabs>", "D:\\SteamLibrary", ""]
                if parts.len() >= 4 && parts[1] == "path" {
                    roots.push(PathBuf::from(parts[3].replace("\\\\", "\\")));
                }
            }
        }
    }
    roots
}

pub fn find_dota_cfg_dirs() -> Vec<PathBuf> {
    steam_libraries()
        .into_iter()
        .map(|r| r.join("steamapps").join("common").join("dota 2 beta").join("game").join("dota").join("cfg"))
        .filter(|d| d.exists())
        .collect()
}

/// Writes the cfg. `dir` can be a custom path (the dota cfg folder or the gamestate_integration folder).
pub fn install(port: u16, token: &str, dir: Option<&str>) -> Value {
    let base = match dir.filter(|d| !d.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => match find_dota_cfg_dirs().into_iter().next() {
            Some(p) => p,
            None => return json!({ "ok": false, "error": "Could not find your Dota 2 install. Pass the path, or copy the file by hand." }),
        },
    };
    let folder = if base.file_name().map(|n| n == "gamestate_integration").unwrap_or(false) { base } else { base.join("gamestate_integration") };
    if let Err(e) = std::fs::create_dir_all(&folder) {
        return json!({ "ok": false, "error": e.to_string() });
    }
    let file = folder.join(FILE_NAME);
    match std::fs::write(&file, cfg_text(port, token)) {
        Ok(_) => json!({ "ok": true, "file": file.to_string_lossy() }),
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    }
}

// ---------- Dota launch option (-gamestateintegration) ----------
// Dota only sends game data when this launch option is set. Steam keeps launch options in
// Steam\userdata\<account>\config\localconfig.vdf; we add the flag there, but only while Steam is closed (Steam rewrites that file on exit).

pub const LAUNCH_FLAG: &str = "-gamestateintegration";

/// Is the Dota config file already in place?
pub fn cfg_installed() -> bool {
    find_dota_cfg_dirs().iter().any(|d| d.join("gamestate_integration").join(FILE_NAME).exists())
}

/// Every localconfig.vdf (one per Steam account that signed in on this PC).
fn localconfigs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for root in steam_libraries() {
        let ud = root.join("userdata");
        if let Ok(rd) = std::fs::read_dir(&ud) {
            for e in rd.flatten() {
                let f = e.path().join("config").join("localconfig.vdf");
                if f.is_file() && !out.contains(&f) {
                    out.push(f);
                }
            }
        }
    }
    out
}

/// What the text of a localconfig.vdf says about Dota's (app 570) launch options.
#[derive(Debug, PartialEq)]
pub enum Edit {
    AlreadySet,
    Changed(String),
    NoDotaEntry,
    CannotParse,
}

/// Pure text edit: add the flag to app 570's "LaunchOptions" (creating the line when missing). Keeps every other byte as it was.
pub fn add_launch_flag(vdf: &str) -> Edit {
    let eol = if vdf.contains("\r\n") { "\r\n" } else { "\n" };
    let lines: Vec<&str> = vdf.lines().collect();
    let mut stack: Vec<String> = Vec::new();
    let mut pending: Option<String> = None;
    let (mut open_line, mut depth570) = (None::<usize>, 0usize);
    let mut launch_line = None::<usize>;
    for (i, raw) in lines.iter().enumerate() {
        let t = raw.trim();
        if t == "{" {
            stack.push(pending.take().unwrap_or_default());
            let n = stack.len();
            if n >= 2 && open_line.is_none() && stack[n - 1] == "570" && stack[n - 2].eq_ignore_ascii_case("apps") {
                open_line = Some(i);
                depth570 = n;
            }
        } else if t == "}" {
            if open_line.is_some() && stack.len() == depth570 {
                break; // left the 570 block
            }
            stack.pop();
        } else if t.starts_with('"') {
            if t.contains("\\\"") {
                return Edit::CannotParse; // escaped quotes: do not guess
            }
            let parts: Vec<&str> = t.split('"').collect();
            if parts.len() >= 5 {
                if open_line.is_some() && stack.len() == depth570 && parts[1].eq_ignore_ascii_case("LaunchOptions") {
                    launch_line = Some(i);
                }
                pending = None;
            } else if parts.len() >= 2 {
                pending = Some(parts[1].to_string());
            }
        }
    }
    let Some(open) = open_line else { return Edit::NoDotaEntry };
    let mut new_lines: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    if let Some(i) = launch_line {
        let raw = lines[i];
        let parts: Vec<&str> = raw.split('"').collect();
        let cur = parts[3];
        if cur.split_whitespace().any(|w| w.eq_ignore_ascii_case(LAUNCH_FLAG)) {
            return Edit::AlreadySet;
        }
        let indent: String = raw.chars().take_while(|c| c.is_whitespace()).collect();
        let val = if cur.trim().is_empty() { LAUNCH_FLAG.to_string() } else { format!("{} {}", cur.trim(), LAUNCH_FLAG) };
        new_lines[i] = format!("{indent}\"LaunchOptions\"\t\t\"{val}\"");
    } else {
        let indent: String = lines[open].chars().take_while(|c| c.is_whitespace()).collect();
        new_lines.insert(open + 1, format!("{indent}\t\"LaunchOptions\"\t\t\"{LAUNCH_FLAG}\""));
    }
    let mut text = new_lines.join(eol);
    if vdf.ends_with('\n') {
        text.push_str(eol);
    }
    Edit::Changed(text)
}

/// "set" / "missing" / "unknown" (cannot find or read Steam's file). Read-only, safe while Steam runs.
pub fn launch_option_state() -> &'static str {
    let files = localconfigs();
    if files.is_empty() {
        return "unknown";
    }
    let mut any = false;
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        match add_launch_flag(&text) {
            Edit::AlreadySet => return "set",
            Edit::Changed(_) => any = true,
            _ => {}
        }
    }
    if any {
        "missing"
    } else {
        "unknown"
    }
}

#[cfg(windows)]
fn steam_running() -> bool {
    quiet(std::process::Command::new("tasklist").args(["/FI", "IMAGENAME eq steam.exe", "/NH"])).output().map(|o| String::from_utf8_lossy(&o.stdout).to_lowercase().contains("steam.exe")).unwrap_or(false)
}
#[cfg(not(windows))]
fn steam_running() -> bool {
    false
}

/// Writes the flag into Steam's settings (every account that has a Dota entry). Makes a one-time backup next to each file.
pub fn set_launch_option() -> Value {
    if steam_running() {
        return json!({ "ok": false, "steam_running": true, "error": "Steam is open. Close it completely first (Steam menu, then Exit, or right-click its tray icon, Exit), then press this again. Steam would overwrite the change otherwise." });
    }
    let files = localconfigs();
    if files.is_empty() {
        return json!({ "ok": false, "error": "Could not find Steam's settings file. Add the launch option by hand: Steam, Dota 2, Properties, Launch options." });
    }
    let (mut changed, mut already) = (0, 0);
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        match add_launch_flag(&text) {
            Edit::AlreadySet => already += 1,
            Edit::Changed(new) => {
                let backup = f.with_extension("vdf.coach-backup");
                if !backup.exists() {
                    let _ = std::fs::copy(&f, &backup);
                }
                if std::fs::write(&f, new).is_ok() {
                    changed += 1;
                }
            }
            _ => {}
        }
    }
    if changed > 0 {
        json!({ "ok": true, "changed": changed, "note": "Done. Now start Steam and Dota again." })
    } else if already > 0 {
        json!({ "ok": true, "already": true, "note": "It was already set." })
    } else {
        json!({ "ok": false, "error": "Steam's file has no Dota 2 entry yet. Add the launch option by hand once: Steam, Dota 2, Properties, Launch options." })
    }
}

#[cfg(test)]
mod launch_tests {
    use super::*;

    const SAMPLE: &str = "\"UserLocalConfigStore\"\n{\n\t\"Software\"\n\t{\n\t\t\"Valve\"\n\t\t{\n\t\t\t\"Steam\"\n\t\t\t{\n\t\t\t\t\"apps\"\n\t\t\t\t{\n\t\t\t\t\t\"730\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"-novid\"\n\t\t\t\t\t}\n\t\t\t\t\t\"570\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"LastPlayed\"\t\t\"1700000000\"\n\t\t\t\t\t}\n\t\t\t\t}\n\t\t\t}\n\t\t}\n\t}\n}\n";

    #[test]
    fn adds_a_missing_line_to_dota_only() {
        let Edit::Changed(t) = add_launch_flag(SAMPLE) else { panic!("expected a change") };
        assert!(t.contains("\"570\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"-gamestateintegration\"\n"));
        assert!(t.contains("\"LaunchOptions\"\t\t\"-novid\"")); // CS untouched
        assert_eq!(add_launch_flag(&t), Edit::AlreadySet);
    }

    #[test]
    fn appends_to_existing_options() {
        let s = SAMPLE.replace("\"LastPlayed\"\t\t\"1700000000\"", "\"LaunchOptions\"\t\t\"-novid -console\"");
        let Edit::Changed(t) = add_launch_flag(&s) else { panic!("expected a change") };
        assert!(t.contains("\"-novid -console -gamestateintegration\""));
        assert_eq!(t.matches("-gamestateintegration").count(), 1);
    }

    #[test]
    fn keeps_windows_line_endings_and_handles_odd_files() {
        let crlf = SAMPLE.replace('\n', "\r\n");
        let Edit::Changed(t) = add_launch_flag(&crlf) else { panic!("expected a change") };
        assert!(!t.replace("\r\n", "").contains('\n'));
        assert_eq!(add_launch_flag("\"x\"\n{\n}\n"), Edit::NoDotaEntry);
        assert_eq!(add_launch_flag(&SAMPLE.replace("-novid", "say \\\"hi\\\"")), Edit::CannotParse);
    }
}

// ---------- start with Windows (optional) ----------
#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

/// Is the coach set to start when you sign in to Windows?
pub fn autostart_on() -> bool {
    #[cfg(windows)]
    {
        return quiet(std::process::Command::new("reg").args(["query", RUN_KEY, "/v", "DotaCoach"])).output().map(|o| o.status.success()).unwrap_or(false);
    }
    #[cfg(not(windows))]
    false
}

/// Turn "start with Windows" on or off (a normal per-user Run entry; no admin rights, easy to remove in Task Manager, Startup apps).
pub fn set_autostart(on: bool) -> Value {
    #[cfg(windows)]
    {
        let ok = if on {
            let Ok(exe) = std::env::current_exe() else { return json!({ "ok": false, "error": "cannot find the exe" }) };
            let cmd = format!("\"{}\" --no-open", exe.display());
            quiet(std::process::Command::new("reg").args(["add", RUN_KEY, "/v", "DotaCoach", "/t", "REG_SZ", "/d", &cmd, "/f"])).status().map(|s| s.success()).unwrap_or(false)
        } else {
            quiet(std::process::Command::new("reg").args(["delete", RUN_KEY, "/v", "DotaCoach", "/f"])).status().map(|s| s.success()).unwrap_or(false) || !autostart_on()
        };
        return if ok { json!({ "ok": true, "on": on }) } else { json!({ "ok": false, "error": "Windows refused the change" }) };
    }
    #[cfg(not(windows))]
    {
        let _ = on;
        json!({ "ok": false, "error": "Start with Windows only works on Windows" })
    }
}
