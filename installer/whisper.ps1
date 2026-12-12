# 音声の聞き取り（whisper.cpp とモデル）を公式の配布元から取得し、SHA-256 を確かめて置く。すでにあるものは取得しない。
# NVIDIA の GPU がある PC は約 1.3GB、無い PC は約 0.6GB。
#
#   powershell -ExecutionPolicy Bypass -File .\tools\whisper.ps1        （ポータブル版。アプリのフォルダの data\whisper に置く）
#   -Pause  失敗したとき、理由を読めるように Enter を待つ（設定の画面から動かすとき）
param([string]$To, [switch]$Pause)
$ErrorActionPreference = 'Stop'
trap {
    if (-not $Pause) { break }
    Write-Host "用意できませんでした: $_" -ForegroundColor Red
    Read-Host 'Enter キーで閉じます' | Out-Null
    exit 1
}
if (-not $To) {
    $app = Split-Path -Parent $PSScriptRoot
    if (-not (Test-Path -LiteralPath (Join-Path $app 'portable.txt'))) { throw '置き場所を -To で指定してください' }
    $To = Join-Path $app 'data\whisper'
}
$list = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'whisper-files.txt') -Encoding UTF8

function Get-Define($name) {
    $m = $list | Select-String "^#define $name `"(.+)`"" | Select-Object -First 1
    if (-not $m) { throw "whisper-files.txt に $name がありません" }
    $m.Matches[0].Groups[1].Value
}
function Save-Verified($url, $sha, $file) {
    Write-Host "  取得: $url"
    # 進み具合が見える Windows 付属の curl を使う（Invoke-WebRequest は、表示すると遅くなる）
    & "$env:SystemRoot\System32\curl.exe" --fail --location --proto '=https' --proto-redir '=https' --progress-bar --output $file $url
    if ($LASTEXITCODE -ne 0) { throw "取得できませんでした（curl $LASTEXITCODE）: $url" }
    if ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $sha) {
        Remove-Item -LiteralPath $file -Force
        throw "SHA-256 が合いません: $url"
    }
}

# whisper が使う Visual C++ ランタイムの場所（配布物に添えたもの。ソースからなら Build Tools のもの）
function Get-CrtDir {
    $here = Join-Path $PSScriptRoot 'vcruntime'
    if (Test-Path -LiteralPath $here) { return $here }
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    if (Test-Path $vswhere) {
        $vs = & $vswhere -latest -products * -property installationPath
        Get-ChildItem "$vs\VC\Redist\MSVC\*\x64\Microsoft.VC143.CRT" -Directory -ErrorAction SilentlyContinue |
            Sort-Object FullName | Select-Object -Last 1 -ExpandProperty FullName
    }
}

Write-Host "音声の聞き取りを用意します: $To"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$bin = Join-Path $To 'bin\Release'
$models = Join-Path $To 'models'
$tmp = Join-Path $To 'download'  # 終わったら消す
New-Item -ItemType Directory -Force -Path $tmp, $bin, $models | Out-Null
try {
    if (-not (Test-Path -LiteralPath (Join-Path $bin 'whisper-cli.exe'))) {
        $kind = if (Test-Path "$env:SystemRoot\System32\nvcuda.dll") { 'WhisperCuda' } else { 'WhisperCpu' }
        Save-Verified (Get-Define "${kind}Url") (Get-Define "${kind}Sha") (Join-Path $tmp 'whisper.zip')
        Expand-Archive -LiteralPath (Join-Path $tmp 'whisper.zip') -DestinationPath (Join-Path $To 'bin') -Force
    }
    $crt = Get-CrtDir
    if ($crt) {
        foreach ($dll in 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll') {
            if (-not (Test-Path -LiteralPath (Join-Path $bin $dll))) { Copy-Item -LiteralPath (Join-Path $crt $dll) -Destination $bin }
        }
    }
    $model = Join-Path $models (Get-Define 'ModelName')
    if (-not (Test-Path -LiteralPath $model)) {
        Save-Verified (Get-Define 'ModelUrl') (Get-Define 'ModelSha') (Join-Path $tmp 'model.bin')
        Move-Item -LiteralPath (Join-Path $tmp 'model.bin') -Destination $model
    }
} finally { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue }
Write-Host '用意できました'
