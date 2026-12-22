//! 插件 WebView 宿主：为插件包里的 `ui/` 目录提供本地协议并桥接 JS 与 DLL。
//!
//! 宿主不关心插件界面长什么样，只提供通用能力：
//!   km.invoke(action, payload) -> 调用 DLL 的 km_plugin_action 并返回 ActionResult
//!   km.pickFile({ prompt, multiple }) -> 系统文件选择框：单选返回路径或 null，多选返回路径数组
//!   km.pickFolder({ prompt }) -> 系统目录选择框：返回目录路径或 null
//!   km.getOp(opId) -> 查询在线一键安装进度
//!   km.onEvent(fn) -> 接收宿主推送的事件（refresh / op_done）

use std::borrow::Cow;
use std::ffi::CString;
use std::os::raw::c_char;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use raw_window_handle::{HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle};
use serde_json::Value;
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::http::{header::CONTENT_TYPE, Request, Response as HttpResponse};
use wry::{
    NewWindowResponse, Rect, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows,
};

pub const PROTOCOL: &str = "kmplugin";

/// JS 收到的宿主消息。
#[derive(Clone, Debug)]
pub enum WebMessage {
    Invoke {
        id: u64,
        action: String,
        payload: Value,
    },
    PickFile {
        id: u64,
        prompt: String,
        multiple: bool,
        directories: bool,
    },
    GetOp {
        id: u64,
        op_id: String,
    },
}

const INIT_SCRIPT: &str = r#"
(() => {
  if (window.km) return;
  let seq = 0;
  const pending = new Map();
  const listeners = [];
  function send(msg) { window.ipc.postMessage(JSON.stringify(msg)); }
  function call(type, payload) {
    return new Promise((resolve) => {
      const id = ++seq;
      pending.set(id, resolve);
      send(Object.assign({ type, id }, payload || {}));
    });
  }
  window.km = Object.freeze({
    invoke(action, payload) {
      return call("invoke", { action, payload: payload === undefined ? null : payload });
    },
    pickFile(options) {
      return call("pick_file", { options: options || {} });
    },
    pickFolder(options) {
      return call("pick_file", { options: Object.assign({}, options || {}, { directories: true }) });
    },
    getOp(opId) {
      return call("get_op", { op_id: opId });
    },
    onEvent(fn) {
      if (typeof fn === "function") listeners.push(fn);
      return () => {
        const index = listeners.indexOf(fn);
        if (index >= 0) listeners.splice(index, 1);
      };
    }
  });
  window.__kmResolve = function (id, data) {
    const resolve = pending.get(id);
    if (!resolve) return;
    pending.delete(id);
    resolve(data);
  };
  window.__kmEmit = function (event) {
    for (const fn of listeners.slice()) {
      try { fn(event); } catch (_) {}
    }
  };
})();
"#;

pub struct PluginWebView {
    webview: WebView,
    /// 保持 WebContext 存活，直到 WebView 关闭；数据目录在系统本地应用数据里。
    _context: WebContext,
    messages: Arc<Mutex<Vec<WebMessage>>>,
    last_bounds: Option<[i32; 4]>,
    visible: bool,
}

/// 仅携带父窗口 HWND，用于在 gpui 前景任务里（不持有 App 借用时）创建 WebView2 子窗口。
/// wry 的同步创建会抽干当前线程消息队列，不能直接在 gpui 的点击/更新回调里调用。
pub struct ParentHwnd(pub isize);

impl HasWindowHandle for ParentHwnd {
    fn window_handle(&self) -> Result<WindowHandle<'_>, raw_window_handle::HandleError> {
        let hwnd = std::num::NonZeroIsize::new(self.0)
            .ok_or(raw_window_handle::HandleError::Unavailable)?;
        let handle = Win32WindowHandle::new(hwnd);
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(handle)) })
    }
}

fn mime_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        _ => "application/octet-stream",
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn serve_ui(root: &Path, entry_name: &str, request: &Request<Vec<u8>>) -> HttpResponse<Cow<'static, [u8]>> {
    let raw_path = percent_decode(request.uri().path());
    let rel = raw_path.trim_start_matches('/');
    let rel = if rel.is_empty() { entry_name } else { rel };
    let rel_path = Path::new(rel);
    let safe = rel_path.components().all(|component| {
        matches!(
            component,
            Component::Normal(_) | Component::CurDir
        )
    });
    let file = if safe { root.join(rel_path) } else { PathBuf::new() };
    let canonical_root = root.canonicalize().ok();
    let canonical_file = file.canonicalize().ok();
    let allowed = match (&canonical_root, &canonical_file) {
        (Some(root), Some(file)) => file.starts_with(root) && file.is_file(),
        _ => false,
    };
    if !allowed {
        let body: Cow<'static, [u8]> = b"Not Found".to_vec().into();
        return HttpResponse::builder()
            .status(404)
            .header(CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(body)
            .unwrap();
    }
    let file = canonical_file.unwrap();
    match std::fs::read(&file) {
        Ok(bytes) => HttpResponse::builder()
            .status(200)
            .header(CONTENT_TYPE, mime_for(&file))
            .header("Cache-Control", "no-store")
            .body(Cow::Owned(bytes))
            .unwrap(),
        Err(e) => HttpResponse::builder()
            .status(500)
            .header(CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(Cow::Owned(format!("读取失败：{e}").into_bytes()))
            .unwrap(),
    }
}

/// 单 DLL 插件内嵌界面资源导出：`km_plugin_ui(name, &len) -> 静态数据指针`。
#[allow(non_camel_case_types)]
type KmPluginUi = unsafe extern "C" fn(*const c_char, *mut usize) -> *const u8;

fn not_found_response() -> HttpResponse<Cow<'static, [u8]>> {
    HttpResponse::builder()
        .status(404)
        .header(CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Cow::from(b"Not Found".to_vec()))
        .unwrap()
}

/// 从插件 DLL 内嵌资源里读取界面文件（单 DLL 插件不落地 ui/ 目录）。
fn serve_embedded(dll: &Path, request: &Request<Vec<u8>>) -> HttpResponse<Cow<'static, [u8]>> {
    let raw_path = percent_decode(request.uri().path());
    let rel = raw_path.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    let safe = Path::new(rel)
        .components()
        .all(|component| matches!(component, Component::Normal(_) | Component::CurDir));
    if !safe {
        return not_found_response();
    }
    let Ok(lib) = (unsafe { libloading::Library::new(dll) }) else {
        return HttpResponse::builder()
            .status(500)
            .header(CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(Cow::Owned(format!("加载插件 DLL 失败：{}", dll.display()).into_bytes()))
            .unwrap();
    };
    let Ok(func) = (unsafe { lib.get::<KmPluginUi>(b"km_plugin_ui\0") }) else {
        return not_found_response();
    };
    let Ok(c_name) = CString::new(rel) else {
        return not_found_response();
    };
    let mut len: usize = 0;
    let ptr = unsafe { func(c_name.as_ptr(), &mut len as *mut usize) };
    if ptr.is_null() || len == 0 {
        return not_found_response();
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
    HttpResponse::builder()
        .status(200)
        .header(CONTENT_TYPE, mime_for(Path::new(rel)))
        .header("Cache-Control", "no-store")
        .body(Cow::Owned(bytes))
        .unwrap()
}

enum UiSource {
    /// 磁盘上的插件包：ui 目录 + 入口文件名。
    Dir { root: PathBuf, entry_name: String },
    /// 单 DLL 插件：界面资源内嵌在 DLL 里。
    Embedded { dll: PathBuf },
}

/// WebView2 用户数据目录放在系统本地应用数据里，避免在 exe 旁边生成 `<exe>.WebView2` 文件夹。
fn webview_data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|dir| dir.join("KnightModder").join("WebView2"))
        .unwrap_or_else(|| std::env::temp_dir().join("KnightModder-WebView2"))
}

impl PluginWebView {
    /// 为插件包创建一个隐藏的 WebView2 子窗口，加载磁盘 `ui_entry` 对应的页面。
    pub fn open<W: HasWindowHandle>(parent: &W, ui_entry: &Path) -> Result<Self, String> {
        let ui_root = ui_entry
            .parent()
            .ok_or_else(|| "插件界面入口路径不合法".to_string())?
            .to_path_buf();
        let entry_name = ui_entry
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("index.html")
            .to_string();
        Self::open_with(parent, UiSource::Dir { root: ui_root, entry_name })
    }

    /// 为单 DLL 插件创建 WebView2 子窗口，界面资源从 DLL 内嵌数据读取。
    pub fn open_embedded<W: HasWindowHandle>(parent: &W, dll: &Path) -> Result<Self, String> {
        Self::open_with(
            parent,
            UiSource::Embedded {
                dll: dll.to_path_buf(),
            },
        )
    }

    fn open_with<W: HasWindowHandle>(parent: &W, source: UiSource) -> Result<Self, String> {
        let entry_name = match &source {
            UiSource::Dir { entry_name, .. } => entry_name.clone(),
            UiSource::Embedded { .. } => "index.html".to_string(),
        };
        let url = format!("{PROTOCOL}://localhost/{entry_name}");

        let messages: Arc<Mutex<Vec<WebMessage>>> = Arc::new(Mutex::new(Vec::new()));
        let queue_for_ipc = messages.clone();
        let data_dir = webview_data_dir();
        std::fs::create_dir_all(&data_dir).map_err(|e| {
            format!(
                "无法创建插件 WebView 数据目录（{}）：{e}",
                data_dir.display()
            )
        })?;
        let mut context = WebContext::new(Some(data_dir));
        let builder = WebViewBuilder::new_with_web_context(&mut context)
            .with_background_color((10, 12, 18, 255))
            .with_visible(false)
            .with_default_context_menus(false)
            .with_url(url)
            .with_initialization_script(INIT_SCRIPT)
            .with_custom_protocol(PROTOCOL.to_string(), move |_id, request| match &source {
                UiSource::Dir { root, entry_name } => serve_ui(root, entry_name, &request),
                UiSource::Embedded { dll } => serve_embedded(dll, &request),
            })
            .with_navigation_handler(|url| {
                url.starts_with("http://kmplugin.localhost")
                    || url.starts_with("kmplugin://localhost")
                    || url == "about:blank"
                    || url.starts_with("data:")
            })
            .with_new_window_req_handler(|_url, _features| NewWindowResponse::Deny)
            .with_ipc_handler(move |request: Request<String>| {
                let Ok(value) = serde_json::from_str::<Value>(request.body()) else {
                    return;
                };
                let id = value.get("id").and_then(Value::as_u64).unwrap_or(0);
                let message = match value.get("type").and_then(Value::as_str).unwrap_or("") {
                    "invoke" => Some(WebMessage::Invoke {
                        id,
                        action: value
                            .get("action")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        payload: value.get("payload").cloned().unwrap_or(Value::Null),
                    }),
                    "pick_file" => {
                        let options = value.get("options").cloned().unwrap_or(Value::Null);
                        Some(WebMessage::PickFile {
                            id,
                            prompt: options
                                .get("prompt")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                            multiple: options
                                .get("multiple")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                            directories: options
                                .get("directories")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                        })
                    }
                    "get_op" => Some(WebMessage::GetOp {
                        id,
                        op_id: value
                            .get("op_id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    }),
                    _ => None,
                };
                if let Some(message) = message {
                    if let Ok(mut queue) = queue_for_ipc.lock() {
                        queue.push(message);
                    }
                }
            });

        let webview = builder
            .build_as_child(parent)
            .map_err(|e| format!("无法创建插件 WebView（请确认系统已安装 WebView2 Runtime）：{e}"))?;
        Ok(Self {
            webview,
            _context: context,
            messages,
            last_bounds: None,
            visible: false,
        })
    }

    /// 读取并清空 JS 发来的消息。
    pub fn drain_messages(&self) -> Vec<WebMessage> {
        self.messages
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }

    pub fn evaluate_script(&self, js: &str) -> Result<(), String> {
        self.webview.evaluate_script(js).map_err(|e| e.to_string())
    }

    /// 用逻辑像素设置子窗口位置，内部按 DPI 换算成物理像素；只在不同时下发一次。
    pub fn set_logical_bounds(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        scale: f32,
    ) -> Result<(), String> {
        let x = (x * scale).round() as i32;
        let y = (y * scale).round() as i32;
        let w = (width * scale).round() as i32;
        let h = (height * scale).round() as i32;
        let bounds = [x, y, w.max(1), h.max(1)];
        if self.last_bounds != Some(bounds) {
            self.webview
                .set_bounds(Rect {
                    position: PhysicalPosition::new(bounds[0], bounds[1]).into(),
                    size: PhysicalSize::new(bounds[2], bounds[3]).into(),
                })
                .map_err(|e| e.to_string())?;
            self.last_bounds = Some(bounds);
        }
        if !self.visible {
            self.webview
                .set_visible(true)
                .map_err(|e| e.to_string())?;
            self.visible = true;
        }
        Ok(())
    }

    pub fn hide(&mut self) {
        if self.visible {
            let _ = self.webview.set_visible(false);
            self.visible = false;
        }
    }
}
