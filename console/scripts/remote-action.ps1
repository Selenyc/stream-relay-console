#Requires -Version 5.1
<#
.SYNOPSIS
    远程串流控制台 · 管理员白名单动作入口（由计划任务 RemoteStream-* 或一次性 UAC 提权调用）。

.DESCRIPTION
    Osmium + Apollo 双引擎互斥启停。只接受固定白名单动作，全部严格幂等，
    且绝不修改任何服务的启动类型（ApolloService / OsmiumSvc / Tailscale 保持 Manual，不调用 Set-Service）：

      start-osmium      : 停 ApolloService + 清理归属 sunshine.exe
                          → 校验 OsmiumSvc 已安装、HKLM\SOFTWARE\Osmium\ServiceAutoStart = 1、ServiceProfile 凭据存在
                          → 启动 Tailscale → 清理归属安装目录的桌面用户态 Osmium.exe → 启动 OsmiumSvc
      start-apollo      : 停 OsmiumSvc（运行中则额外等待 3.5 秒让 --service-host 退出）+ 清理归属 Osmium.exe
                          → 启动 Tailscale → 启动 ApolloService
      start             : start-apollo 的兼容别名（回执中记录为 start-apollo）
      stop              : 停 ApolloService + 清理归属 sunshine.exe → 停 OsmiumSvc + 等待 3.5 秒 + 清理归属 Osmium.exe
                          → 清理归属 tailscale-ipn.exe → 停 Tailscale
      restart-tailscale : 清理归属 tailscale-ipn.exe → 停 Tailscale → 等待 1.5 秒 → 启动 Tailscale
                          （清理过期 disco key 缓存，不触碰正在运行的 Osmium / Apollo）

    进程清理一律按服务 Win32_Service.PathName 解析出的安装目录精确过滤 ExecutablePath，绝不误杀无关同名进程。
    服务名为脚本内常量，绝不从用户可写的 config.json 读取服务名或命令。
    每次开始与结束都会把状态原子写入 %LOCALAPPDATA%\stream-relay-console\last-action.json，并更新 %LOCALAPPDATA%\stream-relay-console\action.log（UTF-8 无 BOM）。

.PARAMETER Action
    start-osmium | start-apollo | start | stop | restart-tailscale

.PARAMETER RequestId
    控制台生成的请求 ID（仅允许字母、数字与连字符，最长 64）；为空时脚本自动生成。
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('start-osmium', 'start-apollo', 'start', 'stop', 'restart-tailscale')]
    [string]$Action,

    [string]$RequestId = ''
)

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

# 'start' 为旧版兼容别名，统一按 start-apollo 执行并记录回执
if ($Action -eq 'start') { $Action = 'start-apollo' }

# ---------------------------------------------------------------- 常量与路径
$ApolloServiceName    = 'ApolloService'
$OsmiumServiceName    = 'OsmiumSvc'
$TailscaleServiceName = 'Tailscale'
$AllServiceNames      = @($ApolloServiceName, $OsmiumServiceName, $TailscaleServiceName)
$ServiceTimeout       = [TimeSpan]::FromSeconds(12)

$OsmiumRegistryKey        = 'HKLM:\SOFTWARE\Osmium'
$OsmiumDefaultDataDir     = 'C:\ProgramData\Osmium\ServiceProfile'
$OsmiumIdentityFile       = 'osmium_identity.svc.dat'
$OsmiumSessionFile        = 'osmium_account_session.svc.dat'
$OsmiumHostExitWaitMs     = 3500
$OsmiumTakeoverWaitMs     = 1500

$env:PSModulePath = Join-Path $PSHOME 'Modules'
$LocalAppData = [Environment]::GetFolderPath([Environment+SpecialFolder]::LocalApplicationData)
if (-not $LocalAppData) { throw '无法定位当前用户的 LocalAppData。' }
$LogDir      = Join-Path $LocalAppData 'stream-relay-console'
$StatusFile  = Join-Path $LogDir 'last-action.json'
$ActionLog   = Join-Path $LogDir 'action.log'
$Utf8NoBom   = New-Object System.Text.UTF8Encoding($false)

function Assert-LogPath {
    param([string]$Path, [switch]$Directory)
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
    if ($item -and (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        ($item.PSIsContainer -ne [bool]$Directory))) {
        throw "日志路径类型不安全：$Path"
    }
}

for ($dir = [IO.DirectoryInfo]::new($LogDir); $null -ne $dir; $dir = $dir.Parent) {
    Assert-LogPath -Path $dir.FullName -Directory
}
[IO.Directory]::CreateDirectory($LogDir) | Out-Null

if ($RequestId -notmatch '^[A-Za-z0-9\-]{1,64}$') {
    $RequestId = 'ps-' + [Guid]::NewGuid().ToString('N').Substring(0, 16)
}

$script:Messages = New-Object System.Collections.Generic.List[string]
$script:ActionLines = [Text.StringBuilder]::new()
$StartedAt = [DateTimeOffset]::Now

# ---------------------------------------------------------------- 日志与回执
function Write-AtomicText {
    param([string]$Path, [string]$Text)
    Assert-LogPath -Path $LogDir -Directory
    Assert-LogPath -Path $Path
    $tmp = Join-Path $LogDir ([Guid]::NewGuid().ToString('N') + '.tmp')
    $file = [IO.File]::Open($tmp, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try {
        try {
            $bytes = $Utf8NoBom.GetBytes($Text)
            $file.Write($bytes, 0, $bytes.Length)
        } finally {
            $file.Dispose()
        }
        if ([IO.File]::Exists($Path)) {
            [IO.File]::Replace($tmp, $Path, [NullString]::Value)
        } else {
            [IO.File]::Move($tmp, $Path)
        }
    } finally {
        [IO.File]::Delete($tmp)
    }
}

function Write-ActionLog {
    param([string]$Text)
    # 未持有互斥锁时不改动另一个动作的日志。
    if (-not $hasLock) { return }
    $line = '{0} [{1}] [{2}] {3}{4}' -f (Get-Date).ToString('yyyy-MM-dd HH:mm:ss.fff'), $RequestId, $Action, $Text, "`r`n"
    try {
        Assert-LogPath -Path $LogDir -Directory
        if ($script:ActionLines.Length -eq 0) {
            Assert-LogPath -Path $ActionLog
            if ([IO.File]::Exists($ActionLog)) {
                $previous = $ActionLog + '.1'
                Assert-LogPath -Path $previous
                [IO.File]::Delete($previous)
                [IO.File]::Move($ActionLog, $previous)
            }
        }
        $null = $script:ActionLines.Append($line)
        Write-AtomicText -Path $ActionLog -Text $script:ActionLines.ToString()
    } catch { }
}

function Add-Message {
    param([string]$Text)
    $script:Messages.Add($Text) | Out-Null
    Write-ActionLog $Text
}

function Get-ServiceOrNull {
    param([string]$Name)
    try {
        return (Get-Service -Name $Name -ErrorAction Stop)
    } catch {
        if ($_.FullyQualifiedErrorId -like 'NoServiceFoundForGivenName,*') { return $null }
        throw
    }
}

function Get-ServiceSnapshot {
    $snap = [ordered]@{}
    foreach ($name in $AllServiceNames) {
        $svc = Get-ServiceOrNull -Name $name
        if ($svc) {
            $snap[$name] = [ordered]@{
                status    = $svc.Status.ToString()
                startType = $svc.StartType.ToString()
            }
        } else {
            $snap[$name] = [ordered]@{ status = 'NotFound'; startType = 'Unknown' }
        }
    }
    return $snap
}

function Write-StatusFile {
    param(
        [string]$Status,
        [int]$ExitCode,
        [string]$Message,
        [string]$FinishedAt
    )
    $payload = [ordered]@{
        requestId   = $RequestId
        action      = $Action
        status      = $Status
        exitCode    = $ExitCode
        message     = $Message
        startedAt   = $StartedAt.ToString('o')
        startedAtMs = $StartedAt.ToUnixTimeMilliseconds()
        finishedAt  = $FinishedAt
        services    = (Get-ServiceSnapshot)
        pid         = $PID
    }
    $json = ($payload | ConvertTo-Json -Depth 5) -replace "(?<!`r)`n", "`r`n"
    Write-AtomicText -Path $StatusFile -Text $json
}

# ---------------------------------------------------------------- 服务启停
function Start-ServiceIfNeeded {
    param([string]$Name)
    $svc = Get-ServiceOrNull -Name $Name
    if (-not $svc) {
        throw ('服务 {0} 不存在（未安装），无法启动。' -f $Name)
    }
    if ($svc.Status -eq 'Running') {
        Add-Message ('[{0}] 已在运行，跳过启动。' -f $Name)
        return
    }
    if ($svc.Status -eq 'StartPending') {
        Add-Message ('[{0}] 正在启动中，等待就绪 ...' -f $Name)
    } else {
        if ($svc.Status -eq 'StopPending') {
            $svc.WaitForStatus('Stopped', $ServiceTimeout)
            $svc.Refresh()
        }
        Add-Message ('[{0}] 正在启动 ...' -f $Name)
        # 仅启动服务实例；不调用 Set-Service，启动类型保持原样（Manual）
        $svc.Start()
    }
    $svc.WaitForStatus('Running', $ServiceTimeout)
    Add-Message ('[{0}] 已启动。' -f $Name)
}

# 返回 $true 表示服务此前处于运行 / 启动 / 停止中状态并已被停止；服务不存在时记录跳过，不中断后续步骤
function Stop-ServiceIfNeeded {
    param([string]$Name)
    $svc = Get-ServiceOrNull -Name $Name
    if (-not $svc) {
        Add-Message ('[{0}] 服务不存在（未安装），跳过停止。' -f $Name)
        return $false
    }
    if ($svc.Status -eq 'Stopped') {
        Add-Message ('[{0}] 未运行，跳过停止。' -f $Name)
        return $false
    }
    if ($svc.Status -eq 'StartPending') {
        $svc.WaitForStatus('Running', $ServiceTimeout)
        $svc.Refresh()
    }
    if ($svc.Status -ne 'StopPending') {
        Add-Message ('[{0}] 正在停止 ...' -f $Name)
        $svc.Stop()
    }
    $svc.WaitForStatus('Stopped', $ServiceTimeout)
    Add-Message ('[{0}] 已停止。' -f $Name)
    return $true
}

function Assert-ManualStartType {
    foreach ($name in $AllServiceNames) {
        $svc = Get-ServiceOrNull -Name $name
        if (-not $svc) { continue }
        if ($svc.StartType.ToString() -ne 'Manual') {
            # 只告警，不修改：本脚本承诺绝不改变启动类型
            Add-Message ('[警告] {0} 当前启动类型为 {1}（预期 Manual），脚本未做任何修改。' -f $name, $svc.StartType)
        }
    }
}

# ---------------------------------------------------------------- 按安装目录精确清理进程
# 从 Win32_Service.PathName 中取出可执行文件路径：兼容带引号、带参数与路径含空格的写法
function Get-ExecutableFromCommandLine {
    param([string]$CommandLine)
    if ([string]::IsNullOrWhiteSpace($CommandLine)) { return $null }
    $text = $CommandLine.Trim()
    if ($text.StartsWith('"')) {
        $end = $text.IndexOf('"', 1)
        if ($end -gt 1) { return $text.Substring(1, $end - 1) }
        return $null
    }
    $idx = $text.IndexOf('.exe', [StringComparison]::OrdinalIgnoreCase)
    if ($idx -gt 0) { return $text.Substring(0, $idx + 4) }
    return ($text -split '\s+')[0]
}

# 解析服务安装根目录；Apollo 的服务可执行位于 tools 子目录，取其上级目录
function Get-ServiceInstallRoot {
    param([string]$Name)
    try {
        $svc = Get-CimInstance -ClassName Win32_Service -Filter ("Name='{0}'" -f $Name) -ErrorAction Stop
    } catch {
        return $null
    }
    if (-not $svc -or [string]::IsNullOrWhiteSpace($svc.PathName)) { return $null }
    $exe = Get-ExecutableFromCommandLine -CommandLine $svc.PathName
    if (-not $exe) { return $null }
    try {
        $dir = [System.IO.Path]::GetDirectoryName([System.IO.Path]::GetFullPath($exe))
    } catch {
        return $null
    }
    if ([string]::IsNullOrWhiteSpace($dir)) { return $null }
    if ((Split-Path -Leaf $dir) -ieq 'tools') {
        $dir = Split-Path -Parent $dir
    }
    return $dir.TrimEnd('\')
}

# 列出 ExecutablePath 位于安装根目录之下的指定进程（管理员权限可读取 SYSTEM 进程路径）
function Get-OwnedProcess {
    param(
        [string]$ImageName,
        [string]$Root
    )
    if ([string]::IsNullOrWhiteSpace($Root)) { return @() }
    $prefix = $Root.TrimEnd('\') + '\'
    try {
        $procs = @(Get-CimInstance -ClassName Win32_Process -Filter ("Name='{0}'" -f $ImageName) -ErrorAction Stop)
    } catch {
        return @()
    }
    $owned = @()
    foreach ($p in $procs) {
        $path = $p.ExecutablePath
        if ([string]::IsNullOrWhiteSpace($path)) { continue }
        if ($path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) { $owned += $p }
    }
    return $owned
}

function Stop-ProcessList {
    param(
        [object[]]$Processes,
        [string]$Label
    )
    $killed = 0
    foreach ($p in @($Processes)) {
        if (-not $p) { continue }
        try {
            Stop-Process -Id ([int]$p.ProcessId) -Force -ErrorAction Stop
            $killed++
        } catch { }
    }
    if ($killed -gt 0) {
        Add-Message ('[{0}] 已清理 {1} 个归属进程。' -f $Label, $killed)
    }
    return $killed
}

# 按服务安装目录清理指定映像名的归属进程；无法解析安装目录时只记录，绝不按名字盲杀
function Stop-OwnedProcessOfService {
    param(
        [string]$ImageName,
        [string]$ServiceName
    )
    $root = Get-ServiceInstallRoot -Name $ServiceName
    if (-not $root) {
        Add-Message ('[{0}] 无法解析 {1} 的安装目录，跳过进程清理（避免误杀无关进程）。' -f $ImageName, $ServiceName)
        return 0
    }
    $owned = @(Get-OwnedProcess -ImageName $ImageName -Root $root)
    if ($owned.Count -eq 0) { return 0 }
    return (Stop-ProcessList -Processes $owned -Label $ImageName)
}

# 桌面用户态 Osmium.exe：命令行不含 --service / --service-host / --input-agent
function Test-OsmiumDesktopProcess {
    param($Process)
    $cmd = [string]$Process.CommandLine
    if ([string]::IsNullOrWhiteSpace($cmd)) { return $false }
    return -not ($cmd -match '--service\b' -or $cmd -match '--service-host\b' -or $cmd -match '--input-agent\b')
}

# ---------------------------------------------------------------- Osmium 无界面服务前置校验
function Assert-OsmiumServiceReady {
    if (-not (Get-ServiceOrNull -Name $OsmiumServiceName)) {
        throw ('未检测到 Osmium 系统服务 {0}：请先在 Osmium 设置中安装并开启「无界面服务模式」后再启动。' -f $OsmiumServiceName)
    }
    $autoStart = $null
    $dataDir = $OsmiumDefaultDataDir
    try {
        $props = Get-ItemProperty -LiteralPath $OsmiumRegistryKey -ErrorAction Stop
        if ($props.PSObject.Properties.Name -contains 'ServiceAutoStart') { $autoStart = $props.ServiceAutoStart }
        if (($props.PSObject.Properties.Name -contains 'ServiceDataDir') -and -not [string]::IsNullOrWhiteSpace([string]$props.ServiceDataDir)) {
            $dataDir = [string]$props.ServiceDataDir
        }
    } catch { }
    if ($null -eq $autoStart -or [int]$autoStart -ne 1) {
        throw '注册表 HKLM\SOFTWARE\Osmium\ServiceAutoStart 不为 1：Osmium 无界面服务未启用，启动后不会上线。请在 Osmium 设置中开启「服务模式自动启动」后重试。'
    }
    $identity = Join-Path $dataDir $OsmiumIdentityFile
    if (-not (Test-Path -LiteralPath $identity -PathType Leaf)) {
        throw ('服务模式设备身份文件缺失：{0}。请先打开 Osmium 桌面端登录并在设置中重新开启服务模式，再关闭桌面端后重试。' -f $identity)
    }
    $session = Join-Path $dataDir $OsmiumSessionFile
    if (-not (Test-Path -LiteralPath $session -PathType Leaf)) {
        Add-Message ('[警告] 服务模式账号会话文件缺失：{0}，Osmium 可能以未登录身份上线。' -f $session)
    }
    Add-Message ('[{0}] 无界面服务前置条件已满足（ServiceAutoStart=1，ServiceProfile 就绪）。' -f $OsmiumServiceName)
}

# ---------------------------------------------------------------- 组合步骤
function Stop-ApolloEngine {
    Stop-ServiceIfNeeded -Name $ApolloServiceName | Out-Null
    Stop-OwnedProcessOfService -ImageName 'sunshine.exe' -ServiceName $ApolloServiceName | Out-Null
}

function Stop-OsmiumEngine {
    $wasActive = Stop-ServiceIfNeeded -Name $OsmiumServiceName
    if ($wasActive) {
        Add-Message ('等待 {0:N1} 秒让 Osmium --service-host 自行退出 ...' -f ($OsmiumHostExitWaitMs / 1000))
        Start-Sleep -Milliseconds $OsmiumHostExitWaitMs
    }
    Stop-OwnedProcessOfService -ImageName 'Osmium.exe' -ServiceName $OsmiumServiceName | Out-Null
}

function Start-OsmiumEngine {
    $svc = Get-ServiceOrNull -Name $OsmiumServiceName
    $root = Get-ServiceInstallRoot -Name $OsmiumServiceName
    $serviceRunning = $svc -and ($svc.Status -eq 'Running')
    $desktopCleaned = 0
    if ($root) {
        $owned = @(Get-OwnedProcess -ImageName 'Osmium.exe' -Root $root)
        if ($serviceRunning) {
            # 服务已运行：只清理桌面用户态界面进程，让 --service-host 接管
            $desktop = @($owned | Where-Object { Test-OsmiumDesktopProcess $_ })
            if ($desktop.Count -gt 0) {
                $desktopCleaned = Stop-ProcessList -Processes $desktop -Label 'Osmium.exe（桌面界面）'
            }
        } elseif ($owned.Count -gt 0) {
            # 服务未运行：安装目录下的 Osmium.exe 均为桌面进程或残留，全部清理后再启动服务
            $desktopCleaned = Stop-ProcessList -Processes $owned -Label 'Osmium.exe（桌面 / 残留）'
        }
    } else {
        Add-Message ('[Osmium.exe] 无法解析 {0} 的安装目录，跳过桌面进程清理。' -f $OsmiumServiceName)
    }

    Start-ServiceIfNeeded -Name $OsmiumServiceName
    if ($serviceRunning -and $desktopCleaned -gt 0) {
        Add-Message ('等待 {0:N1} 秒让 Osmium --service-host 接管 ...' -f ($OsmiumTakeoverWaitMs / 1000))
        Start-Sleep -Milliseconds $OsmiumTakeoverWaitMs
    }
}

# ---------------------------------------------------------------- 主流程
$mutex = $null
$hasLock = $false
$exitCode = 0
$status = 'ok'

try {
    $mutex = New-Object System.Threading.Mutex($false, 'Global\RemoteStreamConsoleAction')
    try {
        $hasLock = $mutex.WaitOne([TimeSpan]::FromSeconds(20))
    } catch [System.Threading.AbandonedMutexException] {
        $hasLock = $true
    }
    if (-not $hasLock) {
        throw '另一个远程动作仍在执行，请稍后重试。'
    }

    Write-StatusFile -Status 'running' -ExitCode -1 -Message '正在执行 ...' -FinishedAt ''
    Write-ActionLog ('开始执行（PID {0}）' -f $PID)

    switch ($Action) {
        'start-osmium' {
            Assert-OsmiumServiceReady
            Start-ServiceIfNeeded -Name $TailscaleServiceName
            Stop-ApolloEngine
            Start-OsmiumEngine
        }
        'start-apollo' {
            if (-not (Get-ServiceOrNull -Name $ApolloServiceName)) { throw "未安装 $ApolloServiceName，无法启动 Apollo。" }
            Start-ServiceIfNeeded -Name $TailscaleServiceName
            Stop-OsmiumEngine
            Start-ServiceIfNeeded -Name $ApolloServiceName
        }
        'stop' {
            Stop-ApolloEngine
            Stop-OsmiumEngine
            Stop-OwnedProcessOfService -ImageName 'tailscale-ipn.exe' -ServiceName $TailscaleServiceName | Out-Null
            Stop-ServiceIfNeeded -Name $TailscaleServiceName | Out-Null
        }
        'restart-tailscale' {
            Stop-OwnedProcessOfService -ImageName 'tailscale-ipn.exe' -ServiceName $TailscaleServiceName | Out-Null
            Stop-ServiceIfNeeded -Name $TailscaleServiceName | Out-Null
            Add-Message '等待 1.5 秒以释放旧 disco key 会话缓存 ...'
            Start-Sleep -Milliseconds 1500
            Start-ServiceIfNeeded -Name $TailscaleServiceName
        }
    }

    Assert-ManualStartType
    Add-Message '完成。'
} catch {
    $status = 'error'
    $exitCode = 1
    $err = $_.Exception.Message
    if ($_.Exception.InnerException) { $err = '{0}（{1}）' -f $err, $_.Exception.InnerException.Message }
    Add-Message ('[错误] {0}' -f $err)
} finally {
    try {
        # 未拿到互斥锁时回执属于另一个活跃动作，绝不覆盖
        if ($hasLock) { Write-StatusFile -Status $status -ExitCode $exitCode -Message ($script:Messages -join "`n") -FinishedAt ((Get-Date).ToString('o')) }
    } catch {
        Write-ActionLog ('写入 last-action.json 失败：{0}' -f $_.Exception.Message)
    }
    Write-ActionLog ('结束：status={0} exitCode={1}' -f $status, $exitCode)
    if ($hasLock -and $mutex) { try { $mutex.ReleaseMutex() } catch { } }
    if ($mutex) { $mutex.Dispose() }
}

exit $exitCode
