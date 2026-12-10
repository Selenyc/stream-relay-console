#Requires -Version 5.1
# 保留旧版卸载入口，实际操作交给便携包内同一份任务脚本。
& (Join-Path $PSScriptRoot 'install-tasks.ps1') -Uninstall
exit $LASTEXITCODE
