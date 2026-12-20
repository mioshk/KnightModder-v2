//! 日志版专用：把运行日志、Rust panic 与未处理的原生异常写入本地文件，便于分析偶发闪退。
//!
//! 仅在以 `KM_LOG_BUILD=1` 构建时启用（或在命令行设 `KM_LOG=1` 临时开启）；
//! 正常版保持静默、不落盘。日志位置：
//! `%LOCALAPPDATA%\KnightModder\logs\knightmodder.log`，
//! 每次启动会把上一次的日志轮转为 `knightmodder.prev.log`，最多保留两份。

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, Once, OnceLock};

static INIT: Once = Once::new();
static LOG_FILE: Mutex<Option<File>> = Mutex::new(None);
static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();

/// 是否启用文件日志：日志版构建（KM_LOG_BUILD）或运行时 KM_LOG=1。
pub fn enabled() -> bool {
    option_env!("KM_LOG_BUILD").is_some()
        || std::env::var("KM_LOG").map(|v| v == "1").unwrap_or(false)
}

pub fn log_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let local = PathBuf::from(local);
        if !local.as_os_str().is_empty() {
            return local.join("KnightModder").join("logs");
        }
    }
    crate::backend::config::app_root().join("logs")
}

pub fn log_file_path() -> PathBuf {
    log_dir().join("knightmodder.log")
}

/// 启动时调用一次：准备日志文件、安装 panic / 原生异常捕获钩子。
pub fn init() {
    if !enabled() {
        return;
    }
    INIT.call_once(|| {
        let dir = log_dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = log_file_path();
        if let Ok(meta) = std::fs::metadata(&path) {
            if meta.len() > 0 {
                let prev = dir.join("knightmodder.prev.log");
                let _ = std::fs::remove_file(&prev);
                let _ = std::fs::rename(&path, &prev);
            }
        }
        let file = OpenOptions::new().create(true).append(true).open(&path).ok();
        if let Ok(mut slot) = LOG_FILE.lock() {
            *slot = file;
        }
        let _ = LOG_PATH.set(path.clone());
        install_hooks();
        info("================ KnightModder 日志版启动 ================");
        info(&format!(
            "version={} pid={} log={}",
            env!("CARGO_PKG_VERSION"),
            std::process::id(),
            path.display()
        ));
        if let Ok(exe) = std::env::current_exe() {
            info(&format!("exe={}", exe.display()));
        }
        info(&format!("args={:?}", std::env::args().collect::<Vec<_>>()));
    });
}

/// 安装 Rust panic 钩子与 Windows 未处理异常过滤器；只应从 init 调用一次。
pub fn install_hooks() {
    #[cfg(windows)]
    unsafe {
        win::SetUnhandledExceptionFilter(Some(win::unhandled_exception_filter));
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info.payload();
        let message = if let Some(text) = payload.downcast_ref::<&str>() {
            (*text).to_string()
        } else if let Some(text) = payload.downcast_ref::<String>() {
            text.clone()
        } else {
            "未知 panic 信息".to_string()
        };
        let location = info
            .location()
            .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
            .unwrap_or_else(|| "unknown".to_string());
        let thread = std::thread::current();
        let thread_name = thread.name().unwrap_or("<unnamed>").to_string();
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        let mut detail = format!(
            "RUST PANIC: {message}\n  location: {location}\n  thread: {thread_name}\n  backtrace:\n{backtrace}"
        );
        // 发布版默认没有调试符号，系统 DLL 之外的帧会显示 `<unknown>`。
        // 这里补一段 `模块+偏移` 的原始帧，配合同目录 PDB 即可还原函数名，至少不丢地址。
        #[cfg(windows)]
        if backtrace.contains("<unknown>") {
            detail.push_str("\n  module frames:");
            for frame in win::capture_stack(2) {
                detail.push_str(&format!("\n    {frame}"));
            }
        }
        write_crash(&detail);
        previous(info);
    }));
}

/// 普通信息日志（界面事件 / 生命周期）。
pub fn info(message: impl AsRef<str>) {
    if enabled() {
        write_line("INFO", message.as_ref());
    }
}

/// 更细的界面行为跟踪，只在日志版写盘。
pub fn trace(message: impl AsRef<str>) {
    if enabled() {
        write_line("TRACE", message.as_ref());
    }
}

/// 业务日志：把界面日志坞里的每一行同步写到文件。
pub fn ui_log(level: &str, message: &str) {
    if enabled() {
        write_line(level, message);
    }
}

fn timestamp() -> String {
    #[cfg(windows)]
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
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
            time.year,
            time.month,
            time.day,
            time.hour,
            time.minute,
            time.second,
            time.milliseconds
        )
    }
    #[cfg(not(windows))]
    {
        crate::backend::now_hms()
    }
}

fn write_line(level: &str, message: &str) {
    let line = format!("{} [{level}] {message}\n", timestamp());
    write_raw(&line);
}

fn write_crash(message: &str) {
    let line = format!("{} [CRASH] {message}\n", timestamp());
    // panic / 崩溃路径可能发生在持锁写日志的同一线程，先 try_lock，拿不到就直接追加。
    if let Ok(mut slot) = LOG_FILE.try_lock() {
        if let Some(file) = slot.as_mut() {
            if file.write_all(line.as_bytes()).is_ok() && file.flush().is_ok() {
                return;
            }
        }
    }
    append_direct(&line);
}

fn write_raw(line: &str) {
    let mut slot = match LOG_FILE.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(file) = slot.as_mut() {
        if file.write_all(line.as_bytes()).is_ok() && file.flush().is_ok() {
            return;
        }
    }
    drop(slot);
    append_direct(line);
}

fn append_direct(line: &str) {
    let Some(path) = LOG_PATH.get() else {
        return;
    };
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(line.as_bytes());
        let _ = file.flush();
    }
}

#[cfg(windows)]
mod win {
    use super::write_crash;
    use std::ffi::c_void;

    #[repr(C)]
    pub struct ExceptionRecord {
        pub exception_code: u32,
        pub exception_flags: u32,
        pub exception_record: *mut ExceptionRecord,
        pub exception_address: *mut c_void,
        pub number_parameters: u32,
        pub exception_information: [usize; 15],
    }

    #[repr(C)]
    pub struct ExceptionPointers {
        pub exception_record: *mut ExceptionRecord,
        pub context_record: *mut c_void,
    }

    pub type UnhandledExceptionFilter =
        Option<unsafe extern "system" fn(*mut ExceptionPointers) -> i32>;

    #[link(name = "kernel32")]
    extern "system" {
        pub fn SetUnhandledExceptionFilter(
            filter: UnhandledExceptionFilter,
        ) -> UnhandledExceptionFilter;
        fn GetModuleHandleExW(flags: u32, name: *const u16, module: *mut *mut c_void) -> i32;
        fn GetModuleFileNameW(module: *mut c_void, filename: *mut u16, size: u32) -> u32;
        fn RtlCaptureStackBackTrace(
            frames_to_skip: u32,
            frames_to_capture: u32,
            backtrace: *mut *mut c_void,
            hash: *mut u32,
        ) -> u16;
    }

    /// 捕获当前线程调用栈，格式化成 `模块路径+0x偏移`。
    pub fn capture_stack(skip: u32) -> Vec<String> {
        let mut frames = [std::ptr::null_mut::<c_void>(); 48];
        let count = unsafe {
            RtlCaptureStackBackTrace(
                skip,
                frames.len() as u32,
                frames.as_mut_ptr(),
                std::ptr::null_mut(),
            )
        };
        frames[..count as usize]
            .iter()
            .map(|frame| format_address(*frame as usize))
            .collect()
    }

    /// 把崩溃地址格式化成 `模块路径+0x偏移`，没有符号表也能看出崩在哪个模块。
    pub fn format_address(address: usize) -> String {
        if address == 0 {
            return "0x0".to_string();
        }
        unsafe {
            let mut module: *mut c_void = std::ptr::null_mut();
            // GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | UNCHANGED_REFCOUNT
            if GetModuleHandleExW(0x4 | 0x2, address as *const u16, &mut module) != 0
                && !module.is_null()
            {
                let mut buffer = [0u16; 520];
                let len = GetModuleFileNameW(module, buffer.as_mut_ptr(), buffer.len() as u32);
                if len > 0 {
                    let name = String::from_utf16_lossy(&buffer[..len as usize]);
                    let offset = address.wrapping_sub(module as usize);
                    return format!("{name}+0x{offset:X}");
                }
            }
        }
        format!("0x{address:X}")
    }

    pub unsafe extern "system" fn unhandled_exception_filter(
        info: *mut ExceptionPointers,
    ) -> i32 {
        let mut text = String::from("未处理的原生异常（闪退）");
        if !info.is_null() {
            let pointers = &*info;
            if !pointers.exception_record.is_null() {
                let record = &*pointers.exception_record;
                text.push_str(&format!(
                    "\n  exception_code=0x{:08X}\n  exception_flags=0x{:08X}\n  exception_address={}",
                    record.exception_code,
                    record.exception_flags,
                    format_address(record.exception_address as usize),
                ));
                let count = (record.number_parameters as usize)
                    .min(record.exception_information.len());
                for index in 0..count {
                    text.push_str(&format!(
                        "\n  param[{index}]=0x{:X}",
                        record.exception_information[index]
                    ));
                }
            }
            let mut frames = [std::ptr::null_mut::<c_void>(); 64];
            let count = RtlCaptureStackBackTrace(
                1,
                frames.len() as u32,
                frames.as_mut_ptr(),
                std::ptr::null_mut(),
            );
            text.push_str("\n  stack:");
            for frame in &frames[..count as usize] {
                text.push_str(&format!("\n    {}", format_address(*frame as usize)));
            }
        }
        write_crash(&text);
        // EXCEPTION_CONTINUE_SEARCH：记录完仍交给系统默认崩溃处理。
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_path_lives_under_knightmodder_logs() {
        let path = log_file_path();
        assert_eq!(path.file_name().and_then(|name| name.to_str()), Some("knightmodder.log"));
        assert!(path.parent().is_some_and(|dir| dir.ends_with("logs")));
    }

    #[cfg(windows)]
    #[test]
    fn address_formatter_reports_module_and_offset() {
        assert_eq!(win::format_address(0), "0x0");
        let text = win::format_address(win::format_address as fn(usize) -> String as usize);
        assert!(text.contains('+') || text.starts_with("0x"), "{text}");
    }
}
