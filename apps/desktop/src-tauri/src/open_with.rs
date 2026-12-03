use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Serialize;
use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OpenApp {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LineMode {
    None,
    GotoFlag,
    ColonArg,
}

struct AppSpec {
    id: &'static str,
    label: &'static str,
    mac_bundles: &'static [&'static str],
    cli_names: &'static [&'static str],
    mac_bundle_cli: Option<&'static str>,
    win_rel_paths: &'static [&'static str],
    line_mode: LineMode,
}

const KNOWN_APPS: &[AppSpec] = &[
    AppSpec {
        id: "cursor",
        label: "Cursor",
        mac_bundles: &["Cursor.app"],
        cli_names: &["cursor"],
        mac_bundle_cli: Some("Contents/Resources/app/bin/cursor"),
        win_rel_paths: &["Programs\\cursor\\Cursor.exe"],
        line_mode: LineMode::GotoFlag,
    },
    AppSpec {
        id: "vscode",
        label: "Visual Studio Code",
        mac_bundles: &["Visual Studio Code.app", "Visual Studio Code - Insiders.app"],
        cli_names: &["code", "code-insiders"],
        mac_bundle_cli: Some("Contents/Resources/app/bin/code"),
        win_rel_paths: &[
            "Programs\\Microsoft VS Code\\Code.exe",
            "Microsoft VS Code\\Code.exe",
        ],
        line_mode: LineMode::GotoFlag,
    },
    AppSpec {
        id: "antigravity",
        label: "Antigravity",
        mac_bundles: &["Antigravity.app"],
        cli_names: &["agy"],
        mac_bundle_cli: Some("Contents/Resources/app/bin/agy"),
        win_rel_paths: &["Programs\\Antigravity\\Antigravity.exe"],
        line_mode: LineMode::GotoFlag,
    },
    AppSpec {
        id: "zed",
        label: "Zed",
        mac_bundles: &["Zed.app"],
        cli_names: &["zed"],
        mac_bundle_cli: Some("Contents/MacOS/cli"),
        win_rel_paths: &[],
        line_mode: LineMode::ColonArg,
    },
    AppSpec {
        id: "windsurf",
        label: "Windsurf",
        mac_bundles: &["Windsurf.app"],
        cli_names: &["windsurf"],
        mac_bundle_cli: Some("Contents/Resources/app/bin/windsurf"),
        win_rel_paths: &["Programs\\Windsurf\\Windsurf.exe"],
        line_mode: LineMode::GotoFlag,
    },
    AppSpec {
        id: "sublime",
        label: "Sublime Text",
        mac_bundles: &["Sublime Text.app"],
        cli_names: &["subl"],
        mac_bundle_cli: Some("Contents/SharedSupport/bin/subl"),
        win_rel_paths: &["Sublime Text\\sublime_text.exe"],
        line_mode: LineMode::ColonArg,
    },
    AppSpec {
        id: "pycharm",
        label: "PyCharm",
        mac_bundles: &["PyCharm.app", "PyCharm CE.app"],
        cli_names: &["pycharm"],
        mac_bundle_cli: None,
        win_rel_paths: &[],
        line_mode: LineMode::None,
    },
    AppSpec {
        id: "idea",
        label: "IntelliJ IDEA",
        mac_bundles: &["IntelliJ IDEA.app", "IntelliJ IDEA CE.app"],
        cli_names: &["idea"],
        mac_bundle_cli: None,
        win_rel_paths: &[],
        line_mode: LineMode::None,
    },
    AppSpec {
        id: "webstorm",
        label: "WebStorm",
        mac_bundles: &["WebStorm.app"],
        cli_names: &["webstorm"],
        mac_bundle_cli: None,
        win_rel_paths: &[],
        line_mode: LineMode::None,
    },
    AppSpec {
        id: "goland",
        label: "GoLand",
        mac_bundles: &["GoLand.app"],
        cli_names: &["goland"],
        mac_bundle_cli: None,
        win_rel_paths: &[],
        line_mode: LineMode::None,
    },
    AppSpec {
        id: "rustrover",
        label: "RustRover",
        mac_bundles: &["RustRover.app"],
        cli_names: &["rustrover"],
        mac_bundle_cli: None,
        win_rel_paths: &[],
        line_mode: LineMode::None,
    },
    AppSpec {
        id: "xcode",
        label: "Xcode",
        mac_bundles: &["Xcode.app"],
        cli_names: &[],
        mac_bundle_cli: None,
        win_rel_paths: &[],
        line_mode: LineMode::None,
    },
    AppSpec {
        id: "textedit",
        label: "文本编辑",
        mac_bundles: &["TextEdit.app"],
        cli_names: &[],
        mac_bundle_cli: None,
        win_rel_paths: &[],
        line_mode: LineMode::None,
    },
    AppSpec {
        id: "notepad",
        label: "记事本",
        mac_bundles: &[],
        cli_names: &["notepad.exe"],
        mac_bundle_cli: None,
        win_rel_paths: &[],
        line_mode: LineMode::None,
    },
];

fn find_in_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for name in names {
            let direct = dir.join(name);
            if direct.is_file() {
                return Some(direct);
            }
            #[cfg(windows)]
            for ext in [".cmd", ".exe", ".bat"] {
                let candidate = dir.join(format!("{name}{ext}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn find_mac_bundle(names: &[&str]) -> Option<PathBuf> {
    let mut roots = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
    ];
    if let Some(home) = dirs::home_dir() {
        roots.push(home.join("Applications"));
    }
    for root in roots {
        for bundle in names {
            let path = root.join(bundle);
            if path.exists() {
                return Some(path);
            }
        }
    }
    None
}

#[cfg(windows)]
fn find_win_exe(rel_paths: &[&str]) -> Option<PathBuf> {
    let mut roots = Vec::new();
    for var in ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(dir) = std::env::var_os(var) {
            roots.push(PathBuf::from(dir));
        }
    }
    for root in roots {
        for rel in rel_paths {
            let path = root.join(rel);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

fn resolve_program(spec: &AppSpec) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        if let Some(bundle) = find_mac_bundle(spec.mac_bundles) {
            return Some(bundle.to_string_lossy().into_owned());
        }
    }
    #[cfg(windows)]
    {
        if let Some(exe) = find_win_exe(spec.win_rel_paths) {
            return Some(exe.to_string_lossy().into_owned());
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = spec.mac_bundles;
    #[cfg(not(windows))]
    let _ = spec.win_rel_paths;
    find_in_path(spec.cli_names).map(|p| p.to_string_lossy().into_owned())
}

fn resolve_cli(spec: &AppSpec) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    if let Some(rel) = spec.mac_bundle_cli
        && let Some(bundle) = find_mac_bundle(spec.mac_bundles)
    {
        let cli = bundle.join(rel);
        if cli.is_file() {
            return Some(cli);
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = spec.mac_bundle_cli;
    find_in_path(spec.cli_names)
}

fn build_line_args(mode: LineMode, target: &str, line: u32) -> Vec<String> {
    match mode {
        LineMode::GotoFlag => vec!["--goto".into(), format!("{target}:{line}")],
        LineMode::ColonArg => vec![format!("{target}:{line}")],
        LineMode::None => vec![target.into()],
    }
}

fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "在访达中显示"
    } else if cfg!(windows) {
        "在资源管理器中显示"
    } else {
        "在文件夹中显示"
    }
}

#[tauri::command]
pub fn list_open_apps() -> Vec<OpenApp> {
    let mut apps = vec![OpenApp {
        id: "default".into(),
        label: "默认程序".into(),
    }];
    for spec in KNOWN_APPS {
        if resolve_program(spec).is_some() {
            apps.push(OpenApp {
                id: spec.id.into(),
                label: spec.label.into(),
            });
        }
    }
    apps.push(OpenApp {
        id: "reveal".into(),
        label: reveal_label().into(),
    });
    if cfg!(any(target_os = "macos", windows)) {
        apps.push(OpenApp {
            id: "choose".into(),
            label: "选择其他程序…".into(),
        });
    }
    apps
}

fn spawn_detached(program: &Path, args: &[String]) -> Result<(), String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|err| format!("无法启动程序：{err}"))
}

pub async fn open_file_with(
    app: &AppHandle,
    target: &Path,
    with: Option<&str>,
    line: Option<u32>,
) -> Result<(), String> {
    let target_str = target.to_string_lossy().into_owned();
    let choice = with.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("default");

    match choice {
        "default" => app
            .opener()
            .open_path(&target_str, None::<&str>)
            .map_err(|err| err.to_string()),
        "reveal" => app
            .opener()
            .reveal_item_in_dir(target)
            .map_err(|err| err.to_string()),
        "choose" => open_with_chooser(app, &target_str).await,
        id => {
            let spec = KNOWN_APPS
                .iter()
                .find(|s| s.id == id)
                .ok_or_else(|| format!("未找到打开程序：{id}"))?;
            if let Some(line_num) = line.filter(|&l| l > 0)
                && spec.line_mode != LineMode::None
                && let Some(cli) = resolve_cli(spec)
            {
                let args = build_line_args(spec.line_mode, &target_str, line_num);
                if spawn_detached(&cli, &args).is_ok() {
                    return Ok(());
                }
            }
            let program =
                resolve_program(spec).ok_or_else(|| format!("本机未检测到 {}", spec.label))?;
            app.opener()
                .open_path(&target_str, Some(program.as_str()))
                .map_err(|err| err.to_string())
        }
    }
}

#[cfg(target_os = "macos")]
async fn open_with_chooser(app: &AppHandle, target: &str) -> Result<(), String> {
    use tauri_plugin_dialog::DialogExt;
    let handle = app.clone();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        handle
            .dialog()
            .file()
            .set_title("选择打开程序")
            .set_directory("/Applications")
            .add_filter("应用程序", &["app"])
            .blocking_pick_file()
    })
    .await
    .map_err(|err| err.to_string())?;
    let Some(file_path) = picked else {
        return Ok(());
    };
    let app_path = file_path
        .into_path()
        .map_err(|_| "无法识别所选应用程序路径".to_owned())?;
    let app_str = app_path.to_string_lossy().into_owned();
    app.opener()
        .open_path(target, Some(app_str.as_str()))
        .map_err(|err| err.to_string())
}

#[cfg(any(windows, test))]
fn windows_chooser_args(target: &str) -> [String; 2] {
    [
        "shell32.dll,OpenAs_RunDLL".to_owned(),
        target.to_owned(),
    ]
}

#[cfg(windows)]
async fn open_with_chooser(_app: &AppHandle, target: &str) -> Result<(), String> {
    spawn_detached(Path::new("rundll32.exe"), &windows_chooser_args(target))
}

#[cfg(not(any(target_os = "macos", windows)))]
async fn open_with_chooser(app: &AppHandle, target: &str) -> Result<(), String> {
    app.opener()
        .open_path(target, None::<&str>)
        .map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_open_apps_starts_with_default_and_includes_reveal() {
        let apps = list_open_apps();
        assert_eq!(apps.first().map(|a| a.id.as_str()), Some("default"));
        assert!(apps.iter().any(|a| a.id == "reveal"));
        if cfg!(any(target_os = "macos", windows)) {
            assert_eq!(apps.last().map(|a| a.id.as_str()), Some("choose"));
        }
    }

    #[test]
    fn windows_chooser_passes_dll_entry_and_target_as_separate_args() {
        let target = r"C:\Users\Test User\My Project\hello world.txt";
        assert_eq!(
            windows_chooser_args(target),
            [
                "shell32.dll,OpenAs_RunDLL".to_owned(),
                target.to_owned(),
            ]
        );
    }

    #[test]
    fn build_line_args_formats_editor_line_jumps() {
        assert_eq!(
            build_line_args(LineMode::GotoFlag, "/tmp/a.py", 1896),
            vec!["--goto", "/tmp/a.py:1896"]
        );
        assert_eq!(
            build_line_args(LineMode::ColonArg, "/tmp/a.py", 42),
            vec!["/tmp/a.py:42"]
        );
        assert_eq!(
            build_line_args(LineMode::None, "/tmp/a.py", 42),
            vec!["/tmp/a.py"]
        );
    }
}
