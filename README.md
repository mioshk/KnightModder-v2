# KnightModder · Rust + gpui 版

KnightModder 的 Rust 重写，界面层用 [gpui](https://crates.io/crates/gpui)（Zed 的 UI 框架），
业务逻辑也已经在本地实现，**不再依赖 Python 版 `../core/`**：游戏目录检测、1.5.78 版本校验、
内置 Modding API 的安装与还原、本地 Mod 的导入/启停/删除、启动游戏、在线目录与更新检查、
**在线一键安装（夸克分享转存 → 下载 → 解压进 Mods，依赖自动补齐）** 全部是真的。
两者共用同一份仓库根目录的 `config.json`。

## 运行

需要 Rust stable（1.85+）与 MSVC 工具链。

```powershell
$env:CARGO_TARGET_DIR = "$env:TEMP\km-rs-target"   # 本机必需，原因见「已知问题」
cargo run
```

首次编译会拉取约 500 个 crate（几分钟），之后的增量编译约 5–10 秒。

开发时想跳过「选择游戏 / 模式」直接看某一页：

```powershell
$env:KM_UI_PREVIEW = "home"   # home | local | online | settings
cargo run
```

不打开界面的自检（对着真实游戏目录跑一遍核心流程，打印结果）：

```powershell
cargo run -- --selftest
```

单独验证夸克分享的「解析 → 转存 → 取直链 → 下载」（不开界面，排查网盘接口用）：

```powershell
cargo run -- --quark "https://pan.quark.cn/s/xxxxxxxx" [下载目录]
```

检查本机保存的夸克 Cookie 是否还有效（显示 Cookie 长度、是否含 `__pus`/`__puus`、读到的昵称）：

```powershell
cargo run -- --whoami
```

验证扫码登录链路（会真的弹出浏览器窗口，20 秒后自动关闭；只用于开发期排查）：

```powershell
cargo run -- --qr-login
```

查看内置游戏封面资源（封面随程序打包在 `assets/art/`，无需联网）：

```powershell
cargo run -- --art
```

## 模块

| 文件 | 内容 |
| --- | --- |
| `src/theme.rs` | 设计令牌：石墨底色 + 冷色面板、4 档圆角、强调色/紫/青三套彩色、分类标签配色 |
| `src/widgets.rs` | 通用部件：图标、卡片、渐变按钮、图标按钮、徽章、标签、导航项、路径框、进度条 |
| `src/assets.rs` | gpui 的 `AssetSource`：`icons/<名>.svg` 和 `art/<appid>_header.jpg` 都打进二进制 |
| `src/text_field.rs` | 单行输入框（支持输入法组合串、选区、剪贴板），搜索框与登录框都用它 |
| `src/app.rs` | 根视图、侧边栏、顶部栏、选择页、弹窗、夸克登录弹窗、文件选择器 |
| `src/pages/home.rs` | 首页：封面横幅 + 统计、游戏根目录、Modding API、快捷操作、运行日志 |
| `src/pages/local.rs` | 本地模组：左列表 + 右详情（打开文件夹 / 编辑配置 / README / 设置目录 / 启停 / 删除） |
| `src/pages/online.rs` | 在线模组：707 条社区目录（虚拟列表，启动即自动拉取）+ 行内安装/更新 + 详情卡（依赖状态、安装进度） |
| `src/pages/settings.rs` | 设置：夸克账号（登录/重登/验证/退出）、下载缓存、并发数、当前实例 |

图标资源在 `assets/icons/`：29 个手写的 16×16 描边 SVG，统一用 `currentColor`，
调用处是 `widgets::icon("folder", 16., ACCENT)`。

后端（`src/backend/`）：

| 文件 | 内容 |
| --- | --- |
| `config.rs` | 读写共用 `config.json`（debug 用仓库根，release 用 exe 同级），自动去 UTF-8 BOM |
| `paths.rs` | 路径规范化与各目录定位；`assets/builtin` 在源码、onedir、onefile 三种形态下的查找 |
| `version.rs` | 版本门禁：`hollow_knight_Data/globalgamemanagers` 的 SHA256 → 1.5.78.11833 |
| `api.rs` | 用内置离线包安装 Modding API、用内置 1.5.78 原版 dll 还原；带互斥锁 |
| `mods.rs` | 扫描 Mods / Mods/Disabled、读写 `.metadata.json`、导入/启停/删除，以及定位 Mod 目录 / 配置文件 / README |
| `art.rs` | 内置游戏封面定位（空洞骑士 / 丝之歌）与 README 图片缓存 |
| `launch.rs` | 启动游戏（Steam 官方安装走 `steam://rungameid/367520`）、打开目录/链接、单实例检测 |
| `steam.rs` | 注册表 + `libraryfolders.vdf` + `appmanifest_367520.acf` 解析，判断是否 Steam 官方安装 |
| `net.rs` | 实时源优先的 ModLinksCN 抓取与解析、更新检查、WinINET 代理、TLS（封面下载也复用它） |
| `quark.rs` | 夸克客户端：Cookie 校验与登录取昵称、分享解析 → 转存 → 取直链 → 流式下载；令牌过期自动刷新重试 |
| `quark_login.rs` | 扫码登录：临时配置启动系统 Chrome/Edge 显示登录页，手写 WebSocket 客户端走 CDP 读 Cookie（含 HttpOnly）；Job Object 保证整棵浏览器进程树随主程序退出 |
| `online_install.rs` | 在线安装编排：依赖优先、已装跳过、下载缓存复用、sha256 校验、解压落盘、写 `.metadata.json` |
| `fsutil.rs` | zip 判断/解压、递归复制与删除 |

## 已实现 / 还没做

- 已实现：游戏目录自动检测与手动选择、1.5.78 哈希门禁、内置包安装/还原 Modding API、
  本地 Mod 导入（zip 解压到 `Mods/<名字>/`）、启停、删除（连 `.metadata.json` 一起清）、
  本地详情卡的「打开 Mod 文件夹 / 编辑配置文件 / 看 README / 打开设置目录」、
  启动游戏、在线目录**进页面自动拉取**（实时源 → jsDelivr 兜底）、按中文名/英文 id 搜索、
  行内「安装 / 更新 / 已安装 / 进度%」、详情卡「安装到本地 / 重新安装 / 更新到 vX」、
  自动先装缺的在线依赖、本地页「待更新」徽章与一键更新、更新检查、设置持久化、
  **应用内夸克扫码登录**（点「扫码登录」弹出独立浏览器窗口，用手机夸克 App 扫码，
  拿到 Cookie 后自动校验落盘并关窗；复制粘贴 Cookie 仍作为兜底保留）、
  两张游戏封面随程序打包，断网也能显示。
- 还没做：BepInEx 模式（界面上标「适配中」）、Mod 详情里的 README 渲染与「一键翻译」。

扫码登录的实现说明：没有用 Playwright——它要么要求机器上装 Node + 一整套 Chromium
（分发体积 300MB 起），要么要求装 Python。这里直接用 Windows 自带的 Edge / 本机 Chrome，
通过浏览器自带的 DevTools 协议（WebSocket + CDP）读 Cookie，零额外运行时依赖；
Playwright 底层用的也是同一套协议。浏览器跑在 `cache/quark-login-<pid>` 的临时配置里，
不碰用户日常浏览器；拿到的 Cookie 会写进 `config.json` 的 `quark_cookie`，
与 Python 版共用。

## 已知问题

**150% 缩放下的窗口尺寸（已在代码里绕过）**
gpui 的 Windows 后端首次建窗时按逻辑像素创建窗口，却按物理像素渲染，结果是
窗口比内容小 1/3、右侧被裁掉；`Window::resize` 内部走异步 `SetWindowPos`，实测不生效。
`src/app.rs` 的 `apply_physical_size()` 在首帧后用原生 `SetWindowPos` 按
`1180×760 × 缩放` 重设物理尺寸并居中。等 gpui 修复后可以直接删掉这段。

**其他**
- 标题栏仍是 Windows 原生标题栏，没有做 Zed 那种自绘标题栏。
- `ureq` 2 不会自动启用 TLS：必须把 `native_tls::TlsConnector` 传进 `AgentBuilder`，
  否则所有 https 请求都会报 `Unknown Scheme: cannot make HTTPS request because no TLS backend is configured`。
- 仓库里的 `config.json` / `.metadata.json` 都是带 BOM 的（PowerShell / Python 写的），
  解析前必须 `trim_start_matches('\u{feff}')`。

**构建目录必须离开本项目路径（重要）**

在本目录里直接用默认的 `target` 编译会失败，而且不是随机的：
本仓库路径含中文（`我做的可爱的网页和APP们`），rustc 用 `\\?\` 前缀写 `-C metadata`
产物时，在这条长中文路径下反复产生损坏的目录项。实测三次全挂，报错依次是
`error[E0786]: found invalid metadata files for crate 'stacksafe'`、
`LINK : fatal error LNK1181: 无法打开输入文件 ...\libconvert_case-*.rlib`，
事后 `target` 里能查到「文件或目录损坏且无法读取 (0x80070570)」的目录。

把 `CARGO_TARGET_DIR` 指到纯 ASCII 路径（`$env:TEMP\km-rs-target`）后完整编译一次通过。
所以**不要**为了图方便去掉这个环境变量，否则会一边编译失败一边继续损坏文件系统。
彻底解决的办法是把 Rust 工程挪到纯 ASCII 路径下（例如 `E:\dev\KnightModder`）再编译。

已损坏的 `target`、`target.corrupt` 用普通删除方式删不掉（`0x80070570`），
需要管理员权限执行一次 `chkdsk E: /f`（盘在使用中会提示重启后扫描），扫描修掉坏目录项
之后再用 `Remove-Item -Recurse -Force` 删除。
