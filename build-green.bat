@echo off
chcp 936 >nul
setlocal EnableExtensions DisableDelayedExpansion
title KnightModder 绿色版一键打包

rem 正常打包必须内嵌图标，避免继承外面调试时设过的跳过开关。
set "KM_SKIP_ICON="

set "ROOT=%~dp0"
set "TARGET=%TEMP%\KnightModder-rust-target"
set "DIST=%ROOT%dist"
set "SRC_EXE=%TARGET%\release\knightmodder.exe"

echo.
echo ==================================================
echo   KnightModder 绿色版一键打包
echo ==================================================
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

set "OUT_EXE=%DIST%\KnightModder v%VER% 绿色版.exe"

tasklist 2>nul | find /I "knightmodder.exe" >nul
if not errorlevel 1 goto running
tasklist 2>nul | find /I "KnightModder v" >nul
if not errorlevel 1 goto running

if not exist "%DIST%" (
    mkdir "%DIST%" >nul
    if errorlevel 1 (
        echo [错误] 无法创建输出目录：%DIST%
        goto fail
    )
)

echo [1/3] 编译 Release 版本...
echo       目标目录：%TARGET%
echo       Version:  %VER%
set "CARGO_TARGET_DIR=%TARGET%"
cargo build --release --manifest-path "%ROOT%Cargo.toml"
if errorlevel 1 (
    echo [错误] 编译失败。请确认已安装 Windows SDK 且 reg.exe / rc.exe 可用。
    goto fail
)

if not exist "%SRC_EXE%" (
    echo [错误] 编译成功但没找到：%SRC_EXE%
    goto fail
)

echo [2/3] 准备输出文件...
if exist "%OUT_EXE%.old" del /F /Q "%OUT_EXE%.old" >nul 2>&1
if exist "%OUT_EXE%" (
    move /Y "%OUT_EXE%" "%OUT_EXE%.old" >nul
    if errorlevel 1 (
        echo [错误] 旧文件被占用，无法覆盖：
        echo        %OUT_EXE%
        echo 请先关闭资源管理器里对该文件的预览，或手动删除后再试。
        goto fail
    )
)

echo [3/3] 复制到 dist...
copy /Y "%SRC_EXE%" "%OUT_EXE%" >nul
if errorlevel 1 (
    echo [错误] 复制失败：%OUT_EXE%
    goto fail
)

if exist "%OUT_EXE%.old" del /F /Q "%OUT_EXE%.old" >nul 2>&1

echo.
echo 完成！绿色版已生成：
for %%F in ("%OUT_EXE%") do echo   %%~fF  ^(%%~zF 字节^)
echo.
echo 图标、SVG 图标、游戏封面都已内嵌，这个 exe 可单独拷走使用。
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