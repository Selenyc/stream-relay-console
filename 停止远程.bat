@echo off
setlocal EnableExtensions DisableDelayedExpansion
chcp 65001 >nul

rem ============================================================
rem  应急停止远程：停止 ApolloService → 清理归属本机安装目录的残留进程 → 停止 Tailscale
rem  - 提权时通过环境变量传递自身路径，路径含单引号/空格/括号也安全
rem  - 只清理可执行路径位于对应服务安装目录内的进程，避免误杀无关的 Sunshine 等同名进程
rem  - 最后复核服务实际状态，任一未停止都明确报失败并返回非零退出码
rem  - 便携目录（普通用户可写）禁止执行或提权执行可变脚本，必须先部署到受保护目录
rem ============================================================

set "RS_SELF_DIR=%~dp0"
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$ErrorActionPreference = 'Stop'; try { $pf = [Environment]::GetFolderPath('ProgramFiles').TrimEnd('\') + '\'; $dir = (Get-Item -LiteralPath $env:RS_SELF_DIR -Force).FullName.TrimEnd('\') + '\'; if (-not $dir.StartsWith($pf, [StringComparison]::OrdinalIgnoreCase) -or ([IO.DriveInfo]::new([IO.Path]::GetPathRoot($pf))).DriveType -ne [IO.DriveType]::Fixed) { exit 9 }; exit 0 } catch { exit 8 }"
if errorlevel 1 goto :unprotected

net session >nul 2>&1
if errorlevel 1 goto :elevate

set "RC=0"

echo 正在按需停止 Apollo 和 Tailscale ...
echo.

rem 双引擎安装共用控制台动作锁与进程归属检查；独立 BAT 仍可用于旧 Apollo 主机。
if exist "%~dp0console\scripts\remote-action.ps1" goto :dual_action
sc query OsmiumSvc >nul 2>&1
if "%errorlevel%"=="1060" goto :legacy_action
echo [失败] 缺少双引擎动作脚本，无法安全确认 Osmium 状态。
pause
exit /b 1

:dual_action
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%~dp0console\scripts\remote-action.ps1" -Action stop
if errorlevel 1 goto :dual_failed
goto :dual_stopped

:dual_failed
echo [失败] 双引擎操作未完成，请检查 %LOCALAPPDATA%\stream-relay-console\action.log。
pause
exit /b 1

:legacy_action
call :stop_service ApolloService
if errorlevel 1 set "RC=1"
call :kill_owned ApolloService sunshine.exe
if errorlevel 1 set "RC=1"
call :kill_owned Tailscale tailscale-ipn.exe
if errorlevel 1 set "RC=1"
call :stop_service Tailscale
if errorlevel 1 set "RC=1"

echo.
echo ===== 最终状态复核 =====
call :report_stopped ApolloService
if errorlevel 1 set "RC=1"
call :report_stopped Tailscale
if errorlevel 1 set "RC=1"

echo.
if "%RC%"=="0" (
    echo [已停止] 串流端口已关闭。
) else (
    echo [失败] 远程服务未能完全停止，请根据上方提示排查（可在服务管理器中手动停止）。
)
pause
exit /b %RC%

:dual_stopped
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command "try { $s = @(Get-CimInstance Win32_Service -ErrorAction Stop | Where-Object { $_.Name -in 'OsmiumSvc','ApolloService','Tailscale' }); if (@($s | Where-Object State -ne 'Stopped').Count) { exit 1 }; exit 0 } catch { exit 1 }"
if errorlevel 1 goto :dual_failed
echo [已停止] Osmium、Apollo 和 Tailscale 已完成停止复核。
pause
exit /b 0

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

:stop_service
call :svc_state "%~1"
if "%SVC_STATE%"=="0" (
    echo [%~1] 服务不存在或无法查询，无法确认是否已停止。
    exit /b 1
)
if "%SVC_STATE%"=="1" (
    echo [%~1] 未运行，跳过停止。
    exit /b 0
)
if "%SVC_STATE%"=="2" (
    echo [%~1] 正在启动中，等待其就绪后再停止 ...
    call :wait_state "%~1" 4 20
)
if not "%SVC_STATE%"=="3" (
    echo [%~1] 正在停止 ...
    net stop "%~1" >nul 2>&1
)
rem net stop 的返回码不足以判定结果（服务可能已处于 STOP_PENDING），以实际状态为准
call :wait_state "%~1" 1 20
if errorlevel 1 (
    echo [%~1] 停止失败：20 秒内未进入停止状态（当前状态码 %SVC_STATE%）。
    exit /b 1
)
echo [%~1] 已停止。
exit /b 0

rem 清理残留进程：仅结束可执行路径位于 %1 服务安装目录（服务在 tools 子目录时取上级）内的 %2
rem 返回 0=无需清理或已清理  1=归属进程未能结束；无法确定归属时只提示、不结束任何进程
:kill_owned
set "RS_SVC=%~1"
set "RS_PROC=%~2"
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -ExecutionPolicy Bypass -Command "$ErrorActionPreference = 'Stop'; try { $svc = Get-CimInstance Win32_Service -Filter ('Name=''{0}''' -f $env:RS_SVC); if (-not $svc -or -not $svc.PathName) { Write-Host ('[{0}] 无法读取 {1} 服务的可执行路径，为避免误杀已跳过清理。' -f $env:RS_PROC, $env:RS_SVC); exit 3 }; $q = [char]34; $p = $svc.PathName.Trim(); if ($p.StartsWith($q)) { $exe = $p.Substring(1, $p.IndexOf($q, 1) - 1) } else { $exe = ($p -split ' ')[0] }; $dir = [IO.Path]::GetDirectoryName($exe); if ((Split-Path -Leaf $dir) -ieq 'tools') { $dir = Split-Path -Parent $dir }; $root = $dir.TrimEnd([char]92) + [char]92; $all = @(Get-CimInstance Win32_Process -Filter ('Name=''{0}''' -f $env:RS_PROC)); $own = @($all | Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($root, [StringComparison]::OrdinalIgnoreCase) }); $skip = $all.Count - $own.Count; if ($skip -gt 0) { Write-Host ('[{0}] 跳过 {1} 个不属于 {2} 的同名进程。' -f $env:RS_PROC, $skip, $root) }; if ($own.Count -eq 0) { exit 0 }; foreach ($x in $own) { try { Stop-Process -Id $x.ProcessId -Force -ErrorAction Stop } catch { } }; Start-Sleep -Milliseconds 800; $left = @($own | Where-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue }); if ($left.Count -gt 0) { Write-Host ('[{0}] 仍有 {1} 个残留进程未能结束。' -f $env:RS_PROC, $left.Count); exit 2 }; Write-Host ('[{0}] 已清理 {1} 个残留进程。' -f $env:RS_PROC, $own.Count); exit 0 } catch { Write-Host ('[{0}] 清理残留进程出错：{1}' -f $env:RS_PROC, $_.Exception.Message); exit 2 }"
set "KILL_RC=%errorlevel%"
if "%KILL_RC%"=="0" exit /b 0
if "%KILL_RC%"=="3" exit /b 0
exit /b 1

:report_stopped
call :svc_state "%~1"
if "%SVC_STATE%"=="1" (
    echo [%~1] 已停止
    exit /b 0
)
echo [%~1] 未停止或无法确认（状态码 %SVC_STATE%）
exit /b 1
