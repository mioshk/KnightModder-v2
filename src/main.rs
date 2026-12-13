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

        // 启动就落在「在线模组」页时自动拉目录（建窗之后再触发，实体已就绪）
        window
            .update(cx, |root, _window, cx| root.boot(cx))
            .ok();

        text_field::bind_keys(cx);
        text_area::bind_keys(cx);
        app::bind_ctrl_a(cx, &window);
        cx.activate(true);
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
