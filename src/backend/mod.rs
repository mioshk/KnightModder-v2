//! 桌面端业务逻辑（从 Python 版 core/ 与 utils/ 迁移而来）。
//!
//! 这里只做本地文件操作、版本校验、进程启动与网络拉取，不碰任何界面代码。
//! 界面层拿到 `Result` 后自己决定怎么写日志、怎么弹提示。

pub mod api;
pub mod applog;
pub mod art;
pub mod clipboard_image;
pub mod config;
pub mod favorites;
pub mod fsutil;
pub mod launch;
pub mod mods;
pub mod net;
pub mod notices;
pub mod thunderstore;
pub mod online_install;
pub mod paths;
pub mod plugins;
pub mod plugin_web;
pub mod profile_store;
pub mod profiles;
pub mod quark;
pub mod refs;
pub mod quark_login;
pub mod share_code;
pub mod steam;
pub mod translate;
pub mod translate_cache;
pub mod version;
pub mod videos;

/// 一条给用户看的消息。界面层按 level 决定颜色。
#[derive(Clone, Debug)]
pub struct Msg {
    pub text: String,
    pub level: MsgLevel,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MsgLevel {
    Info,
    Success,
    /// 预留给「能继续但用户该看一眼」的提示，界面已支持黄色，暂时没人发。
    #[allow(dead_code)]
    Warning,
    Error,
}

impl Msg {
    pub fn info(text: impl Into<String>) -> Self {
        Self { text: text.into(), level: MsgLevel::Info }
    }
    pub fn success(text: impl Into<String>) -> Self {
        Self { text: text.into(), level: MsgLevel::Success }
    }
    #[allow(dead_code)]
    pub fn warning(text: impl Into<String>) -> Self {
        Self { text: text.into(), level: MsgLevel::Warning }
    }
    pub fn error(text: impl Into<String>) -> Self {
        Self { text: text.into(), level: MsgLevel::Error }
    }
}

/// 业务层回调：安装 / 还原这类耗时操作边做边报进展。
pub type Reporter<'a> = &'a mut dyn FnMut(Msg);

/// 本地时间 `HH:MM:SS`，用于日志时间戳。
pub fn now_hms() -> String {
    #[cfg(target_os = "windows")]
    {
        #[repr(C)]
        #[derive(Default)]
        struct SystemTime {
            year: u16,
            month: u16,
            day_of_week: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            milliseconds: u16,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetLocalTime(time: *mut SystemTime);
        }
        let mut time = SystemTime::default();
        unsafe { GetLocalTime(&mut time) };
        return format!("{:02}:{:02}:{:02}", time.hour, time.minute, time.second);
    }
    #[cfg(not(target_os = "windows"))]
    {
        "00:00:00".to_string()
    }
}
