# アプリのフォルダを作る: 実行ファイル・文書・キャラクターパック（文字だけ）を写す。setup.ps1 と build.ps1 が使う。
#   -Portable  ポータブル版にする（portable.txt・聞き取りの取得用の tools\・立ち絵を置く data\素材\ を足す）
param([Parameter(Mandatory)][string]$To, [switch]$Portable)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$utf8 = New-Object Text.UTF8Encoding $true  # メモ帳や PowerShell で文字化けしないよう BOM 付き

New-Item -ItemType Directory -Force -Path $To | Out-Null
foreach ($f in 'target\release\desktop-ai-avatar.exe', 'target\release\desktop-ai-avatar-cli.exe', 'target\release\desktop-ai-avatar-rig.exe',
    'config.example.toml', 'README.md', 'PRIVACY.md', 'LICENSE-MIT', 'LICENSE-APACHE', 'THIRD-PARTY.md', 'THIRD-PARTY-LICENSES.txt') {
    $from = Join-Path $repo $f
    if (-not (Test-Path -LiteralPath $from)) { throw "$f がありません（先にビルドしてください）" }
    Copy-Item -LiteralPath $from -Destination $To -Force
}
foreach ($d in 'packs', 'docs') {
    & robocopy (Join-Path $repo $d) (Join-Path $To $d) /E /XF *.psd *.psb *.png *.jpg *.wav *.zip /XD assets aizuchi walk-frames /NFL /NDL /NJH /NJS /NP | Out-Null
    if ($LASTEXITCODE -ge 8) { throw "$d を写せませんでした（robocopy $LASTEXITCODE）" }
}
if ($Portable) {
    $tools = Join-Path $To 'tools'
    $assets = Join-Path $To 'data\素材'
    New-Item -ItemType Directory -Force -Path $tools, $assets | Out-Null
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'whisper.ps1'), (Join-Path $PSScriptRoot 'whisper-files.txt') -Destination $tools -Force
    [IO.File]::WriteAllText((Join-Path $To 'portable.txt'), @'
このファイルが desktop-ai-avatar.exe の隣にあると、設定も記録もすべてこのフォルダの data に置きます（ポータブル版）。
レジストリやほかのフォルダには書きません。消すと、設定と記録の場所が %APPDATA% と %LOCALAPPDATA% に変わります。
'@, $utf8)
    [IO.File]::WriteAllText((Join-Path $assets '置き方.txt'), @'
立ち絵（PSD）を、次の場所に置きます。配布元と規約は docs\characters.md にあります。

  冥鳴立ち素材\himari.psd
  春日部立ち素材\tsumugi.psd
'@, $utf8)
}
exit 0  # robocopy の終了コード（写したときは 1）を残さない
