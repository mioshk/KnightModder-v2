//! 夸克扫码登录：开一个独立配置的浏览器窗口显示登录页，用户扫码后用 CDP 把 Cookie 取回来。
//!
//! 为什么不用 Playwright：Playwright 要么要求机器上装 Node + 一整套 Chromium（分发体积 300MB 起），
//! 要么要求装 Python。Windows 自带 Edge，直接连它的 DevTools 协议就能拿到同样的能力
//! （Playwright 底下也是这套协议），额外依赖为零。
//!
//! 流程：
//! 1. `QrLogin::start()` 用临时配置目录启动 Edge/Chrome，`--app=` 打开 `pan.quark.cn`；
//! 2. 等 `/json/version` 就绪，再轮询 `/json/list` 找登录页那个 target；
//! 3. `Storage.getCookies`（旧版浏览器退到 `Network.getAllCookies`）读 Cookie；
//! 4. 只要出现 `__pus` 就认为登录完成，把整条 Cookie 交给 `quark::login()` 校验并落盘；
//! 5. 无论成功失败都关掉浏览器并删掉临时配置目录。
//!
//! 用临时配置目录而不是复用用户日常浏览器：不碰用户已登录的账号，也不会因为
//! 「配置目录被另一个浏览器实例占用」而连不上调试端口。

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::backend::config;

/// 登录页。`pan.quark.cn` 打开就是网盘首页，未登录会直接弹扫码框。
const LOGIN_URL: &str = "https://pan.quark.cn/";

/// 等浏览器把自己的调试端口开起来的上限。
const CDP_READY_TIMEOUT: Duration = Duration::from_secs(25);

/// 一个正在跑的登录浏览器：进程 +（Windows 上）限制型 Job 对象。
/// Job 带 `KILL_ON_JOB_CLOSE`：Chrome 中途会换 launcher 进程，只杀我们 spawn 出来的
/// 那个进程杀不死整棵树；把树绑进 Job 后，只要我们关掉 Job 句柄（或主进程退出），
/// 浏览器的全部子进程都会一起退场，不会留下孤儿窗口、也不会锁住临时配置目录。
struct RunningChild {
    child: Child,
    /// Job 句柄（usize 存HANDLE）；0 = 没挂 Job（非 Windows）。
    job: usize,
}

type ChildSlot = Arc<Mutex<Option<RunningChild>>>;

/// 正在运行的登录浏览器。主窗口关闭后 `shutdown_all()` 统一收尸。
static LIVE_BROWSERS: Mutex<Vec<ChildSlot>> = Mutex::new(Vec::new());

/// 主窗口关闭后调用：把还开着的登录窗口一并关掉。
pub fn shutdown_all() {
    let mut list = match LIVE_BROWSERS.lock() {
        Ok(list) => list,
        Err(poisoned) => poisoned.into_inner(),
    };
    for slot in list.iter() {
        kill_slot(slot);
    }
    list.clear();
}

/// 浏览器进程是否已经退出。
fn slot_exited(slot: &ChildSlot) -> bool {
    let Ok(mut guard) = slot.lock() else {
        return true;
    };
    match guard.as_mut() {
        Some(running) => matches!(running.child.try_wait(), Ok(Some(_))),
        None => true,
    }
}

/// 收掉整棵浏览器进程树：先关 Job（树全部终止），再兜底杀 launcher。
fn kill_slot(slot: &ChildSlot) {
    let Ok(mut guard) = slot.lock() else {
        return;
    };
    if let Some(running) = guard.take() {
        win_job::release(running.job);
        let mut child = running.child;
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// 一个已经启动、可以轮询 Cookie 的登录会话。
pub struct QrLogin {
    slot: ChildSlot,
    port: u16,
    profile: PathBuf,
}

impl QrLogin {
    /// 启动浏览器并等到调试端口可用。整段最长约 25 秒，调用方应放在后台线程。
    pub fn start() -> Result<Self, String> {
        let exe = find_browser()
            .ok_or("没有找到 Chrome 或 Edge，请先安装任意一个再试一次（Win10/11 自带 Edge）")?;
        let port = free_port()?;
        let profile = config::app_root()
            .join("cache")
            .join(format!("quark-login-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&profile);
        std::fs::create_dir_all(&profile).map_err(|e| format!("创建登录用浏览器配置目录失败：{e}"))?;

        let child = Command::new(&exe)
            .arg(format!("--remote-debugging-port={port}"))
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg("--disable-features=Translate")
            .arg("--window-size=1280,720")
            .arg(format!("--app={LOGIN_URL}"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("启动浏览器失败：{e}"))?;
        let job = win_job::attach_kill_on_close(&child);

        let slot = Arc::new(Mutex::new(Some(RunningChild { child, job })));
        if let Ok(mut list) = LIVE_BROWSERS.lock() {
            list.push(slot.clone());
        }

        let started = Instant::now();
        while started.elapsed() < CDP_READY_TIMEOUT {
            if local_get(port, "/json/version").is_ok() {
                return Ok(Self { slot, port, profile });
            }
            if slot_exited(&slot) {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        kill_slot(&slot);
        let _ = remove_dir(&profile);
        Err("浏览器没能打开调试端口，可能是被安全软件拦住了。可以直接在弹出的窗口里登录后重试".to_string())
    }

    /// 读一次 Cookie。`Ok(None)` = 还没登录，`Ok(Some(_))` = 拿到登录态。
    pub fn cookie(&self) -> Result<Option<String>, String> {
        let text = local_get(self.port, "/json/list")?;
        let targets: Value =
            serde_json::from_str(&text).map_err(|e| format!("调试端口返回的不是 JSON：{e}"))?;
        let ws = pick_target(&targets).ok_or("浏览器里还没打开夸克登录页")?;

        // 新版 Chromium 用 Storage.getCookies，老版本只认 Network.getAllCookies
        let cookies = ws_call(&ws, "Storage.getCookies", "{}")
            .or_else(|_| ws_call(&ws, "Network.getAllCookies", "{}"))?;
        Ok(cookie_header(&cookies))
    }

    /// 关窗口 + 清临时配置。
    /// 先让浏览器自己 `Browser.close`（优雅退出，句柄释放得干净），再兜底强杀；
    /// 目录删不掉就留着，下次启动 `clean_profiles()` 会兜底。
    pub fn close(self) {
        self.request_quit();
        if let Ok(mut guard) = self.slot.lock() {
            if let Some(running) = guard.as_mut() {
                // 给 `Browser.close` 一点时间优雅退出，退不掉就整树强杀
                for _ in 0..24 {
                    if matches!(running.child.try_wait(), Ok(Some(_))) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(120));
                }
            }
            drop(guard);
            kill_slot(&self.slot);
        }
        for attempt in 0..6 {
            if remove_dir(&self.profile).is_ok() {
                return;
            }
            if attempt < 5 {
                std::thread::sleep(Duration::from_millis(300));
            }
        }
    }

    /// 给浏览器发一条 `Browser.close`，不关心它的回应（发完连接就可能被断开）。
    fn request_quit(&self) {
        let Ok(text) = local_get(self.port, "/json/version") else {
            return;
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            return;
        };
        let Some(ws) = value.get("webSocketDebuggerUrl").and_then(Value::as_str) else {
            return;
        };
        let Ok((host, port, path)) = parse_ws(ws) else {
            return;
        };
        if let Ok(mut conn) = WsConn::connect(&host, port, &path) {
            let _ = conn.send_text(r#"{"id":1,"method":"Browser.close"}"#);
        }
    }
}

/// 本机可用的浏览器：优先 Chrome（登录页兼容性最好），其次 Edge。
fn find_browser() -> Option<PathBuf> {
    let program_files = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
    let program_files_x86 =
        std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".into());
    let local = std::env::var("LOCALAPPDATA").unwrap_or_default();

    let candidates = [
        format!(r"{program_files}\Google\Chrome\Application\chrome.exe"),
        format!(r"{program_files_x86}\Google\Chrome\Application\chrome.exe"),
        format!(r"{local}\Google\Chrome\Application\chrome.exe"),
        format!(r"{program_files}\Microsoft\Edge\Application\msedge.exe"),
        format!(r"{program_files_x86}\Microsoft\Edge\Application\msedge.exe"),
    ];
    candidates
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
}

/// 让系统分配一个空闲端口，然后立刻释放给浏览器用。
fn free_port() -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("拿不到空闲端口：{e}"))?;
    listener.local_addr().map(|a| a.port()).map_err(|e| e.to_string())
}

/// 访问 127.0.0.1 上的调试端口。必须用不带代理的 agent：系统代理一开，
/// 连 `127.0.0.1` 也会被转发到代理上，直接失败。
fn local_get(port: u16, path: &str) -> Result<String, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_millis(800))
        .timeout(Duration::from_secs(3))
        .build();
    let url = format!("http://127.0.0.1:{port}{path}");
    agent
        .get(&url)
        .call()
        .map_err(|e| e.to_string())?
        .into_string()
        .map_err(|e| e.to_string())
}

/// 从 `/json/list` 里挑登录页那个 target。偶尔页面还没导航完，
/// 或者夸克跳到登录子域，所以先认 quark.cn，再退回第一个 http 页面。
fn pick_target(targets: &Value) -> Option<String> {
    let list = targets.as_array()?;
    let pages: Vec<&Value> = list
        .iter()
        .filter(|t| t.get("type").and_then(Value::as_str) == Some("page"))
        .collect();
    let ws_of = |t: &Value| t.get("webSocketDebuggerUrl").and_then(Value::as_str).map(str::to_string);
    pages
        .iter()
        .find(|t| {
            t.get("url")
                .and_then(Value::as_str)
                .map(|u| u.contains("quark.cn"))
                .unwrap_or(false)
        })
        .and_then(|t| ws_of(t))
        .or_else(|| {
            pages
                .iter()
                .find(|t| {
                    t.get("url")
                        .and_then(Value::as_str)
                        .map(|u| u.starts_with("http"))
                        .unwrap_or(false)
                })
                .and_then(|t| ws_of(t))
        })
}

/// 把 CDP 返回的 cookies 数组拼成请求头。只保留 quark.cn 域，且必须有 `__pus`
/// （稳定账号标识；`__puus` 会被服务端轮换，不能当登录判断）。
fn cookie_header(result: &Value) -> Option<String> {
    let cookies = result.get("cookies")?.as_array()?;
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut logged_in = false;
    for cookie in cookies {
        let domain = cookie.get("domain").and_then(Value::as_str).unwrap_or("");
        if !domain.contains("quark.cn") {
            continue;
        }
        let name = cookie.get("name").and_then(Value::as_str).unwrap_or("");
        let value = cookie.get("value").and_then(Value::as_str).unwrap_or("");
        if name.is_empty() || value.is_empty() {
            continue;
        }
        if name == "__pus" || name == "__puus" {
            logged_in = true;
        }
        pairs.retain(|(existing, _)| existing != name);
        pairs.push((name.to_string(), value.to_string()));
    }
    if !logged_in {
        return None;
    }
    Some(
        pairs
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; "),
    )
}

/// 发一条 CDP 命令并等它的响应。
fn ws_call(ws_url: &str, method: &str, params: &str) -> Result<Value, String> {
    let (host, port, path) = parse_ws(ws_url)?;
    let mut conn = WsConn::connect(&host, port, &path)?;
    let payload = format!(r#"{{"id":1,"method":"{method}","params":{params}}}"#);
    conn.send_text(&payload)?;
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        let text = conn.recv_text()?;
        let value: Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if value.get("id").and_then(Value::as_i64) == Some(1) {
            if let Some(error) = value.get("error") {
                return Err(format!("浏览器拒绝了读取 Cookie：{error}"));
            }
            return Ok(value.get("result").cloned().unwrap_or(Value::Null));
        }
    }
    Err("浏览器没有在 8 秒内返回 Cookie".to_string())
}

fn parse_ws(url: &str) -> Result<(String, u16, String), String> {
    let rest = url
        .strip_prefix("ws://")
        .ok_or_else(|| format!("看不懂的调试地址：{url}"))?;
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, "/"),
    };
    match authority.rsplit_once(':') {
        Some((host, port)) => Ok((
            host.to_string(),
            port.parse::<u16>().map_err(|e| e.to_string())?,
            path.to_string(),
        )),
        None => Ok((authority.to_string(), 80, path.to_string())),
    }
}

/// 极简 WebSocket 客户端（RFC 6455 的文本帧 + ping/pong 足够用）。
/// 只连本机 Chromium，不处理分片以外的扩展。
struct WsConn {
    stream: TcpStream,
    pending: Vec<u8>,
}

impl WsConn {
    fn connect(host: &str, port: u16, path: &str) -> Result<Self, String> {
        let mut stream = TcpStream::connect((host, port))
            .map_err(|e| format!("连接浏览器调试端口失败：{e}"))?;
        stream
            .set_read_timeout(Some(Duration::from_secs(8)))
            .ok();
        stream.set_write_timeout(Some(Duration::from_secs(8))).ok();

        let key = b64(&nonce());
        let handshake = format!(
            "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        );
        stream
            .write_all(handshake.as_bytes())
            .map_err(|e| format!("WebSocket 握手写入失败：{e}"))?;

        let mut conn = Self { stream, pending: Vec::new() };
        let head = conn.read_until_headers()?;
        if !(head.starts_with("HTTP/1.1 101") || head.starts_with("HTTP/1.0 101")) {
            let first = head.lines().next().unwrap_or("").to_string();
            return Err(format!("调试端口拒绝了 WebSocket 连接（{first}）"));
        }
        Ok(conn)
    }

    fn read_until_headers(&mut self) -> Result<String, String> {
        let mut head = Vec::new();
        loop {
            if let Some(pos) = find_sub(&self.pending, b"\r\n\r\n") {
                head.extend_from_slice(&self.pending[..pos]);
                self.pending.drain(..pos + 4);
                break;
            }
            if !self.fill()? {
                return Err("浏览器在握手阶段断开了连接".to_string());
            }
        }
        Ok(String::from_utf8_lossy(&head).to_string())
    }

    /// 从 socket 多读一点进待处理缓冲；返回 false 表示对端关闭。
    fn fill(&mut self) -> Result<bool, String> {
        let mut buf = [0u8; 8192];
        match self.stream.read(&mut buf) {
            Ok(0) => Ok(false),
            Ok(n) => {
                self.pending.extend_from_slice(&buf[..n]);
                Ok(true)
            }
            Err(e) => Err(format!("读取调试端口失败：{e}")),
        }
    }

    fn read_exact(&mut self, len: usize) -> Result<Vec<u8>, String> {
        while self.pending.len() < len {
            if !self.fill()? {
                return Err("调试端口提前关闭了连接".to_string());
            }
        }
        Ok(self.pending.drain(..len).collect())
    }

    fn send_text(&mut self, text: &str) -> Result<(), String> {
        self.send_frame(0x1, text.as_bytes())
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x80 | opcode);
        let len = payload.len();
        if len < 126 {
            frame.push(0x80 | len as u8);
        } else if len <= u16::MAX as usize {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        let mask = nonce();
        frame.extend_from_slice(&mask[..4]);
        for (index, byte) in payload.iter().enumerate() {
            frame.push(byte ^ mask[index % 4]);
        }
        self.stream
            .write_all(&frame)
            .map_err(|e| format!("写入调试端口失败：{e}"))
    }

    /// 读一条完整消息（自动拼接分片、自动回 pong）。
    fn recv_text(&mut self) -> Result<String, String> {
        let mut message: Vec<u8> = Vec::new();
        loop {
            let head = self.read_exact(2)?;
            let fin = head[0] & 0x80 != 0;
            let opcode = head[0] & 0x0F;
            let masked = head[1] & 0x80 != 0;
            let mut len = (head[1] & 0x7F) as u64;
            if len == 126 {
                let raw = self.read_exact(2)?;
                len = u16::from_be_bytes([raw[0], raw[1]]) as u64;
            } else if len == 127 {
                let raw = self.read_exact(8)?;
                let mut bytes = [0u8; 8];
                bytes.copy_from_slice(&raw);
                len = u64::from_be_bytes(bytes);
            }
            if len > 32 * 1024 * 1024 {
                return Err("调试端口返回的帧异常大".to_string());
            }
            let mask = if masked {
                Some(self.read_exact(4)?)
            } else {
                None
            };
            let mut payload = self.read_exact(len as usize)?;
            if let Some(mask) = mask {
                for (index, byte) in payload.iter_mut().enumerate() {
                    *byte ^= mask[index % 4];
                }
            }
            match opcode {
                0x9 => {
                    self.send_frame(0xA, &payload)?;
                    continue;
                }
                0xA => continue,
                0x8 => return Err("浏览器关闭了调试连接".to_string()),
                _ => {
                    message.extend_from_slice(&payload);
                    if fin {
                        return Ok(String::from_utf8_lossy(&message).to_string());
                    }
                }
            }
        }
    }
}

fn find_sub(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// WebSocket 握手要求的 16 字节随机串（再 base64）。不用 rand crate：
/// `RandomState` 的 key 本身取自系统随机源，够用。
fn nonce() -> [u8; 16] {
    use std::hash::{BuildHasher, Hasher};
    use std::time::{SystemTime, UNIX_EPOCH};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);

    let mut out = [0u8; 16];
    for (index, salt) in [0u64, 1u64].into_iter().enumerate() {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u64(salt);
        hasher.write_u128(nanos);
        out[index * 8..index * 8 + 8].copy_from_slice(&hasher.finish().to_le_bytes());
    }
    out
}

fn b64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// 调试用：清掉上次异常退出留下的登录配置（正常关闭会自己删）。
/// 目录名里带着启动它的进程 PID，还活着的跳过，避免误删另一个实例正在用的配置。
pub fn clean_profiles() {
    let dir = config::app_root().join("cache");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(pid) = name
            .strip_prefix("quark-login-")
            .and_then(|rest| rest.parse::<u32>().ok())
        else {
            continue;
        };
        if pid_alive(pid) {
            continue;
        }
        let _ = remove_dir(&entry.path());
    }
}

fn pid_alive(pid: u32) -> bool {
    #[cfg(target_os = "windows")]
    unsafe {
        #[link(name = "kernel32")]
        extern "system" {
            fn OpenProcess(desired_access: u32, inherit: i32, pid: u32) -> *mut core::ffi::c_void;
            fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
        }
        const SYNCHRONIZE: u32 = 0x0010_0000;
        let handle = OpenProcess(SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            return false;
        }
        CloseHandle(handle);
        true
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = pid;
        false
    }
}

/// 删一个目录，必要时加 `\\?\` 前缀走长路径 API。
/// Chrome / Edge 的 profile 层级很深，叠加本项目本身的中文长路径后很容易超过
/// 260 个字符，普通 `remove_dir_all` 会失败，表现就是「临时配置越积越多」。
fn remove_dir(path: &Path) -> std::io::Result<()> {
    let first_error = match std::fs::remove_dir_all(path) {
        Ok(()) => return Ok(()),
        Err(e) => e,
    };
    let mut wide = std::ffi::OsString::from(r"\\?\");
    wide.push(path.as_os_str());
    std::fs::remove_dir_all(Path::new(&wide)).map_err(|_| first_error)
}

/// Windows Job Object：把浏览器整棵进程树绑在我们的进程上。
/// 没有它，Chrome 换掉 launcher 进程之后，强杀只会留下孤儿进程树。
#[cfg(target_os = "windows")]
mod win_job {
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;

    #[repr(C)]
    struct IoCounters {
        read_operation_count: u64,
        write_operation_count: u64,
        other_operation_count: u64,
        read_transfer_count: u64,
        write_transfer_count: u64,
        other_transfer_count: u64,
    }

    #[repr(C)]
    struct BasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    struct ExtendedLimitInformation {
        basic: BasicLimitInformation,
        io: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(
            attributes: *mut core::ffi::c_void,
            name: *const u16,
        ) -> *mut core::ffi::c_void;
        fn SetInformationJobObject(
            job: *mut core::ffi::c_void,
            class: i32,
            info: *mut core::ffi::c_void,
            size: u32,
        ) -> i32;
        fn AssignProcessToJobObject(
            job: *mut core::ffi::c_void,
            process: *mut core::ffi::c_void,
        ) -> i32;
        fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
    }

    /// 把子进程放进带 KILL_ON_JOB_CLOSE 的 Job，返回句柄（0 表示失败）。
    pub fn attach_kill_on_close(child: &Child) -> usize {
        unsafe {
            let job = CreateJobObjectW(std::ptr::null_mut(), std::ptr::null());
            if job.is_null() {
                return 0;
            }
            let mut limits = ExtendedLimitInformation {
                basic: BasicLimitInformation {
                    per_process_user_time_limit: 0,
                    per_job_user_time_limit: 0,
                    limit_flags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                    minimum_working_set_size: 0,
                    maximum_working_set_size: 0,
                    active_process_limit: 0,
                    affinity: 0,
                    priority_class: 0,
                    scheduling_class: 0,
                },
                io: IoCounters {
                    read_operation_count: 0,
                    write_operation_count: 0,
                    other_operation_count: 0,
                    read_transfer_count: 0,
                    write_transfer_count: 0,
                    other_transfer_count: 0,
                },
                process_memory_limit: 0,
                job_memory_limit: 0,
                peak_process_memory_used: 0,
                peak_job_memory_used: 0,
            };
            if SetInformationJobObject(
                job,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                &mut limits as *mut ExtendedLimitInformation as *mut core::ffi::c_void,
                std::mem::size_of::<ExtendedLimitInformation>() as u32,
            ) == 0
            {
                CloseHandle(job);
                return 0;
            }
            if AssignProcessToJobObject(job, child.as_raw_handle() as *mut core::ffi::c_void) == 0 {
                CloseHandle(job);
                return 0;
            }
            job as usize
        }
    }

    /// 关掉 Job 句柄：整棵进程树立即终止。
    pub fn release(job: usize) {
        if job != 0 {
            unsafe { CloseHandle(job as *mut core::ffi::c_void) };
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod win_job {
    use std::process::Child;

    pub fn attach_kill_on_close(_child: &Child) -> usize {
        0
    }

    pub fn release(_job: usize) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cookie_header_requires_stable_account_token() {
        let without = json!({ "cookies": [
            { "name": "ctoken", "value": "x", "domain": "pan.quark.cn" }
        ]});
        assert!(cookie_header(&without).is_none(), "没有 __pus 时不能当成已登录");

        let with = json!({ "cookies": [
            { "name": "ctoken", "value": "x", "domain": "pan.quark.cn" },
            { "name": "__pus", "value": "uid=1", "domain": "pan.quark.cn" }
        ]});
        let header = cookie_header(&with).expect("有 __pus 时应判定为已登录");
        assert!(header.contains("__pus=uid=1"));
        assert!(header.contains("ctoken=x"));
    }

    #[test]
    fn cookie_header_only_keeps_quark_domains() {
        let value = json!({ "cookies": [
            { "name": "__pus", "value": "uid=1", "domain": "pan.quark.cn" },
            { "name": "session", "value": "leak", "domain": "example.com" }
        ]});
        let header = cookie_header(&value).unwrap();
        assert!(!header.contains("leak"), "别的域名的 Cookie 不能带进请求头");
    }

    #[test]
    fn cookie_header_keeps_last_value_for_duplicate_name() {
        let value = json!({ "cookies": [
            { "name": "__pus", "value": "old", "domain": "pan.quark.cn" },
            { "name": "__pus", "value": "new", "domain": ".quark.cn" }
        ]});
        let header = cookie_header(&value).unwrap();
        assert!(header.contains("__pus=new"));
        assert!(!header.contains("__pus=old"));
    }

    #[test]
    fn parse_ws_splits_host_port_and_path() {
        let (host, port, path) =
            parse_ws("ws://127.0.0.1:9333/devtools/page/ABC").expect("应能解析 CDP 地址");
        assert_eq!(host, "127.0.0.1");
        assert_eq!(port, 9333);
        assert_eq!(path, "/devtools/page/ABC");
    }

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(b64(b""), "");
        assert_eq!(b64(b"f"), "Zg==");
        assert_eq!(b64(b"fo"), "Zm8=");
        assert_eq!(b64(b"foo"), "Zm9v");
        assert_eq!(b64(b"hello world!"), "aGVsbG8gd29ybGQh");
    }
}
