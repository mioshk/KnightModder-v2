#[cfg(windows)]
use std::path::PathBuf;

#[cfg(windows)]
fn main() {
    use std::env;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/modlinks_upstream.json");
    println!("cargo:rerun-if-changed=src/app.rs");
    println!("cargo:rerun-if-env-changed=KM_SKIP_ICON");
    println!("cargo:rerun-if-env-changed=KM_LOG_BUILD");
    println!("cargo:rerun-if-env-changed=KM_PLUGIN_PREVIEW_UPDATE");

    // 仅用于跳过图标资源编译的验证场景，正常构建不会设置这个变量。
    if env::var_os("KM_SKIP_ICON").is_some() {
        return;
    }

    let rc_exe = find_rc_exe().expect("找不到 Windows SDK 的 rc.exe，无法嵌入图标");
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR 未设置"));
    fs::create_dir_all(&out_dir).expect("无法创建资源输出目录");

    // 用相对路径，避免 rc.exe 对含中文的绝对路径解析失败；/I 已指向项目根目录。
    let icon = "assets/icon.ico";
    let app_src = fs::read_to_string(manifest_dir.join("src/app.rs"))
        .expect("无法读取 src/app.rs 以获取软件版本");
    let version = app_src
        .lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix("pub const APP_VERSION: &str = \"")
                .and_then(|rest| rest.split('"').next())
        })
        .expect("src/app.rs 中找不到 APP_VERSION")
        .to_string();
    let parts: Vec<&str> = version.split('.').collect();
    let v0 = parts.first().copied().unwrap_or("0");
    let v1 = parts.get(1).copied().unwrap_or("0");
    let v2 = parts.get(2).copied().unwrap_or("0");
    let v3 = parts.get(3).copied().unwrap_or("0");

    let rc_source = out_dir.join("resource.rc");
    let rc_output = out_dir.join("resource.lib");
    let content = format!(
        r#"#pragma code_page(65001)
1 ICON "{icon}"

1 VERSIONINFO
 FILEVERSION {v0},{v1},{v2},{v3}
 PRODUCTVERSION {v0},{v1},{v2},{v3}
 FILEFLAGSMASK 0x3fL
 FILEOS 0x40004L
 FILETYPE 1
 FILESUBTYPE 0
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904b0"
  BEGIN
   VALUE "CompanyName", "KnightModder"
   VALUE "FileDescription", "KnightModder"
   VALUE "FileVersion", "{version}"
   VALUE "InternalName", "KnightModder"
   VALUE "OriginalFilename", "KnightModder.exe"
   VALUE "ProductName", "KnightModder"
   VALUE "ProductVersion", "{version}"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x409, 0x04b0
 END
END
"#,
        icon = icon,
        version = version,
        v0 = v0,
        v1 = v1,
        v2 = v2,
        v3 = v3,
    );
    fs::write(&rc_source, content).expect("无法写入 resource.rc");

    let status = Command::new(&rc_exe)
        .arg(format!("/I{}", manifest_dir.display()))
        .arg(format!("/fo{}", rc_output.display()))
        .arg(&rc_source)
        .status()
        .expect("无法运行 rc.exe");
    if !status.success() {
        panic!("rc.exe 编译图标资源失败");
    }

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    // 直接把 rc.exe 生成的 COFF 资源对象作为链接输入传给 bin，确保图标/版本嵌入 exe。
    println!(
        "cargo:rustc-link-arg-bins={}",
        rc_output.display()
    );
}

#[cfg(windows)]
fn find_rc_exe() -> Option<PathBuf> {
    use std::env;
    use std::fs;

    let mut roots = Vec::new();
    for key in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(value) = env::var_os(key) {
            roots.push(PathBuf::from(value).join(r"Windows Kits\10\bin"));
        }
    }
    roots.push(PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin"));

    let mut best: Option<(String, PathBuf)> = None;
    for root in roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("10.") || !entry.path().is_dir() {
                continue;
            }
            let candidate = entry.path().join(r"x64\rc.exe");
            if candidate.exists()
                && best
                    .as_ref()
                    .map_or(true, |(current, _)| name.as_str() > current.as_str())
            {
                best = Some((name, candidate));
            }
        }
    }
    best.map(|(_, path)| path)
}

#[cfg(not(windows))]
fn main() {}
