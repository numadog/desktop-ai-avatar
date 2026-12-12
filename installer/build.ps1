# インストーラーを作る: 本体をリリースビルドして、Inno Setup で 1 つの exe にまとめる。
# 出力: target\installer\desktop-ai-avatar-setup-<版>.exe（配る前に SHA-256 を控える: Get-FileHash）
# 必要なもの: Rust（rustup）、Visual Studio Build Tools 2022（C++）、Inno Setup 6
$ErrorActionPreference = 'Continue'  # cargo などは標準エラーに進み具合を書くので Stop にしない（失敗は終了コードで見る)
$client = Split-Path -Parent $PSScriptRoot

# 0. 第三者のライセンスの一覧が、いまの依存クレートと合っているか（違えばここで止まる）
& "$PSScriptRoot\licenses.ps1" -Check

# 1. 本体（C ランタイムは .cargo/config.toml で exe に組み込む）
Push-Location $client
try {
    & "$HOME\.cargo\bin\cargo.exe" build --release --locked
    if ($LASTEXITCODE -ne 0) { throw "cargo build に失敗しました" }
} finally { Pop-Location }

# 2. whisper に添える Visual C++ ランタイム（Build Tools の再頒布用フォルダ）
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = & $vswhere -latest -products * -property installationPath
$crt = Get-ChildItem "$vs\VC\Redist\MSVC\*\x64\Microsoft.VC143.CRT" -Directory |
    Sort-Object FullName | Select-Object -Last 1
if (-not $crt) { throw "Visual C++ ランタイムの再頒布用フォルダが見つかりません（Build Tools の C++ が要ります）" }

# 3. Inno Setup
$iscc = @("$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
          "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
          "$env:ProgramFiles\Inno Setup 6\ISCC.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw "Inno Setup 6 が見つかりません（winget install JRSoftware.InnoSetup --scope user）" }

& $iscc "/DVcCrtDir=$($crt.FullName)" "$PSScriptRoot\desktop-ai-avatar.iss"
if ($LASTEXITCODE -ne 0) { throw "Inno Setup のコンパイルに失敗しました" }
Get-ChildItem "$client\target\installer\*.exe" | ForEach-Object { "{0}  {1:N1} MB" -f $_.FullName, ($_.Length / 1MB) }
