#Requires -Version 5.1
<#
.SYNOPSIS
    远程串流控制台 · 一次性注册 4 个免 UAC 白名单计划任务（需要管理员，非管理员时自动 UAC 提权）。

.DESCRIPTION
    注册以下任务（RunLevel = Highest，无任何触发器，仅供控制台按需 schtasks /Run 手动触发）：
      RemoteStream-StartOsmium      → remote-action.ps1 -Action start-osmium
      RemoteStream-StartApollo      → remote-action.ps1 -Action start-apollo
      RemoteStream-Stop             → remote-action.ps1 -Action stop
      RemoteStream-RestartTailscale → remote-action.ps1 -Action restart-tailscale
    同时清理旧版遗留的 RemoteStream-Start（若存在）。
    注册与触发前校验程序文件、父目录及任务定义。使用 -Uninstall 可删除旧任务。
    本脚本不会修改任何服务的启动类型，也不会创建开机/登录触发器。
#>
[CmdletBinding(DefaultParameterSetName = 'Install')]
param(
    [Parameter(ParameterSetName = 'Check', Mandatory = $true)]
    [ValidateSet('all', 'start-osmium', 'start-apollo', 'stop', 'restart-tailscale')]
    [string]$CheckAction,

    [Parameter(ParameterSetName = 'Run', Mandatory = $true)]
    [ValidateSet('start-osmium', 'start-apollo', 'stop', 'restart-tailscale')]
    [string]$RunAction,

    [Parameter(ParameterSetName = 'Uninstall', Mandatory = $true)]
    [switch]$Uninstall
)

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

$ScriptDir = $PSScriptRoot
$ActionScript = Join-Path $ScriptDir 'remote-action.ps1'
$PowerShellExe = Join-Path ([Environment]::SystemDirectory) 'WindowsPowerShell\v1.0\powershell.exe'
$env:PSModulePath = Join-Path $PSHOME 'Modules'
$Identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$TaskArguments = '-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File "{0}" -Action {1}'

$LegacyTaskNames = @('RemoteStream-Start')

$Tasks = @(
    @{ Name = 'RemoteStream-StartOsmium';      Action = 'start-osmium';      Description = '远程串流控制台：停止 Apollo 后启动 Tailscale 与 OsmiumSvc（幂等，不改启动类型）' },
    @{ Name = 'RemoteStream-StartApollo';      Action = 'start-apollo';      Description = '远程串流控制台：停止 Osmium 后启动 Tailscale 与 ApolloService（幂等，不改启动类型）' },
    @{ Name = 'RemoteStream-Stop';             Action = 'stop';              Description = '远程串流控制台：停止 Apollo / Osmium / Tailscale 并按安装目录清理残留进程（幂等，不改启动类型）' },
    @{ Name = 'RemoteStream-RestartTailscale'; Action = 'restart-tailscale'; Description = '远程串流控制台：重启 Tailscale 服务以清理过期 disco key 缓存（不影响 Osmium / Apollo）' }
)

function Test-IsAdmin {
    $principal = New-Object Security.Principal.WindowsPrincipal($Identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Assert-ProtectedTaskFiles {
    $programFiles = [Environment]::GetFolderPath([Environment+SpecialFolder]::ProgramFiles).TrimEnd('\') + '\'
    if (-not $ScriptDir.StartsWith($programFiles, [StringComparison]::OrdinalIgnoreCase) -or
        ([IO.DriveInfo]::new([IO.Path]::GetPathRoot($programFiles))).DriveType -ne [IO.DriveType]::Fixed) {
        throw '便携目录禁止注册或触发最高权限任务。请使用单次 UAC，或由管理员将完整目录部署到受保护的 Program Files 子目录。'
    }

    $trustedOwners = @(
        'S-1-5-18',         # SYSTEM
        'S-1-5-32-544',     # BUILTIN\Administrators
        'S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464' # TrustedInstaller
    )
    $paths = @($PSCommandPath, $ActionScript)
    for ($dir = [IO.DirectoryInfo]::new($ScriptDir); $null -ne $dir; $dir = $dir.Parent) {
        $paths += $dir.FullName
    }
    foreach ($path in $paths) {
        $item = Get-Item -LiteralPath $path -Force
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "任务路径包含重解析点：$path"
        }
        if (($path -in @($PSCommandPath, $ActionScript)) -and $item.PSIsContainer) {
            throw "任务脚本不是文件：$path"
        }
        $acl = Get-Acl -LiteralPath $path
        if (-not $acl.AreAccessRulesCanonical -or
            $acl.GetOwner([Security.Principal.SecurityIdentifier]).Value -notin $trustedOwners) {
            throw "任务路径的所有者或 ACL 不受信任：$path"
        }
        # 卷根可以允许创建其他目录。任何路径都禁止非管理员删除、
        # 替换、改属性、变更 ACL 或接管所有权，程序目录还禁止新增内容。
        $unsafeRights = 0x500D0150
        if ($path.StartsWith($programFiles, [StringComparison]::OrdinalIgnoreCase)) {
            $unsafeRights = $unsafeRights -bor 0x6
        }
        foreach ($rule in $acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier])) {
            if ($rule.AccessControlType -eq 'Allow' -and
                -not ($rule.PropagationFlags -band [Security.AccessControl.PropagationFlags]::InheritOnly) -and
                $rule.IdentityReference.Value -notin $trustedOwners -and
                ([int]$rule.FileSystemRights -band $unsafeRights)) {
                throw "任务路径可被非管理员修改：$path"
            }
        }
    }
}

function Get-VerifiedTask {
    param([hashtable]$Spec)
    $task = Get-ScheduledTask -TaskName $Spec.Name -TaskPath '\'
    $actions = @($task.Actions)
    $principalSid = $task.Principal.UserId
    if ($principalSid -notmatch '^S-1-') {
        $account = [Security.Principal.NTAccount]::new($principalSid)
        $principalSid = $account.Translate([Security.Principal.SecurityIdentifier]).Value
    }
    if ($actions.Count -ne 1 -or $actions[0].Execute -ine $PowerShellExe -or
        $actions[0].Arguments -cne ($TaskArguments -f $ActionScript, $Spec.Action) -or
        $actions[0].WorkingDirectory -ine $ScriptDir -or
        $principalSid -ne $Identity.User.Value -or
        $task.Principal.LogonType -ne 'Interactive' -or $task.Principal.RunLevel -ne 'Highest' -or
        @($task.Triggers | Where-Object { $_ }).Count -ne 0 -or $task.State -eq 'Disabled') {
        throw "计划任务定义不符合本版本要求，请卸载后重新注册：$($Spec.Name)"
    }
    return $task
}

try {
    if (-not $Uninstall) {
        Assert-ProtectedTaskFiles
    }
    if ($CheckAction -or $RunAction) {
        foreach ($spec in $Tasks) {
            if ($CheckAction -eq 'all' -or $spec.Action -in @($CheckAction, $RunAction)) {
                $task = Get-VerifiedTask $spec
                if ($RunAction) { Start-ScheduledTask -InputObject $task }
            }
        }
        exit 0
    }
} catch {
    Write-Host ('[错误] {0}' -f $_.Exception.Message)
    exit 1
}

# ---------------------------------------------------------------- 自动提权
if (-not (Test-IsAdmin)) {
    Write-Host '需要管理员权限，正在请求 UAC 提权（仅此 1 次）...'
    $argList = @('-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden', '-File', ('"{0}"' -f $PSCommandPath))
    if ($Uninstall) { $argList += '-Uninstall' }
    try {
        $proc = Start-Process -FilePath $PowerShellExe -Verb RunAs -ArgumentList $argList -WindowStyle Hidden -Wait -PassThru
        exit $proc.ExitCode
    } catch {
        Write-Host ('UAC 提权被取消或失败：{0}' -f $_.Exception.Message)
        exit 1223
    }
}

# ---------------------------------------------------------------- 注册任务
try {
    if ($Uninstall) {
        foreach ($name in @($Tasks.Name) + $LegacyTaskNames) {
            if (Get-ScheduledTask -TaskName $name -TaskPath '\' -ErrorAction SilentlyContinue) {
                Unregister-ScheduledTask -TaskName $name -TaskPath '\' -Confirm:$false
            }
        }
        Write-Host '已卸载计划任务。'
        exit 0
    }
    $userId = $Identity.Name
    $principal = New-ScheduledTaskPrincipal -UserId $userId -LogonType Interactive -RunLevel Highest
    $settings = New-ScheduledTaskSettingsSet `
        -AllowStartIfOnBatteries `
        -DontStopIfGoingOnBatteries `
        -ExecutionTimeLimit (New-TimeSpan -Minutes 2) `
        -MultipleInstances IgnoreNew `
        -Compatibility Win8

    foreach ($t in $Tasks) {
        $arguments = $TaskArguments -f $ActionScript, $t.Action
        $action = New-ScheduledTaskAction -Execute $PowerShellExe -Argument $arguments -WorkingDirectory $ScriptDir
        # 不传 -Trigger：无定时/开机/登录触发器，只能被手动 /Run
        Register-ScheduledTask -TaskName $t.Name -TaskPath '\' -Action $action -Principal $principal `
            -Settings $settings -Description $t.Description -Force | Out-Null
        Write-Host ('[OK] 已注册计划任务 {0}（用户 {1}，RunLevel Highest，无触发器）' -f $t.Name, $userId)
    }

    # 清理旧版遗留任务（RemoteStream-Start 已拆分为 StartOsmium / StartApollo）
    foreach ($legacy in $LegacyTaskNames) {
        if (Get-ScheduledTask -TaskName $legacy -TaskPath '\' -ErrorAction SilentlyContinue) {
            Unregister-ScheduledTask -TaskName $legacy -TaskPath '\' -Confirm:$false
            Write-Host ('[OK] 已删除旧版遗留计划任务 {0}' -f $legacy)
        }
    }

    foreach ($t in $Tasks) { Get-VerifiedTask $t | Out-Null }

    Write-Host '全部 4 个免 UAC 计划任务注册完成。'
    exit 0
} catch {
    Write-Host ('[错误] {0}' -f $_.Exception.Message)
    exit 1
}
