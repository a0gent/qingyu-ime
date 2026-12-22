<#
.SYNOPSIS
  卸载轻语。小狼毫本体、你的词频和用户词典都会保留；安装前的配置会被恢复。
.PARAMETER Purge
  连已下载的模型一起删除
.PARAMETER FilesOnly
  不动自启项和小狼毫（测试用）
#>
[CmdletBinding()]
param([switch]$Purge, [switch]$FilesOnly)

$ErrorActionPreference = 'Stop'
try { [Console]::OutputEncoding = [Text.Encoding]::UTF8 } catch { }
$qingyu = if ($env:QINGYU_HOME) { $env:QINGYU_HOME } else { Join-Path $env:LOCALAPPDATA 'Qingyu' }
$qingyu = $qingyu.TrimEnd('\')
if ($qingyu.Length -lt 4) { throw 'QINGYU_HOME 不合法' }
$daemon = Join-Path $qingyu 'bin\qingyu-daemon.exe'

if (-not $FilesOnly) {
    Remove-ItemProperty -LiteralPath 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'QingyuDaemon' -ErrorAction SilentlyContinue
}
Get-Process -Name 'qingyu-daemon', 'llama-server', 'sherpa-onnx-offline' -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -and $_.Path.StartsWith($qingyu + '\', [StringComparison]::OrdinalIgnoreCase) } |
    ForEach-Object { Stop-Process -Id $_.Id -Force; $_.WaitForExit(5000) | Out-Null }

$custom = (Get-ItemProperty -LiteralPath 'HKCU:\Software\Rime\Weasel' -ErrorAction SilentlyContinue).RimeUserDir
$rimeUser = if ($env:RIME_USER_DIR) { $env:RIME_USER_DIR } elseif ($custom) { $custom } else { Join-Path $env:APPDATA 'Rime' }
if (Test-Path -LiteralPath $daemon) {
    & $daemon undeploy --user-dir $rimeUser | Out-Host
    if ($LASTEXITCODE -ne 0) { throw '清理 Rime 配置失败' }
} elseif (Test-Path -LiteralPath (Join-Path $rimeUser 'qingyu-manifest.json')) {
    throw "找不到 $daemon，无法清理 $rimeUser；请先重新运行安装脚本再卸载"
}

$remove = @('bin', 'llama', 'ipc', 'run', 'logs', 'config.json', 'asr\sherpa-onnx-offline.exe')
if ($Purge) { $remove += 'models', 'asr' }
foreach ($name in $remove) {
    $path = Join-Path $qingyu $name
    if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -Recurse -Force }
}
$asr = Join-Path $qingyu 'asr'
if ((Test-Path -LiteralPath $asr) -and -not (Get-ChildItem -LiteralPath $asr -Force)) { Remove-Item -LiteralPath $asr }
if ((Test-Path -LiteralPath $qingyu) -and -not (Get-ChildItem -LiteralPath $qingyu -Force)) {
    Remove-Item -LiteralPath $qingyu
} elseif (-not $Purge) {
    Write-Host "模型保留在 $qingyu（加 -Purge 可一并删除）"
}

if (-not $FilesOnly) {
    foreach ($key in 'HKLM:\SOFTWARE\WOW6432Node\Rime\Weasel', 'HKLM:\SOFTWARE\Rime\Weasel') {
        $root = (Get-ItemProperty -LiteralPath $key -ErrorAction SilentlyContinue).WeaselRoot
        if ($root -and (Test-Path -LiteralPath (Join-Path $root 'WeaselDeployer.exe'))) {
            # 不用 -Wait：它会连带等待常驻的 WeaselServer
            (Start-Process -FilePath (Join-Path $root 'WeaselDeployer.exe') -ArgumentList '/deploy' -PassThru).WaitForExit()
            break
        }
    }
}
Write-Host '轻语已卸载。小狼毫仍可正常使用。'
