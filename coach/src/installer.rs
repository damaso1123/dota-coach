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
