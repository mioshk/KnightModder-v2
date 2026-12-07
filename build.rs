#[cfg(windows)]
fn main() {
    // 仅用于跳过图标资源编译的验证场景，正常构建不会设置这个变量。
    if std::env::var_os("KM_SKIP_ICON").is_some() {
        return;
    }
    let mut res = winres::WindowsResource::new();
    res.set_icon("assets/icon.ico");
    res.compile().expect("failed to embed Windows icon");
}

#[cfg(not(windows))]
fn main() {}
