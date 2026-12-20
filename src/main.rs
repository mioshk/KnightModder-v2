//! KnightModder · Rust + gpui 重写版

// 打包用的 Release 版本隐藏控制台黑框；Debug 保留命令行输出，方便 --selftest 等排查。
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod assets;
mod log_view;
mod backend;
mod pages;
mod state;
mod text_area;
mod text_field;
mod theme;
mod widgets;

use gpui::{
    App, AppContext, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size,
};

fn main() {
    // 日志版：初始化日志文件、panic 钩子与原生异常捕获（正常版不落盘）。
    backend::applog::init();

    // 命令行清理开发期跑测试遗留的 km-* 临时目录（不启动 GUI）。
    // 每次 cargo test 后调用，避免测试残留把系统临时目录塞满。
    if std::env::args().any(|a| a == "--cleanup-temp") {
        let removed = cleanup_stale_temp_dirs();
        println!("已清理 {removed} 个 km-* 临时残留");
        return;
    }
    if std::env::args().any(|a| a == "--selftest") {
        selftest();
        return;
    }
    if std::env::args().any(|a| a == "--detect") {
        detect_check();
        return;
    }
    if std::env::args().any(|a| a == "--updates") {
        updates_check();
        return;
    }
    // 命令行验证夸克分享下载（不经过界面，便于排查接口问题）
    if let Some(idx) = std::env::args().position(|a| a == "--quark") {
        let url = std::env::args().nth(idx + 1).unwrap_or_default();
        quark_check(&url);
        return;
    }

    // 命令行验证夸克登录态（排查「明明存了 Cookie 却显示未登录」）
    if std::env::args().any(|a| a == "--whoami") {
        let cookie = backend::config::quark_cookie();
        println!("cookie_len = {}", cookie.len());
        println!("__pus      = {}", cookie.contains("__pus="));
        println!("__puus     = {}", cookie.contains("__puus="));
        match backend::quark::Quark::new(&cookie).account() {
            Ok(nick) => println!("account    = {nick}"),
            Err(e) => println!("account    = 失败：{e}"),
        }
        return;
    }

    // 命令行验证扫码登录链路（开浏览器 → CDP 读 Cookie → 关窗口）
    if std::env::args().any(|a| a == "--qr-login") {
        qr_login_check();
        return;
    }

    // 命令行预取 Steam 封面（排查「界面上没有封面图」时用）
    if std::env::args().any(|a| a == "--art") {
        art_check();
        return;
    }

    // 首帧之前就定好全局色板；圆形揭示窗口再用线程局部覆盖渲染目标主题。
    theme::set_silk_theme(backend::config::last_game().eq_ignore_ascii_case("silksong"));

    // gpui 在 Windows 上默认用 DirectComposition（窗口带 WS_EX_NOREDIRECTIONBITMAP），
    // 合成层会盖住子 HWND，插件 WebView2 嵌进来后整块空白。改用普通 HWND swapchain，
    // 子窗口才能正常显示在内容区。
    #[cfg(windows)]
    std::env::set_var("GPUI_DISABLE_DIRECT_COMPOSITION", "1");

    // 后台清理历史遗留的 km-* 临时目录（主要来自 cargo test 的测试残留），
    // 避免系统临时目录越积越多、占满 C 盘。永久删除，不进回收站。
    std::thread::spawn(cleanup_stale_temp_dirs);

    backend::applog::info("创建主窗口…");
    Application::new().with_assets(assets::Assets).run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(1180.), px(700.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some(format!("KnightModder v{}", app::APP_VERSION).into()),
                        appears_transparent: false,
                        traffic_light_position: None,
                    }),
                    ..Default::default()
                },
                |_, cx| cx.new(|cx| app::AppRoot::new(cx)),
            )
            .expect("failed to open KnightModder window");
        backend::applog::info("主窗口已创建，开始启动流程");

        // 启动就落在「在线模组」页时自动拉目录（建窗之后再触发，实体已就绪）
        window
            .update(cx, |root, _window, cx| root.boot(cx))
            .ok();

        text_field::bind_keys(cx);
        text_area::bind_keys(cx);
        app::bind_ctrl_a(cx, &window);
        cx.activate(true);
        backend::applog::info("主界面启动完成");
    });
    // 主窗口全部关闭后，把还开着的扫码登录窗口一并收掉
    backend::quark_login::shutdown_all();
}

/// 命令行自检：只跑自动检测，打印候选目录与耗时，用来核对扫描速度。
fn detect_check() {
    let started = std::time::Instant::now();
    let found = backend::steam::detect_all_once();
    println!("detect      = {}ms", started.elapsed().as_millis());
    println!("hollow      = {}", found.hollow.len());
    for path in found.hollow.iter().take(10) {
        println!("  - {}", path.display());
    }
    println!("silksong    = {}", found.silksong.len());
    for path in found.silksong.iter().take(10) {
        println!("  - {}", path.display());
    }
}

/// 命令行自检：打印本地 Mod 与在线目录的版本/哈希对比，排查误判待更新。
fn updates_check() {
    let args: Vec<String> = std::env::args().collect();
    let override_path = args
        .iter()
        .position(|arg| arg == "--updates")
        .and_then(|idx| args.get(idx + 1))
        .filter(|arg| !arg.starts_with("--"))
        .cloned();
    let mut state = state::AppState::load();
    if let Some(path) = override_path {
        state.game_path = path.clone();
        state.version = backend::version::check(&path);
        state.local_mods = backend::mods::scan(&path);
    }
    println!("game_path = {}", state.game_path);
    println!("online    = {}", state.online.mods.len());
    for local in state.local_mods.iter().take(40) {
        let idx = state.online_index_of(&local.name);
        let (online_version, online_sha) = idx
            .map(|i| {
                let m = &state.online.mods[i];
                (m.version.clone(), m.sha256.clone())
            })
            .unwrap_or_default();
        let local_sha = state.installed_package_sha256(&local.name).unwrap_or_default();
        let local_version = state.installed_version(&local.name).unwrap_or_default();
        let update = state.online_update_for(&local.name);
        println!(
            "{} | local v{} sha={} | online v{} sha={} | update={:?}",
            local.name, local_version, local_sha, online_version, online_sha, update
        );
    }
}

/// 命令行自检：不开窗口，直接对本机真实环境跑一遍核心逻辑。
/// 用途：验证版本门禁 / API 状态 / Mod 扫描 / 路径识别是否与 Python 版一致。
fn selftest() {
    let path = backend::config::game_path();
    println!("game_path      = {path}");
    let check = backend::version::check(&path);
    println!("version        = ok={} version={} msg={}", check.ok, check.version, check.message);
    println!("api_enabled    = {}", backend::api::is_enabled(&path));
    println!("steam_official = {}", backend::steam::is_official_install(&path));
    println!("downloads      = {}", backend::config::download_dir().display());
    println!("silk_downloads = {}", backend::config::silksong_download_dir().display());
    println!("parallel       = {}", backend::config::parallel_downloads());
    println!("quark_login    = {}", backend::config::quark_logged_in());
    let mods = backend::mods::scan(&path);
    println!("local_mods     = {}", mods.len());
    for m in mods.iter().take(15) {
        println!("  - {:<28} v{:<10} enabled={}", m.name, m.version, m.enabled);
    }
    match backend::net::fetch_modlinks_if_changed() {
        Ok(backend::net::ModlinksFetch::Updated { host, mods, .. }) => {
            println!("online         = {host} · {} 个 Mod", mods.len());
        }
        Ok(backend::net::ModlinksFetch::Unchanged { host }) => {
            let cached = backend::net::load_cached_modlinks().map(|m| m.len()).unwrap_or(0);
            println!("online         = {host} · 未变化 · 本地缓存 {cached} 个 Mod");
        }
        Err(e) => println!("online         = 拉取失败：{e}"),
    }
    match backend::net::check_update() {
        Ok(info) => println!("update         = 最新 v{}", info.version),
        Err(e) => println!("update         = 失败：{e}"),
    }
    let detected = backend::steam::detect_games();
    println!("detected       = {}", detected.len());
    for d in detected.iter().take(5) {
        println!("  - {}", d.display());
    }
}

/// 命令行验证夸克分享下载：`knightmodder --quark <分享链接> [下载目录]`。
/// 只跑「解析 → 转存 → 取直链 → 下载」，用来单独排查网盘接口，不用开界面。
fn quark_check(url: &str) {
    let cookie = backend::config::quark_cookie();
    if cookie.trim().is_empty() {
        println!("夸克未登录：config.json 里没有 cookie");
        return;
    }
    let dest = std::env::args()
        .nth(std::env::args().position(|a| a == "--quark").unwrap_or(0) + 2)
        .filter(|s| !s.starts_with("--"))
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("km-quark-check"));
    println!("share  = {url}");
    println!("dest   = {}", dest.display());
    let mut client = backend::quark::Quark::new(&cookie);
    let mut report = |msg: backend::Msg| println!("[{}] {}", level_tag(msg.level), msg.text);
    let mut last_pct = 0u64;
    let mut progress = |done: u64, total: u64| {
        if total == 0 {
            return;
        }
        let pct = done * 100 / total;
        if pct != last_pct {
            last_pct = pct;
            println!("  下载 {pct}%  ({done}/{total})");
        }
    };
    match client.download_share(url, &dest, "", &mut report, &mut progress) {
        Ok(files) => {
            println!("成功：{} 个文件", files.len());
            for f in files {
                println!("  - {}", f.display());
            }
        }
        Err(e) => println!("失败：{e}"),
    }
}

/// 命令行查看内置封面资源：`knightmodder --art`。
fn art_check() {
    for appid in [backend::art::HOLLOW_APPID, backend::art::SILKSONG_APPID] {
        println!("{appid}      = 内置资源 → {}", backend::art::header_asset(appid));
    }
}

/// 命令行验证扫码登录链路：开一个登录窗口，20 秒内每 2 秒读一次 Cookie，然后关掉。
/// 注意：会真的弹出浏览器窗口，只用于开发期排查。
fn qr_login_check() {
    backend::quark_login::clean_profiles();
    let qr = match backend::quark_login::QrLogin::start() {
        Ok(qr) => qr,
        Err(e) => {
            println!("start = 失败：{e}");
            return;
        }
    };
    println!("start = 已打开登录窗口，开始轮询 Cookie");
    for round in 0..10 {
        std::thread::sleep(std::time::Duration::from_secs(2));
        match qr.cookie() {
            Ok(Some(cookie)) => println!("[{round}] 已登录，Cookie {} 字节", cookie.len()),
            Ok(None) => println!("[{round}] 还没登录"),
            Err(e) => println!("[{round}] 读取失败：{e}"),
        }
    }
    qr.close();
    println!("closed = 已关闭窗口");
}

fn level_tag(level: backend::MsgLevel) -> &'static str {
    match level {
        backend::MsgLevel::Info => "信息",
        backend::MsgLevel::Success => "完成",
        backend::MsgLevel::Warning => "提示",
        backend::MsgLevel::Error => "失败",
    }
}

/// 清理历史遗留的 `km-*` 临时目录/文件。
///
/// 这些残留主要来自 `cargo test`：几十个测试用 `std::env::temp_dir()`
/// 拼出 `km-` 前缀 + PID/纳秒后缀的目录，跑完从不清理，时间一长就把系统
/// 临时目录塞满。程序 GUI 运行时几乎不往系统临时目录写 `km-` 前缀的东西，
/// 所以启动时清一遍是安全的；删除失败（被占用）静默忽略，不阻塞启动。
fn cleanup_stale_temp_dirs() -> usize {
    cleanup_km_entries_in(&std::env::temp_dir(), &std::process::id().to_string())
}

/// 开发期不能用通用 `km-` 规则删掉的目录：编译目标目录就在 `%TEMP%/km-rs-target`，
/// 删掉会让下一次编译全部重来（而且正在编译时删会直接让链接器报 LNK1104）。
const KEEP_TEMP_NAMES: &[&str] = &["km-rs-target"];

/// 删除 `root` 下所有 `km-` 开头的条目；`skip_pid` 非空时跳过名字里含它的
/// （用于保留当前进程可能正在使用的临时目录）。永久删除，不进回收站。
/// 返回成功删除的条目数。
fn cleanup_km_entries_in(root: &std::path::Path, skip_pid: &str) -> usize {
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("km-") {
            continue;
        }
        if KEEP_TEMP_NAMES.iter().any(|keep| name.eq_ignore_ascii_case(keep)) {
            continue;
        }
        if !skip_pid.is_empty() && name.contains(skip_pid) {
            continue;
        }
        let path = entry.path();
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let result = if is_dir {
            remove_dir_all_long_path(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if result.is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Windows 上目录层级深时 `remove_dir_all` 会因 MAX_PATH 失败；
/// 加 `\\?\` 前缀重试一次，测试残留里带长路径的也能清掉。
fn remove_dir_all_long_path(path: &std::path::Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(first) => {
            #[cfg(windows)]
            {
                let mut wide = std::ffi::OsString::from(r"\\?\");
                wide.push(path.as_os_str());
                std::fs::remove_dir_all(std::path::Path::new(&wide)).map_err(|_| first)
            }
            #[cfg(not(windows))]
            {
                Err(first)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::cleanup_km_entries_in;

    #[test]
    fn cleanup_removes_only_km_prefix_and_skips_pid() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "km-cleanup-test-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();

        // 要删的 km- 目录（非空）、要保留的非 km 目录、含 PID 的 km- 目录、
        // 编译缓存目录、km- 文件
        for sub in ["km-a", "km-b", "keep", "km-live-999", "km-rs-target"] {
            let p = root.join(sub);
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("f.txt"), b"x").unwrap();
        }
        std::fs::write(root.join("km-stray.txt"), b"x").unwrap();

        let removed = cleanup_km_entries_in(&root, "999");
        assert_eq!(removed, 3, "应删掉 km-a / km-b / km-stray.txt 三个条目");

        assert!(!root.join("km-a").exists(), "km-a 应被删除");
        assert!(!root.join("km-b").exists(), "km-b 应被删除");
        assert!(!root.join("km-stray.txt").exists(), "km-stray.txt 应被删除");
        assert!(root.join("keep").exists(), "非 km 前缀应保留");
        assert!(root.join("km-live-999").exists(), "含当前 PID 的应保留");
        assert!(root.join("km-rs-target").exists(), "编译缓存目录应保留");

        let _ = std::fs::remove_dir_all(&root);
    }
}
