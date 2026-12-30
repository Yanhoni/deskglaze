//! 内置同款插件与 3D 玻璃回收站图标，首次启动自动释放到数据目录（绝不覆盖已有文件）。
use std::path::Path;

pub const DEFAULT_PLUGINS: [&str; 9] = [
    "island",
    "dock-clock",
    "todo",
    "dock-music",
    "snow",
    "ports",
    "quota-island",
    "year-progress",
    "links",
];

pub const DEFAULT_PLUGIN_ORDER: [&str; 11] = [
    "island",
    "dock-clock",
    "todo",
    "pomodoro",
    "dock-music",
    "netspeed",
    "snow",
    "ports",
    "quota-island",
    "year-progress",
    "links",
];

const FILES: &[(&str, &[u8])] = &[
    ("assets/bin_empty.png", include_bytes!("../bundled/assets/bin_empty.png")),
    ("assets/bin_full.png", include_bytes!("../bundled/assets/bin_full.png")),
    ("plugins/dock-clock/plugin.ini", include_bytes!("../bundled/plugins/dock-clock/plugin.ini")),
    ("plugins/dock-music/plugin.ini", include_bytes!("../bundled/plugins/dock-music/plugin.ini")),
    ("plugins/island/plugin.ini", include_bytes!("../bundled/plugins/island/plugin.ini")),
    ("plugins/links/plugin.ini", include_bytes!("../bundled/plugins/links/plugin.ini")),
    ("plugins/netspeed/plugin.ini", include_bytes!("../bundled/plugins/netspeed/plugin.ini")),
    ("plugins/pomodoro/plugin.ini", include_bytes!("../bundled/plugins/pomodoro/plugin.ini")),
    ("plugins/pomodoro/pomodoro.ps1", include_bytes!("../bundled/plugins/pomodoro/pomodoro.ps1")),
    ("plugins/ports/plugin.ini", include_bytes!("../bundled/plugins/ports/plugin.ini")),
    ("plugins/ports/ports.ps1", include_bytes!("../bundled/plugins/ports/ports.ps1")),
    ("plugins/quota-island/antigravity.png", include_bytes!("../bundled/plugins/quota-island/antigravity.png")),
    ("plugins/quota-island/claude-status.ps1", include_bytes!("../bundled/plugins/quota-island/claude-status.ps1")),
    ("plugins/quota-island/claude.png", include_bytes!("../bundled/plugins/quota-island/claude.png")),
    ("plugins/quota-island/codex-light.png", include_bytes!("../bundled/plugins/quota-island/codex-light.png")),
    ("plugins/quota-island/codex.png", include_bytes!("../bundled/plugins/quota-island/codex.png")),
    ("plugins/quota-island/limits.ps1", include_bytes!("../bundled/plugins/quota-island/limits.ps1")),
    ("plugins/quota-island/main.js", include_bytes!("../bundled/plugins/quota-island/main.js")),
    ("plugins/quota-island/plugin.ini", include_bytes!("../bundled/plugins/quota-island/plugin.ini")),
    ("plugins/quota-island/read.ps1", include_bytes!("../bundled/plugins/quota-island/read.ps1")),
    ("plugins/quota-island/README.md", include_bytes!("../bundled/plugins/quota-island/README.md")),
    ("plugins/snow/main.js", include_bytes!("../bundled/plugins/snow/main.js")),
    ("plugins/snow/plugin.ini", include_bytes!("../bundled/plugins/snow/plugin.ini")),
    ("plugins/todo/plugin.ini", include_bytes!("../bundled/plugins/todo/plugin.ini")),
    ("plugins/todo/todo.ps1", include_bytes!("../bundled/plugins/todo/todo.ps1")),
    ("plugins/year-progress/plugin.ini", include_bytes!("../bundled/plugins/year-progress/plugin.ini")),
    ("plugins/year-progress/year.ps1", include_bytes!("../bundled/plugins/year-progress/year.ps1")),
];

pub fn ensure_installed(data_dir: &Path) {
    for (rel, bytes) in FILES {
        let dst = data_dir.join(rel);
        if dst.exists() {
            // 安全就地升级旧版内置脚本（如从 v0.2.3-custom 升级）：仅当缺少关键修复标记时覆盖
            let need_upgrade = match *rel {
                "plugins/snow/main.js" => std::fs::read_to_string(&dst)
                    .map(|s| !s.contains("level: 'desktop'"))
                    .unwrap_or(false),
                "plugins/quota-island/main.js" => std::fs::read_to_string(&dst)
                    .map(|s| !s.contains("MISSING_BACKOFF"))
                    .unwrap_or(false),
                _ => false,
            };
            if !need_upgrade {
                continue;
            }
        }
        if let Some(parent) = dst.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&dst, bytes);
    }
}
