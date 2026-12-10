@echo off
setlocal EnableExtensions DisableDelayedExpansion
chcp 65001 >nul

rem ============================================================
rem  应急启动远程：按需启动 Tailscale 与 ApolloService
rem  - 提权时通过环境变量传递自身路径，路径含单引号/空格/括号也安全
rem  - 以服务实际状态为准，任何一步未就绪都明确报失败并返回非零退出码
rem  - 不修改服务启动类型（保留现有启动类型）
rem  - 便携目录（普通用户可写）禁止执行或提权执行可变脚本，必须先部署到受保护目录
rem ============================================================

set "RS_SELF_DIR=%~dp0"
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$ErrorActionPreference = 'Stop'; try { $pf = [Environment]::GetFolderPath('ProgramFiles').TrimEnd('\') + '\'; $dir = (Get-Item -LiteralPath $env:RS_SELF_DIR -Force).FullName.TrimEnd('\') + '\'; if (-not $dir.StartsWith($pf, [StringComparison]::OrdinalIgnoreCase) -or ([IO.DriveInfo]::new([IO.Path]::GetPathRoot($pf))).DriveType -ne [IO.DriveType]::Fixed) { exit 9 }; exit 0 } catch { exit 8 }"
if errorlevel 1 goto :unprotected

net session >nul 2>&1
if errorlevel 1 goto :elevate

set "RC=0"
set "TS_EXE=%ProgramFiles%\Tailscale\tailscale.exe"

echo 正在按需启动 Tailscale 和 Apollo ...
echo.

rem 双引擎安装共用控制台动作锁与进程归属检查；独立 BAT 仍可用于旧 Apollo 主机。
if exist "%~dp0console\scripts\remote-action.ps1" goto :dual_action
sc query OsmiumSvc >nul 2>&1
if "%errorlevel%"=="1060" goto :legacy_action
echo [失败] 缺少双引擎动作脚本，无法安全确认 Osmium 状态。
pause
exit /b 1

:dual_action
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%~dp0console\scripts\remote-action.ps1" -Action start-apollo
if errorlevel 1 goto :dual_failed
goto :wait_network

:dual_failed
echo [失败] 双引擎操作未完成，请检查 %LOCALAPPDATA%\stream-relay-console\action.log。
pause
exit /b 1

:legacy_action
call :start_service Tailscale
if errorlevel 1 set "RC=1"
call :start_service ApolloService
if errorlevel 1 set "RC=1"

echo.
:wait_network
echo 等待 Tailscale 组网就绪（最多 20 秒）...
call :wait_tailscale_online 20
if errorlevel 1 set "RC=1"

echo.
echo ===== 最终状态复核 =====
call :report_running Tailscale
if errorlevel 1 set "RC=1"
call :report_running ApolloService
if errorlevel 1 set "RC=1"
if exist "%TS_EXE%" (
    echo.
    "%TS_EXE%" status
)

echo.
if "%RC%"=="0" (
    echo [就绪] 已就绪。手机打开 Tailscale 和串流客户端即可连接本机 Tailscale IP（见上方 tailscale status 输出）。
    echo 用完后运行“停止远程.bat”。
) else (
    echo [失败] 远程串流未能完全就绪，请根据上方提示排查，未就绪前请勿出门依赖远程。
)
pause
exit /b %RC%

rem ------------------------------------------------------------ 未部署到受保护目录
:unprotected
echo [失败] 当前目录不是受保护的 Program Files 子目录。
echo        便携目录里的脚本可被普通用户改写，已拒绝执行或提权执行动作脚本。
echo        请让管理员把完整目录部署到受保护的 Program Files 子目录，再运行 console\scripts\install-tasks.ps1 注册免 UAC 计划任务。
pause
exit /b 1

rem ------------------------------------------------------------ 提权
:elevate
set "RS_SELF=%~f0"
echo 需要管理员权限，正在请求 UAC 提权 ...
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -ExecutionPolicy Bypass -Command "try { $p = Start-Process -FilePath $env:RS_SELF -Verb RunAs -Wait -PassThru -ErrorAction Stop; exit $p.ExitCode } catch { Write-Host ('提权失败：' + $_.Exception.Message); exit 1223 }"
set "ELEV_RC=%errorlevel%"
if "%ELEV_RC%"=="1223" (
    echo [失败] 未能获取管理员权限（UAC 被取消或被策略阻止），未执行任何操作。
    pause
)
exit /b %ELEV_RC%

rem ------------------------------------------------------------ 子过程
rem 读取服务状态码到 SVC_STATE：1=STOPPED 2=START_PENDING 3=STOP_PENDING 4=RUNNING 0=不存在或查询失败
:svc_state
set "SVC_STATE=0"
for /f "tokens=3" %%S in ('sc query "%~1" 2^>nul ^| findstr /R /C:"^ *STATE *:"') do set "SVC_STATE=%%S"
exit /b 0

rem 等待服务进入指定状态码：%1=服务名 %2=状态码 %3=最长秒数
:wait_state
set /a "WAIT_LEFT=%~3"
:wait_state_loop
call :svc_state "%~1"
if "%SVC_STATE%"=="%~2" exit /b 0
if %WAIT_LEFT% LEQ 0 exit /b 1
set /a "WAIT_LEFT-=1"
ping -n 2 127.0.0.1 >nul
goto :wait_state_loop

:start_service
call :svc_state "%~1"
if "%SVC_STATE%"=="0" (
    echo [%~1] 服务不存在或无法查询，请确认已安装。
    exit /b 1
)
if "%SVC_STATE%"=="4" (
    echo [%~1] 已在运行，跳过启动。
    exit /b 0
)
if "%SVC_STATE%"=="3" (
    echo [%~1] 正在停止中，等待其完全停止后再启动 ...
    call :wait_state "%~1" 1 20
)
if not "%SVC_STATE%"=="2" (
    echo [%~1] 正在启动 ...
    net start "%~1" >nul 2>&1
)
rem net start 的返回码不足以判定结果（服务可能已处于 START_PENDING），以实际状态为准
call :wait_state "%~1" 4 20
if errorlevel 1 (
    echo [%~1] 启动失败：20 秒内未进入运行状态（当前状态码 %SVC_STATE%）。
    exit /b 1
)
echo [%~1] 已启动。
exit /b 0

:wait_tailscale_online
if not exist "%TS_EXE%" (
    echo [Tailscale] 未找到 "%TS_EXE%"，无法确认组网状态。
    exit /b 1
)
set /a "WAIT_LEFT=%~1"
:wait_ts_loop
"%TS_EXE%" status >nul 2>&1
if not errorlevel 1 (
    echo [Tailscale] 组网已就绪。
    exit /b 0
)
if %WAIT_LEFT% LEQ 0 (
    echo [Tailscale] 组网未就绪（可能需要登录或网络不可用），请检查 tailscale status 输出。
    exit /b 1
)
set /a "WAIT_LEFT-=1"
ping -n 2 127.0.0.1 >nul
goto :wait_ts_loop

:report_running
call :svc_state "%~1"
if "%SVC_STATE%"=="4" (
    echo [%~1] 运行中
    exit /b 0
)
echo [%~1] 未运行（状态码 %SVC_STATE%）
exit /b 1
