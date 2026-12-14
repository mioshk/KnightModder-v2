@echo off
chcp 936 >nul
setlocal EnableExtensions EnableDelayedExpansion
title KnightModder 体积优化打包

rem 体积优化只在这个脚本里生效；Cargo.toml 保持默认快速编译。
rem 使用独立 target 目录，避免和日常快速编译互相覆盖缓存。
set "KM_SKIP_ICON="
set "CARGO_PROFILE_RELEASE_PANIC="
set "CARGO_PROFILE_RELEASE_OPT_LEVEL=z"
set "CARGO_PROFILE_RELEASE_LTO=fat"
set "CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1"
set "CARGO_PROFILE_RELEASE_STRIP=symbols"

set "ROOT=%~dp0"
set "TARGET=%TEMP%\KnightModder-rust-target-size"
set "DIST=%ROOT%dist"
set "SRC_EXE=%TARGET%\release\knightmodder.exe"

echo.
echo ==================================================
echo   KnightModder 体积优化打包
echo ==================================================
echo.
echo [注意] 本脚本使用 fat LTO，打包会比平时慢；
echo        日常修改代码后的编译仍是默认快速模式，不受影响。
echo.

pushd "%ROOT%" >nul
if errorlevel 1 (
    echo [错误] 无法进入项目目录：%ROOT%
    goto fail
)

where cargo >nul 2>&1
if errorlevel 1 (
    echo [错误] 没找到 cargo，请先安装 Rust stable + MSVC 工具链。
    goto fail
)

if not exist "%ROOT%assets\icon.ico" (
    echo [错误] 缺少应用图标：%ROOT%assets\icon.ico
    goto fail
)

set "VER="
for /f "usebackq tokens=2 delims== " %%v in (`findstr /r /c:"^version *= *" "%ROOT%Cargo.toml"`) do (
    set "VER=%%~v"
    goto version_found
)
:version_found
if not defined VER (
    echo [错误] 无法从 Cargo.toml 读取版本号。
    goto fail
)

tasklist 2>nul | find /I "knightmodder.exe" >nul
if not errorlevel 1 goto running

if not exist "%DIST%" (
    mkdir "%DIST%" >nul
    if errorlevel 1 (
        echo [错误] 无法创建输出目录：%DIST%
        goto fail
    )
)

set "MAXN=0"
if exist "%DIST%\KnightModder v%VER%.*.exe" (
    for %%F in ("%DIST%\KnightModder v%VER%.*.exe") do (
        set "FNAME=%%~nxF"
        set "REST=!FNAME:KnightModder v%VER%.=!"
        for /f "tokens=1 delims=." %%n in ("!REST!") do (
            set /a CANDIDATE=%%n
            if !CANDIDATE! GTR !MAXN! set "MAXN=!CANDIDATE!"
        )
    )
)
set /a NEXT=MAXN+1

:choose_out
set "OUT_EXE=%DIST%\KnightModder v%VER%.%NEXT%.exe"
if exist "%OUT_EXE%" (
    set /a NEXT+=1
    goto choose_out
)

echo [1/3] 编译体积优化版 Release...
echo       目标目录：%TARGET%
echo       版本：    %VER%
echo       输出：    %OUT_EXE%
set "CARGO_TARGET_DIR=%TARGET%"
cargo build --release --manifest-path "%ROOT%Cargo.toml"
if errorlevel 1 (
    echo [错误] 编译失败。请确认已安装 Windows SDK 且 rc.exe 可用。
    goto fail
)

if not exist "%SRC_EXE%" (
    echo [错误] 编译成功但没找到：%SRC_EXE%
    goto fail
)

echo [2/3] 检查产物...
for %%F in ("%SRC_EXE%") do echo       编译产物：%%~zF 字节

echo [3/3] 复制到 dist...
copy /Y "%SRC_EXE%" "%OUT_EXE%" >nul
if errorlevel 1 (
    echo [错误] 复制失败：%OUT_EXE%
    goto fail
)

echo.
echo 完成！文件已生成：
for %%F in ("%OUT_EXE%") do echo   %%~fF  ^(%%~zF 字节^)
echo.
echo 这个 exe 已内嵌图标，可直接单独拷走使用。
echo 旧 exe 全部保留；dist\config.json 未被脚本读取或修改。
echo.

popd
pause
exit /b 0

:running
echo [错误] KnightModder 正在运行，请先关闭软件再打包。
goto fail

:fail
echo.
echo 打包失败。
echo.
popd
pause
exit /b 1
