use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppConfig {
    pub output_path: String,
    pub blender_path: String,
    pub osgconv_path: String,
    pub include_textures: bool,
    pub include_animations: bool,
    pub include_materials: bool,
    pub unscramble_textures: bool,
    pub formats: Vec<String>,
    /// Allow AI agents to execute MCP tools via `Fetch3D.exe --mcp`.
    #[serde(default = "default_true")]
    pub mcp_enabled: bool,
}

fn default_true() -> bool {
    true
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            output_path: default_output_dir().to_string_lossy().into_owned(),
            blender_path: detect_blender().unwrap_or_default(),
            osgconv_path: detect_osgconv().unwrap_or_default(),
            include_textures: true,
            include_animations: true,
            include_materials: true,
            unscramble_textures: true,
            formats: vec!["blend".into(), "gltf".into(), "glb".into()],
            mcp_enabled: true,
        }
    }
}

impl AppConfig {
    pub fn load() -> Self {
        let path = config_file(false);
        match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<AppConfig>(&text) {
                Ok(cfg) => cfg,
                Err(_) => AppConfig::default(),
            },
            Err(_) => AppConfig::default(),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let path = config_file(true);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        crate::net::write_atomic(&path, text.as_bytes())
    }

    pub fn wants(&self, format: &str) -> bool {
        self.formats.iter().any(|f| f.eq_ignore_ascii_case(format))
    }
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn app_data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Fetch3D")
}

fn config_file(for_write: bool) -> PathBuf {
    // Portable first: sit next to the exe. Fall back to %APPDATA% when the exe dir is read-only.
    let beside = exe_dir().join("fetch3d_config.json");
    if beside.exists() {
        return beside;
    }
    let legacy = exe_dir().join("modforge_config.json");
    if legacy.exists() {
        return legacy;
    }
    if for_write {
        let probe = exe_dir().join(format!(".fetch3d_write_probe_{}", std::process::id()));
        if std::fs::write(&probe, b"").is_ok() {
            let _ = std::fs::remove_file(&probe);
            return beside;
        }
    }
    app_data_dir().join("fetch3d_config.json")
}

pub fn default_output_dir() -> PathBuf {
    let home = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("Fetch3D").join("Models")
}

pub fn detect_blender() -> Option<String> {
    if let Some(found) = which("blender.exe") {
        return Some(found);
    }
    let roots = [
        PathBuf::from(r"C:\Program Files\Blender Foundation"),
        PathBuf::from(r"C:\Program Files (x86)\Blender Foundation"),
    ];
    let mut candidates: Vec<PathBuf> = Vec::new();
    for root in roots {
        if let Ok(entries) = std::fs::read_dir(&root) {
            for entry in entries.flatten() {
                let dir = entry.path();
                let exe = dir.join("blender.exe");
                if exe.is_file() {
                    candidates.push(exe);
                }
            }
        }
        let flat = root.join("Blender").join("blender.exe");
        if flat.is_file() {
            candidates.push(flat);
        }
    }
    for steam in [
        r"C:\Program Files (x86)\Steam\steamapps\common\Blender\blender.exe",
        r"C:\Program Files\Steam\steamapps\common\Blender\blender.exe",
        r"D:\SteamLibrary\steamapps\common\Blender\blender.exe",
        r"E:\SteamLibrary\steamapps\common\Blender\blender.exe",
    ] {
        let p = PathBuf::from(steam);
        if p.is_file() {
            candidates.push(p);
        }
    }
    // Check Windows Registry App Paths for custom/installer locations.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        for key in [
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\blender.exe",
            r"HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\blender.exe",
        ] {
            if let Ok(out) = std::process::Command::new("reg")
                .args(["query", key, "/ve"])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
            {
                if out.status.success() {
                    let txt = String::from_utf8_lossy(&out.stdout);
                    for line in txt.lines() {
                        if let Some(pos) = line.find("REG_SZ") {
                            let raw = line[pos + 6..].trim().trim_matches('"');
                            let p = PathBuf::from(raw);
                            if p.is_file() {
                                candidates.push(p);
                            }
                        }
                    }
                }
            }
        }
    }
    // Newest install wins numerically (e.g. Blender 4.10 > 4.2, 10.0 > 2.0).
    candidates.sort_by_key(|p| {
        p.parent()
            .and_then(|d| d.file_name())
            .map(|n| {
                let s = n.to_string_lossy();
                let mut nums = s
                    .split(|c: char| !c.is_ascii_digit())
                    .filter_map(|t| t.parse::<u32>().ok());
                (nums.next().unwrap_or(0), nums.next().unwrap_or(0), nums.next().unwrap_or(0))
            })
            .unwrap_or((0, 0, 0))
    });
    candidates.pop().map(|p| p.to_string_lossy().into_owned())
}

pub fn detect_osgconv() -> Option<String> {
    let exe = exe_dir();
    // Packaged builds keep osgconv beside the app; dev builds may run from target/release
    // outside the repo, so also check current_dir and compile-time manifest dir.
    let mut roots = vec![exe.clone(), exe.join("..").join("..")];
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd);
    }
    roots.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")));
    for root in roots {
        for candidate in [
            root.join("osgconv").join("osgconv.exe"),
            root.join("osgconv.exe"),
        ] {
            if candidate.is_file() {
                let raw = candidate
                    .canonicalize()
                    .unwrap_or(candidate)
                    .to_string_lossy()
                    .into_owned();
                let clean = if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
                    format!(r"\\{rest}")
                } else {
                    raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string()
                };
                return Some(clean);
            }
        }
    }
    None
}

/// Locate Node.js: prefer the copy bundled inside the installer (`node\node.exe`
/// or beside the exe) so public installs work offline without modifying `PATH`.
pub fn find_node() -> Option<PathBuf> {
    let exe = exe_dir();
    for candidate in [
        exe.join("node").join("node.exe"),
        exe.join("node.exe"),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    which("node.exe")
        .or_else(|| which("node"))
        .map(PathBuf::from)
}

fn which(exe: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(exe);
        if candidate.is_file() {
            return Some(candidate.to_string_lossy().into_owned());
        }
    }
    None
}
