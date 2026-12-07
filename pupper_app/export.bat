@echo off
rem ---------------------------------------------------------------------------
rem  Exporter for the Pupper Link desktop app (Windows).
rem
rem  Tauri cannot cross-compile: the installer it produces always targets the OS
rem  doing the building. So this menu builds the Windows bundle natively and
rem  prints what to run on the other platforms instead of pretending otherwise.
rem
rem  The first export installs the npm and cargo dependencies, which takes a few
rem  minutes; later exports reuse them.
rem ---------------------------------------------------------------------------

setlocal EnableExtensions EnableDelayedExpansion
cd /d "%~dp0"

set "APP_DIR=%~dp0"
if "%APP_DIR:~-1%"=="\" set "APP_DIR=%APP_DIR:~0,-1%"

rem ------------------------------------------------------------------ helpers
goto :main

:hr
echo ------------------------------------------------------------
exit /b 0

:pause_key
echo.
echo Press Enter to return to the menu . . .
set "PAUSE_INPUT="
set /p "PAUSE_INPUT="
exit /b 0

:die
call :hr
echo ERROR: %~1
call :hr
echo Press Enter to close . . .
set "PAUSE_INPUT="
set /p "PAUSE_INPUT="
exit /b 1

rem ------------------------------------------------------------------ dependencies
:require_tools
set "MISSING="
where node >nul 2>&1 || set "MISSING=!MISSING!  - node 18+  (https://nodejs.org)!LF!"
where npm  >nul 2>&1 || set "MISSING=!MISSING!  - npm!LF!"
where cargo >nul 2>&1 || set "MISSING=!MISSING!  - Rust     (https://rustup.rs)!LF!"
where rustc >nul 2>&1 || set "MISSING=!MISSING!  - rustc!LF!"

if defined MISSING (
    call :hr
    echo Missing prerequisites:
    echo !MISSING!
    call :hr
    call :die "install the tools above, then run this again"
)
exit /b 0

rem ``npm ci`` is reproducible but needs package-lock.json to be present and in
rem sync; fall back to ``npm install`` so a hand-edited package.json still works.
:install_node_deps
if exist "%APP_DIR%\node_modules" (
    echo npm dependencies already installed.
    exit /b 0
)
call :hr
echo Installing npm dependencies...
call :hr
if exist "%APP_DIR%\package-lock.json" (
    call npm ci
    if errorlevel 1 call npm install
) else (
    call npm install
)
if errorlevel 1 call :die "npm install failed"
exit /b 0

:warm_cargo_cache
echo Fetching Rust crates...
pushd "%APP_DIR%\src-tauri"
call cargo fetch
popd
exit /b 0

rem ------------------------------------------------------------------ build
:build_windows
call :hr
echo Building Windows NSIS installer (.exe)
echo   npx tauri build --bundles nsis
call :hr
call npx tauri build --bundles nsis
if errorlevel 1 call :die "build failed, see the log above"

call :hr
echo Done. Artefacts:
if exist "%APP_DIR%\src-tauri\target\release\bundle\nsis" (
    for /r "%APP_DIR%\src-tauri\target\release\bundle\nsis" %%F in (*.exe) do echo   %%F
) else (
    echo   (nothing found - did the build get that far?)
)
call :hr
exit /b 0

:not_this_platform
call :hr
echo This machine is Windows, so it cannot produce %~1 installers.
echo Tauri bundles the OS it is built on and has no cross-compiler.
call :hr
echo Build %~1 by either:
echo   1) running the exporter on a %~1 machine, or
echo   2) pushing the repo - .github/workflows/pupper-app.yml builds every
echo      platform on GitHub's runners and attaches the artefacts to a release.
call :hr
call :die "nothing to build here"

:build_macos
call :not_this_platform macOS

:build_linux
call :not_this_platform Linux

rem ------------------------------------------------------------------ checks
:run_tests
call :hr
echo TypeScript type check
call :hr
pushd "%APP_DIR%"
call npx tsc --noEmit
if errorlevel 1 (
    popd
    call :die "the frontend does not type check"
)
popd

call :hr
echo Rust unit tests
call :hr
pushd "%APP_DIR%\src-tauri"
call cargo test
if errorlevel 1 (
    popd
    call :die "the Rust tests failed"
)
popd

call :hr
echo All checks passed.
call :hr
exit /b 0

:dev_mode
call :hr
echo Starting the app in dev mode (hot reload). Close the window to return.
call :hr
call npx tauri dev
exit /b 0

rem ------------------------------------------------------------------ menu
:main
call :require_tools
call :install_node_deps
call :warm_cargo_cache

:menu
call :hr
echo   Mini Pupper - Pupper Link app exporter
echo   %APP_DIR%
echo   host: Windows
call :hr
echo   1^) Export for Windows      ^(.exe installer^)
echo   2^) Export for macOS        ^(not possible here^)
echo   3^) Export for Linux        ^(not possible here^)
echo   4^) Type check + unit tests
echo   5^) Run in dev mode
echo   0^) Quit
call :hr
set "CHOICE="
set /p "CHOICE=Choose: "
if not defined CHOICE goto :eof

if "%CHOICE%"=="1" (
    call :build_windows
    call :pause_key
    goto :menu
)
if "%CHOICE%"=="2" (
    call :build_macos
    call :pause_key
    goto :menu
)
if "%CHOICE%"=="3" (
    call :build_linux
    call :pause_key
    goto :menu
)
if "%CHOICE%"=="4" (
    call :run_tests
    call :pause_key
    goto :menu
)
if "%CHOICE%"=="5" (
    call :dev_mode
    call :pause_key
    goto :menu
)
if "%CHOICE%"=="0" goto :eof

echo Unknown option: %CHOICE%
goto :menu
