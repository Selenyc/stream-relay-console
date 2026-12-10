#Requires -Version 5.1
<#
.SYNOPSIS
    远程串流控制台 · 一键构建脚本：前端构建（tsc + vite）→ Tauri release 构建（--no-bundle）→ 打包便携 ZIP。

.DESCRIPTION
    产物：仓库根目录下的 dist\release\ 便携 ZIP 与 SHA256SUMS.txt
    不生成 NSIS / WiX 安装包（tauri.conf.json 中 bundle.active = false，且构建时传 --no-bundle），无需下载额外安装器。

.PARAMETER SkipFrontend
    跳过前端构建（仅在确认 console\dist 为最新时使用）。
#>
[CmdletBinding()]
param(
    [switch]$SkipFrontend
)

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

$Root       = $PSScriptRoot
$TauriDir   = Join-Path $Root 'src-tauri'
$Packer     = Join-Path (Split-Path -Parent $Root) 'scripts\pack-release.mjs'

function Write-Step {
    param([string]$Text)
    Write-Host ''
    Write-Host ('==> {0}' -f $Text) -ForegroundColor Cyan
}

function Invoke-Native {
    param([string]$File, [string[]]$Arguments)
    & $File @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw ('命令失败（退出码 {0}）：{1} {2}' -f $LASTEXITCODE, $File, ($Arguments -join ' '))
    }
}

$sw = [Diagnostics.Stopwatch]::StartNew()
Push-Location $Root
try {
    Write-Step '检查构建环境'
    foreach ($tool in @('node.exe', 'npm.cmd', 'cargo.exe')) {
        $cmd = Get-Command $tool -ErrorAction SilentlyContinue
        if (-not $cmd) { throw ('未找到 {0}，请确认已安装并加入 PATH' -f $tool) }
        Write-Host ('  {0,-10} {1}' -f $tool, $cmd.Source)
    }
    Write-Host ('  node {0} / cargo {1}' -f (& node.exe --version), ((& cargo.exe --version) -replace '^cargo ', ''))

    if (-not (Test-Path -LiteralPath (Join-Path $Root 'node_modules'))) {
        Write-Step '安装前端依赖（npm ci）'
        Invoke-Native 'npm.cmd' @('ci', '--no-audit', '--no-fund')
    }

    if (-not $SkipFrontend) {
        Write-Step '前端构建：TypeScript 类型检查 + Vite 打包（npm run build）'
        Invoke-Native 'npm.cmd' @('run', 'build')
    }
    if (-not (Test-Path -LiteralPath (Join-Path $Root 'dist\index.html'))) {
        throw '前端产物 console\dist\index.html 不存在'
    }

    Write-Step 'Rust release 构建（路径重映射，避免 EXE 残留本机用户目录）'
    Push-Location $TauriDir
    try {
        $flags = @(
            "--remap-path-prefix=$Root=/src",
            "--remap-path-prefix=$env:USERPROFILE=/home/build"
        )
        if ($env:CARGO_HOME) { $flags += "--remap-path-prefix=$env:CARGO_HOME=/cargo" }
        $env:RUSTFLAGS = ($flags -join ' ')
        Invoke-Native 'cargo.exe' @('build', '--release', '--locked', '--features', 'custom-protocol')
    } finally {
        Pop-Location
    }

    Write-Step '打包便携 ZIP 并生成 SHA256SUMS.txt'
    Invoke-Native 'node.exe' @($Packer)
    Write-Host ('总耗时：{0:N1} 秒' -f $sw.Elapsed.TotalSeconds)
    exit 0
} catch {
    Write-Host ''
    Write-Host ('[构建失败] {0}' -f $_.Exception.Message) -ForegroundColor Red
    exit 1
} finally {
    Pop-Location
}
