<#
.SYNOPSIS
  轻语输入法 Windows 安装脚本（小狼毫 + 雾凇拼音 + 轻语 AI）。可重复运行，用于升级或修复。
.PARAMETER WithVoice
  同时下载离线语音模型（约 240 MB）
.PARAMETER NoModels
  不下载 AI 模型，先当纯雾凇拼音用
.PARAMETER KeepWeasel
  已装有旧版小狼毫时不升级
.PARAMETER FilesOnly
  只放文件：不装小狼毫、不注册自启、不启动（测试用）
.PARAMETER NoOpenSettings
  安装完成后不自动打开轻语设置页（静默测试用）
#>
[CmdletBinding()]
param([switch]$WithVoice, [switch]$NoModels, [switch]$KeepWeasel, [switch]$FilesOnly, [switch]$NoOpenSettings)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'   # PowerShell 5.1 的进度条会让下载慢几十倍
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
try { [Console]::OutputEncoding = [Text.Encoding]::UTF8 } catch { }

$WeaselVersion = [version]'0.18.0'
$WeaselUrl = 'https://github.com/rime/weasel/releases/download/0.18.0/weasel-0.18.0.0-installer.exe'
$WeaselSha256 = 'f2eebdc008df4516a3392fb581885974a1af4a66aef8609bbdc9f7910b9943a8'
$QwenUrl = 'https://huggingface.co/unsloth/Qwen3-0.6B-GGUF/resolve/main/Qwen3-0.6B-Q4_K_M.gguf'
$QwenSha256 = 'ac2d97712095a558e31573f62f466a3f9d93990898b0ec79d7c974c1780d524a'
$AsrBase = 'https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/main'
$AsrModelSha256 = 'c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51'
$AsrTokensSha256 = 'f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc'
$LegacyClsid = '{9C8A4B31-6E12-4F55-9A7D-2C1E8B4A0101}'   # v0.2 自研 TSF

function Say([string]$Text) { Write-Host "==> $Text" -ForegroundColor Cyan }

function Get-Verified([string]$Url, [string]$Sha256, [string]$Dest) {
    if ((Test-Path -LiteralPath $Dest) -and (Get-FileHash -LiteralPath $Dest -Algorithm SHA256).Hash -eq $Sha256) { return }
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Dest) | Out-Null
    $part = "$Dest.part"
    for ($i = 1; ; $i++) {
        try { Invoke-WebRequest -Uri $Url -OutFile $part -UseBasicParsing; break }
        catch { if ($i -ge 4) { throw "下载失败：$Url`n$_" }; Start-Sleep -Seconds (3 * $i) }
    }
    if ((Get-FileHash -LiteralPath $part -Algorithm SHA256).Hash -ne $Sha256) {
        Remove-Item -LiteralPath $part -Force
        throw "文件校验失败：$Url"
    }
    Move-Item -LiteralPath $part -Destination $Dest -Force
}

function Invoke-Program([string]$File, [string]$Arguments, [switch]$Admin) {
    # 不用 Start-Process -Wait：它会连子进程一起等，而小狼毫会拉起常驻的 WeaselServer，永远等不完。
    $options = @{ FilePath = $File; ArgumentList = $Arguments; PassThru = $true }
    if ($Admin) { $options.Verb = 'RunAs' }
    $process = Start-Process @options
    $null = $process.Handle   # 先取句柄，退出后才读得到 ExitCode
    $process.WaitForExit()
    $process.ExitCode
}

function Install-VCRuntime {
    # llama.cpp 官方包依赖 VC++ 运行库，全新的 Windows 上可能没有。
    $missing = 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll' |
        Where-Object { -not (Test-Path -LiteralPath (Join-Path $env:SystemRoot "System32\$_")) }
    if (-not $missing) { return }
    Say '安装微软 VC++ 运行库（AI 需要，会弹出管理员授权）'
    try {
        $setup = Join-Path $env:TEMP 'qingyu-vc_redist.x64.exe'
        Invoke-WebRequest -Uri 'https://aka.ms/vs/17/release/vc_redist.x64.exe' -OutFile $setup -UseBasicParsing
        # 微软会原地更新这个文件，无法锁定哈希，改为校验数字签名。
        $sign = Get-AuthenticodeSignature -LiteralPath $setup
        if ($sign.Status -ne 'Valid' -or $sign.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation') { throw '签名无效' }
        $code = Invoke-Program $setup '/install /quiet /norestart' -Admin
        if ($code -notin 0, 1638, 3010) { throw "返回 $code" }   # 1638 已有更新版本，3010 需重启
        Remove-Item -LiteralPath $setup -Force
    } catch {
        Write-Warning "VC++ 运行库安装失败（$_）。打字不受影响，但 AI 建议不可用。"
    }
}

function Get-WeaselRoot {
    # 官方安装器是 32 位程序，注册表项落在 WOW6432Node 下。
    foreach ($key in 'HKLM:\SOFTWARE\WOW6432Node\Rime\Weasel', 'HKLM:\SOFTWARE\Rime\Weasel') {
        $item = Get-ItemProperty -LiteralPath $key -ErrorAction SilentlyContinue
        foreach ($name in 'WeaselRoot', 'InstallDir') {
            $dir = if ($item) { $item.$name }
            if ($dir -and (Test-Path -LiteralPath (Join-Path $dir 'WeaselDeployer.exe'))) { return $dir }
        }
    }
}

function Get-WeaselVersion([string]$Root) {
    $v = (Get-Item -LiteralPath (Join-Path $Root 'WeaselServer.exe')).VersionInfo
    [version]::new($v.FileMajorPart, $v.FileMinorPart, $v.FileBuildPart)
}

function Stop-QingyuProcess([string]$Dir) {
    # 只结束从安装目录启动的进程，不碰别处的同名程序。
    Get-Process -Name 'qingyu-daemon', 'llama-server', 'sherpa-onnx-offline' -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and $_.Path.StartsWith($Dir + '\', [StringComparison]::OrdinalIgnoreCase) } |
        ForEach-Object { Stop-Process -Id $_.Id -Force; $_.WaitForExit(5000) | Out-Null }
}

function Remove-LegacyTsf {
    $key = Get-Item -LiteralPath "HKLM:\SOFTWARE\Classes\CLSID\$LegacyClsid\InprocServer32" -ErrorAction SilentlyContinue
    if (-not $key) { return }
    $dll = $key.GetValue('')
    Say '发现轻语 v0.2 的旧输入法组件，正在注销（需要管理员权限）'
    if ($dll -and (Test-Path -LiteralPath $dll)) {
        Get-Process -Name 'qingyu-daemon' -ErrorAction SilentlyContinue |
            Where-Object { $_.Path -and (Split-Path -Parent $_.Path) -eq (Split-Path -Parent $dll) } |
            Stop-Process -Force
        $code = Invoke-Program regsvr32.exe "/s /u `"$dll`"" -Admin
        if ($code -ne 0) { Write-Warning "旧组件注销失败（$code），可稍后运行 v0.2 自带的 uninstall.bat" }
    } else {
        Write-Warning '旧组件文件已不存在，注册表里可能残留一个无效的输入法条目'
    }
}

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$qingyu = if ($env:QINGYU_HOME) { $env:QINGYU_HOME } else { Join-Path $env:LOCALAPPDATA 'Qingyu' }
$qingyu = $qingyu.TrimEnd('\')

# 发布包里文件就在脚本旁边；在源码仓库里则用编译产物。
if (Test-Path -LiteralPath (Join-Path $here 'bin\qingyu-daemon.exe')) {
    $package = $here
    $sourceDaemon = Join-Path $here 'bin\qingyu-daemon.exe'
    $payload = Join-Path $here 'rime'
} else {
    $repo = Split-Path -Parent $here
    $package = $null
    $sourceDaemon = Join-Path $repo 'target\release\qingyu-daemon.exe'
    $payload = Join-Path $repo 'dist\rime'
    if (-not (Test-Path -LiteralPath $sourceDaemon)) { throw "没有找到 $sourceDaemon，请先运行 cargo build --release" }
    if (-not (Test-Path -LiteralPath (Join-Path $payload 'rime_ice.schema.yaml'))) {
        python (Join-Path $here 'fetch_rime_ice.py') --out $payload
        if ($LASTEXITCODE -ne 0) { throw '下载雾凇拼音失败' }
    }
}

$weasel = $null
if (-not $FilesOnly) {
    Remove-LegacyTsf
    Install-VCRuntime
    $weasel = Get-WeaselRoot
    $current = if ($weasel) { Get-WeaselVersion $weasel }
    if (-not $weasel -or ($current -lt $WeaselVersion -and -not $KeepWeasel)) {
        Say "安装官方小狼毫 $WeaselVersion（会弹出管理员授权）"
        $setup = Join-Path $env:TEMP "weasel-$WeaselVersion-installer.exe"
        Get-Verified $WeaselUrl $WeaselSha256 $setup
        $code = Invoke-Program $setup '/S' -Admin
        if ($code -ne 0) { throw "小狼毫安装失败（$code）" }
        Remove-Item -LiteralPath $setup -Force
        $weasel = Get-WeaselRoot
        if (-not $weasel) { throw '小狼毫安装后仍未找到，请从 https://rime.im 手动安装后重试' }
    } else {
        Say "已安装小狼毫 $current"
    }
}

Say "安装轻语后台到 $qingyu"
Stop-QingyuProcess $qingyu
New-Item -ItemType Directory -Force -Path (Join-Path $qingyu 'bin') | Out-Null
$daemon = Join-Path $qingyu 'bin\qingyu-daemon.exe'
Copy-Item -LiteralPath $sourceDaemon -Destination $daemon -Force
if ($package) {
    $llama = Join-Path $qingyu 'llama'
    if (Test-Path -LiteralPath $llama) { Remove-Item -LiteralPath $llama -Recurse -Force }
    foreach ($dir in 'llama', 'asr', 'models') {
        $from = Join-Path $package $dir
        if (Test-Path -LiteralPath $from) {
            New-Item -ItemType Directory -Force -Path (Join-Path $qingyu $dir) | Out-Null
            Copy-Item -Path (Join-Path $from '*') -Destination (Join-Path $qingyu $dir) -Recurse -Force
        }
    }
    # 去掉「来自互联网」标记，避免后台启动时弹安全提示。
    Get-ChildItem -LiteralPath $qingyu -Recurse -File | Where-Object { $_.Extension -in '.exe', '.dll' } | Unblock-File
}
if (-not $NoModels) {
    Say '检查 AI 模型 Qwen3-0.6B（约 400 MB）'
    Get-Verified $QwenUrl $QwenSha256 (Join-Path $qingyu 'models\Qwen3-0.6B-Q4_K_M.gguf')
}
if ($WithVoice) {
    Say '检查离线语音模型 SenseVoiceSmall（约 240 MB）'
    Get-Verified "$AsrBase/model.int8.onnx" $AsrModelSha256 (Join-Path $qingyu 'asr\model.int8.onnx')
    Get-Verified "$AsrBase/tokens.txt" $AsrTokensSha256 (Join-Path $qingyu 'asr\tokens.txt')
}

Say '部署雾凇拼音与轻语配置'
$custom = (Get-ItemProperty -LiteralPath 'HKCU:\Software\Rime\Weasel' -ErrorAction SilentlyContinue).RimeUserDir
$rimeUser = if ($env:RIME_USER_DIR) { $env:RIME_USER_DIR } elseif ($custom) { $custom } else { Join-Path $env:APPDATA 'Rime' }
# daemon 是 GUI 子系统程序，接上管道 PowerShell 才会等它结束并拿到退出码。
& $daemon deploy --source $payload --user-dir $rimeUser | Out-Host
if ($LASTEXITCODE -ne 0) { throw '部署 Rime 配置失败' }
if ($FilesOnly) { Say '仅部署文件，完成'; return }

Say '注册开机自启并启动后台'
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
if (-not (Test-Path -LiteralPath $runKey)) { New-Item -Path $runKey | Out-Null }
Set-ItemProperty -LiteralPath $runKey -Name 'QingyuDaemon' -Value "`"$daemon`""
try {
    $startMenu = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\轻语输入法'
    New-Item -ItemType Directory -Force -Path $startMenu | Out-Null
    $ws = New-Object -ComObject WScript.Shell
    $lnk = $ws.CreateShortcut((Join-Path $startMenu '轻语输入法设置.lnk'))
    $lnk.TargetPath = $daemon
    $lnk.Arguments = '--settings'
    $lnk.WorkingDirectory = Split-Path -Parent $daemon
    $lnk.Description = '打开轻语输入法设置面板'
    $lnk.Save()
} catch {
    Write-Warning "创建开始菜单快捷方式失败（$_）"
}
Start-Process -FilePath $daemon -WorkingDirectory (Split-Path -Parent $daemon)
$healthy = $false
for ($i = 0; $i -lt 10 -and -not $healthy; $i++) {
    Start-Sleep -Milliseconds 500
    try { $healthy = (Invoke-RestMethod -Uri 'http://127.0.0.1:18766/health' -TimeoutSec 1).ok } catch { }
}
if (-not $healthy) { Write-Warning "后台暂未响应，不影响打字，可查看 $qingyu\logs\daemon.log" }

Say '小狼毫重新部署（首次编译词库约需 10-60 秒）'
if (-not (Get-Process -Name 'WeaselServer' -ErrorAction SilentlyContinue)) {
    Start-Process -FilePath (Join-Path $weasel 'WeaselServer.exe')
}
$code = Invoke-Program (Join-Path $weasel 'WeaselDeployer.exe') '/deploy'
if ($code -ne 0) { Write-Warning "重新部署返回 $code，可在小狼毫托盘菜单里手动「重新部署」" }

if (-not $NoOpenSettings) {
    Say '打开轻语输入法设置面板'
    Start-Process -FilePath $daemon -ArgumentList '--settings' -WorkingDirectory (Split-Path -Parent $daemon)
}

Write-Host @'

安装完成。按 Win+空格 切换到「小狼毫」即可使用。
  · 首次安装小狼毫后，已打开的程序需要重启才能用上新输入法。
  · Shift 切中英，- / = 翻页，Ctrl+. 切中英标点，Ctrl+/ 唤出 AI，F4 方案菜单。
  · Ctrl+Alt+V 语音，Ctrl+Alt+K 屏幕键盘；右键托盘图标切换模型和算力。
'@
