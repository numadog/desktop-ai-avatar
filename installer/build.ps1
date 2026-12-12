# 配布物を作る: 本体をリリースビルドして、ポータブル版の zip と、インストーラー（Inno Setup）にまとめる。
# 出力（SHA-256 も表示する）:
#   target\installer\desktop-ai-avatar-portable-<版>.zip
#   target\installer\desktop-ai-avatar-setup-<版>.exe
# 必要なもの: Rust（rustup）、Visual Studio Build Tools 2022（C++）、Inno Setup 6（-PortableOnly なら要らない）
param([switch]$PortableOnly)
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

$out = Join-Path $client 'target\installer'
New-Item -ItemType Directory -Force -Path $out | Out-Null
$ver = (Select-String -LiteralPath (Join-Path $client 'Cargo.toml') -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value

# 3. ポータブル版。zip の中の名前は / 区切り・UTF-8 にする（Compress-Archive は \ 区切りになることがある）
$stage = Join-Path $client 'target\portable'
if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction Stop }
$top = Join-Path $stage 'desktop-ai-avatar'
& "$PSScriptRoot\layout.ps1" -To $top -Portable
$rt = Join-Path $top 'tools\vcruntime'
New-Item -ItemType Directory -Force -Path $rt | Out-Null
foreach ($dll in 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll') {
    Copy-Item -LiteralPath (Join-Path $crt.FullName $dll) -Destination $rt -ErrorAction Stop
}
$zip = Join-Path $out "desktop-ai-avatar-portable-$ver.zip"
if (Test-Path -LiteralPath $zip) { Remove-Item -LiteralPath $zip -Force -ErrorAction Stop }
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$z = New-Object IO.Compression.ZipArchive ([IO.File]::Create($zip)), ([IO.Compression.ZipArchiveMode]::Create), $false, ([Text.Encoding]::UTF8)
try {
    foreach ($f in Get-ChildItem -LiteralPath $stage -Recurse -File) {
        $name = $f.FullName.Substring($stage.Length + 1).Replace('\', '/')
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($z, $f.FullName, $name, [IO.Compression.CompressionLevel]::Optimal)
    }
} finally { $z.Dispose() }

function Show-Result($path) {
    $f = Get-Item -LiteralPath $path
    "{0}  {1:N1} MB`n  SHA-256 {2}" -f $f.FullName, ($f.Length / 1MB), (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash
}
Show-Result $zip
if ($PortableOnly) { return }

# 4. インストーラー
$iscc = @("$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
          "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
          "$env:ProgramFiles\Inno Setup 6\ISCC.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw "Inno Setup 6 が見つかりません（winget install JRSoftware.InnoSetup --scope user）" }

& $iscc "/DVcCrtDir=$($crt.FullName)" "$PSScriptRoot\desktop-ai-avatar.iss"
if ($LASTEXITCODE -ne 0) { throw "Inno Setup のコンパイルに失敗しました" }
Show-Result (Join-Path $out "desktop-ai-avatar-setup-$ver.exe")
