# ソースから作って、この PC（ユーザーごと。管理者権限なし）に入れる。作り直し・設定の入れ直しも同じコマンドでよい。
#
#   powershell -ExecutionPolicy Bypass -File .\setup.ps1 [-Portable <フォルダ>] [-ApiKey] [-Stt] [-Start]
#
#   -Portable    ポータブル版として、このフォルダに全部まとめて置く（設定と記録は、その中の data\。スタートメニューには登録しない）
#   -ApiKey      AI の API キーを聞いて、ファイルに保存する（画面には出さない）
#   -Stt         音声の聞き取り（whisper.cpp とモデル）を公式の配布元から取得する。NVIDIA の GPU がある PC は約 1.3GB、無い PC は約 0.6GB
#   -Start       終わったらアプリを起動する
#   -NoBuild     ビルドを省く（前に作った実行ファイルを使う）
#   -NoShortcut  スタートメニューに登録しない
#
# すること（-Portable のときは、2 と 3 の置き場所が、指定したフォルダと、その中の data\ になる）:
#   1. cargo build --release
#   2. %LOCALAPPDATA%\Programs\desktop-ai-avatar へ実行ファイル・文書・キャラクターパックを写す
#   3. my\ に用意した設定（config.toml・persona\・packs\・seeds.toml）を %APPDATA%\desktop-ai-avatar へ写す
#      （中身の違うファイルがあれば、.bak-日時 を付けて残してから）
#   4. 診断（desktop-ai-avatar-cli --doctor）
param([string]$Portable, [switch]$ApiKey, [switch]$Stt, [switch]$Start, [switch]$NoBuild, [switch]$NoShortcut)
$ErrorActionPreference = 'Stop'
$repo = $PSScriptRoot
if ($Portable) {
    $app = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Portable)
    $data = Join-Path $app 'data'
    $whisper = Join-Path $data 'whisper'
    $NoShortcut = $true
} else {
    $app = Join-Path $env:LOCALAPPDATA 'Programs\desktop-ai-avatar'
    $data = Join-Path $env:APPDATA 'desktop-ai-avatar'
    $whisper = Join-Path $env:LOCALAPPDATA 'desktop-ai-avatar\whisper'
}
$my = Join-Path $repo 'my'

function Write-Step($text) { Write-Host "`n== $text" -ForegroundColor Cyan }

function Get-BuildTools {
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    if (Test-Path $vswhere) {
        & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    }
}

# 1 ファイルを写す。中身の違うものがあれば残してから
function Copy-Mine($from, $to) {
    if (Test-Path -LiteralPath $to) {
        if ((Get-FileHash -LiteralPath $from).Hash -eq (Get-FileHash -LiteralPath $to).Hash) { return }
        $bak = "$to.bak-$(Get-Date -Format yyyyMMddHHmmss)"
        Copy-Item -LiteralPath $to -Destination $bak
        Write-Host "  前のものを残しました: $bak"
    }
    New-Item -ItemType Directory -Force (Split-Path -Parent $to) | Out-Null
    Copy-Item -LiteralPath $from -Destination $to -Force
    Write-Host "  $to"
}

if (Get-Process desktop-ai-avatar -ErrorAction SilentlyContinue) {
    throw 'desktop-ai-avatar が動いています。タスクトレイのアイコンから終了して、もう一度実行してください'
}

# 1. ビルド
if (-not $NoBuild) {
    Write-Step 'ビルド（初回は数分かかります）'
    $cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
    if (-not $cargo) { $cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe' }
    if (-not (Test-Path $cargo)) { throw 'Rust がありません。入れてから、もう一度実行してください: winget install Rustlang.Rustup' }
    if (-not (Get-BuildTools)) {
        throw 'Visual Studio Build Tools 2022 の「C++ によるデスクトップ開発」がありません（AGENTS.md の手順 2）'
    }
    Push-Location $repo
    try {
        $ErrorActionPreference = 'Continue'  # cargo は標準エラーに進み具合を書く（失敗は終了コードで見る）
        & $cargo build --release --locked
        $code = $LASTEXITCODE
    } finally { $ErrorActionPreference = 'Stop'; Pop-Location }
    if ($code -ne 0) { throw "cargo build に失敗しました（$code）" }
}

# 2. 本体
Write-Step "アプリを置く: $app"
& (Join-Path $repo 'installer\layout.ps1') -To $app -Portable:([bool]$Portable)

# 3. 自分用の設定
Write-Step "設定を置く: $data"
New-Item -ItemType Directory -Force $data | Out-Null
if (Test-Path $my) {
    foreach ($f in 'config.toml', 'seeds.toml') {
        $from = Join-Path $my $f
        if (Test-Path $from) { Copy-Mine $from (Join-Path $data $f) }
    }
    foreach ($d in 'persona', 'packs') {
        $root = Join-Path $my $d
        if (Test-Path $root) {
            foreach ($x in Get-ChildItem $root -Recurse -File) {
                Copy-Mine $x.FullName (Join-Path (Join-Path $data $d) $x.FullName.Substring($root.Length + 1))
            }
        }
    }
} else {
    Write-Host '  my\ がないので、設定は変えません'
}

if ($ApiKey) {
    $secure = Read-Host 'AI の API キーを貼り付けて Enter（画面には出ません）' -AsSecureString
    $ptr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($secure)
    try { $key = [Runtime.InteropServices.Marshal]::PtrToStringBSTR($ptr) -replace '[^\x21-\x7E]', '' }  # 貼り付けで混ざる空白や制御文字を除く
    finally { [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($ptr) }
    if ($key) {
        $keyFile = Join-Path $data 'openai_api_key.txt'
        [IO.File]::WriteAllText($keyFile, $key)
        Write-Host "  保存しました: $keyFile"
    } else { Write-Host '  空なので、保存していません' }
    Remove-Variable key, secure
}

# 4. 聞き取り
if ($Stt) {
    Write-Step '音声の聞き取り'
    & (Join-Path $repo 'installer\whisper.ps1') -To $whisper
}

if (-not $NoShortcut) {
    $lnk = Join-Path ([Environment]::GetFolderPath('Programs')) 'desktop-ai-avatar.lnk'
    $s = (New-Object -ComObject WScript.Shell).CreateShortcut($lnk)
    $s.TargetPath = "$app\desktop-ai-avatar.exe"
    $s.WorkingDirectory = $app
    $s.Save()
}

# 5. 診断
Write-Step '診断'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
& "$app\desktop-ai-avatar-cli.exe" --doctor
$ok = $LASTEXITCODE -eq 0
if ($ok) { Write-Host "`nセットアップができました" -ForegroundColor Green }
else { Write-Host "`nアプリは入りました。上の [NG] を直して、もう一度診断してください: & `"$app\desktop-ai-avatar-cli.exe`" --doctor" -ForegroundColor Yellow }
if ($Start) { Start-Process "$app\desktop-ai-avatar.exe" }
exit ([int](-not $ok))
