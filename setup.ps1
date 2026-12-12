# ソースから作って、この PC（ユーザーごと。管理者権限なし）に入れる。作り直し・設定の入れ直しも同じコマンドでよい。
#
#   powershell -ExecutionPolicy Bypass -File .\setup.ps1 [-ApiKey] [-Stt] [-Start]
#
#   -ApiKey      AI の API キーを聞いて、ファイルに保存する（画面には出さない）
#   -Stt         音声の聞き取り（whisper.cpp とモデル）を公式の配布元から取得する。NVIDIA の GPU がある PC は約 1.3GB、無い PC は約 0.6GB
#   -Start       終わったらアプリを起動する
#   -NoBuild     ビルドを省く（前に作った実行ファイルを使う）
#   -NoShortcut  スタートメニューに登録しない
#
# すること:
#   1. cargo build --release
#   2. %LOCALAPPDATA%\Programs\desktop-ai-avatar へ実行ファイル・文書・キャラクターパックを写す
#   3. my\ に用意した設定（config.toml・persona\・packs\・seeds.toml）を %APPDATA%\desktop-ai-avatar へ写す
#      （中身の違うファイルがあれば、.bak-日時 を付けて残してから）
#   4. 診断（desktop-ai-avatar-cli --doctor）
param([switch]$ApiKey, [switch]$Stt, [switch]$Start, [switch]$NoBuild, [switch]$NoShortcut)
$ErrorActionPreference = 'Stop'
$repo = $PSScriptRoot
$app = Join-Path $env:LOCALAPPDATA 'Programs\desktop-ai-avatar'
$data = Join-Path $env:APPDATA 'desktop-ai-avatar'
$whisper = Join-Path $env:LOCALAPPDATA 'desktop-ai-avatar\whisper'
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
New-Item -ItemType Directory -Force $app | Out-Null
$files = 'target\release\desktop-ai-avatar.exe', 'target\release\desktop-ai-avatar-cli.exe', 'target\release\desktop-ai-avatar-rig.exe',
    'config.example.toml', 'README.md', 'PRIVACY.md', 'LICENSE-MIT', 'LICENSE-APACHE', 'THIRD-PARTY.md', 'THIRD-PARTY-LICENSES.txt'
foreach ($f in $files) {
    $from = Join-Path $repo $f
    if (-not (Test-Path $from)) { throw "$f がありません（-NoBuild を外して実行してください）" }
    Copy-Item $from $app -Force
}
foreach ($d in 'packs', 'docs') {
    & robocopy (Join-Path $repo $d) (Join-Path $app $d) /E /XF *.psd *.psb *.png *.jpg *.wav *.zip /XD assets aizuchi walk-frames /NFL /NDL /NJH /NJS /NP | Out-Null
    if ($LASTEXITCODE -ge 8) { throw "$d を写せませんでした（robocopy $LASTEXITCODE）" }
}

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

# 4. 聞き取り（配布元と SHA-256 は、インストーラーと同じものを使う）
if ($Stt) {
    Write-Step "音声の聞き取りを用意する: $whisper"
    $iss = Get-Content (Join-Path $repo 'installer\desktop-ai-avatar.iss') -Encoding UTF8
    function Get-Define($name) {
        $m = $iss | Select-String "^#define $name `"(.+)`"" | Select-Object -First 1
        if (-not $m) { throw "installer\desktop-ai-avatar.iss に $name がありません" }
        $m.Matches[0].Groups[1].Value
    }
    function Save-Verified($url, $sha, $to) {
        Write-Host "  取得: $url"
        $ProgressPreference = 'SilentlyContinue'  # 進み具合の表示で遅くなるため
        Invoke-WebRequest $url -OutFile $to -UseBasicParsing
        if ((Get-FileHash $to -Algorithm SHA256).Hash -ne $sha) {
            Remove-Item $to -Force
            throw "SHA-256 が合いません: $url"
        }
    }
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $tmp = Join-Path ([IO.Path]::GetTempPath()) "daa-setup-$PID"
    New-Item -ItemType Directory -Force $tmp, "$whisper\bin", "$whisper\models" | Out-Null
    try {
        $bin = "$whisper\bin\Release"
        if (-not (Test-Path "$bin\whisper-cli.exe")) {
            $kind = if (Test-Path "$env:SystemRoot\System32\nvcuda.dll") { 'WhisperCuda' } else { 'WhisperCpu' }
            Save-Verified (Get-Define "${kind}Url") (Get-Define "${kind}Sha") "$tmp\whisper.zip"
            Expand-Archive "$tmp\whisper.zip" "$whisper\bin" -Force
            # whisper が使う Visual C++ ランタイム
            $crt = Get-ChildItem "$(Get-BuildTools)\VC\Redist\MSVC\*\x64\Microsoft.VC143.CRT" -Directory -ErrorAction SilentlyContinue |
                Sort-Object FullName | Select-Object -Last 1
            if ($crt) {
                foreach ($dll in 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll') { Copy-Item "$($crt.FullName)\$dll" $bin -Force }
            }
        }
        $model = "$whisper\models\$(Get-Define 'ModelName')"
        if (-not (Test-Path $model)) {
            Save-Verified (Get-Define 'ModelUrl') (Get-Define 'ModelSha') "$tmp\model.bin"
            Move-Item "$tmp\model.bin" $model
        }
    } finally { Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue }
    Write-Host '  用意できました'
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
