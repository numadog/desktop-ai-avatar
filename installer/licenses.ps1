# THIRD-PARTY-LICENSES.txt を作り直し、THIRD-PARTY.md の表と依存クレートが合っているか確かめる。
# 依存クレートを変えたら実行する:
#   powershell -ExecutionPolicy Bypass -File .\installer\licenses.ps1
# -Check を付けると、書き換えずに、今のファイルが正しいかだけを調べる（違えば失敗で終わる）。
param([switch]$Check)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$root = Split-Path $PSScriptRoot
$out = Join-Path $root 'THIRD-PARTY-LICENSES.txt'
$utf8 = New-Object Text.UTF8Encoding $false

Push-Location $root
try {
    $json = cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata が失敗しました' }
} finally { Pop-Location }
$meta = ($json -join "`n") | ConvertFrom-Json

# 自分自身から、ふつうの依存とビルド用の依存をたどる（試験だけに使うものは除く）
$nodes = @{}
foreach ($n in $meta.resolve.nodes) { $nodes[$n.id] = $n }
$seen = @{}
$queue = New-Object Collections.Queue
$queue.Enqueue($meta.resolve.root)
while ($queue.Count -gt 0) {
    $id = $queue.Dequeue()
    if ($seen.ContainsKey($id)) { continue }
    $seen[$id] = $true
    foreach ($d in $nodes[$id].deps) {
        if (@($d.dep_kinds | Where-Object { $_.kind -ne 'dev' }).Count -gt 0) { $queue.Enqueue($d.pkg) }
    }
}
$crates = $meta.packages |
    Where-Object { $seen.ContainsKey($_.id) -and $_.id -ne $meta.resolve.root } |
    Sort-Object name, version

$bar = '=' * 78
$text = New-Object Text.StringBuilder
[void]$text.Append("desktop-ai-avatar に組み込まれている Rust のクレートのライセンス文（各クレートの配布物に含まれていたもの）`n")
$missing = @()
foreach ($c in $crates) {
    [void]$text.Append("`n$bar`n$($c.name) $($c.version) — $($c.license)`n$bar`n")
    # 必ずクレートのフォルダの中だけを見る
    $dir = Split-Path $c.manifest_path
    $files = @(Get-ChildItem -LiteralPath $dir -File |
        Where-Object { $_.Name -match '^(licen[sc]e|unlicense|copying|copyright|notice)' } |
        Sort-Object Name)
    if ($files.Count -eq 0) {
        $missing += "$($c.name) $($c.version)"
        $who = if ($c.authors) { "作者: $($c.authors -join ', ')`n" } else { '' }
        [void]$text.Append("（配布物にライセンスのファイルがありません）`n$who" + "リポジトリ: $($c.repository)`n")
    }
    foreach ($f in $files) {
        $body = [IO.File]::ReadAllText($f.FullName) -replace "`r`n", "`n"
        [void]$text.Append("--- $($f.Name)`n$($body.TrimEnd())`n`n")
    }
}
$new = $text.ToString().TrimEnd() + "`n"

# 表と突き合わせる
$table = [IO.File]::ReadAllLines((Join-Path $root 'THIRD-PARTY.md')) |
    Where-Object { $_ -match '^\| (\S+) \| (\d\S*) \| (.+?) \|' } |
    ForEach-Object { [void]($_ -match '^\| (\S+) \| (\d\S*) \| (.+?) \|'); "$($Matches[1]) $($Matches[2]) $($Matches[3])" }
$want = $crates | ForEach-Object { "$($_.name) $($_.version) $($_.license -replace '/', ' OR ')" }
$diff = @(Compare-Object @($table) @($want))

"クレート: $(@($crates).Count) 個"
if ($missing) { "ライセンスのファイルが無いもの: $($missing -join '、')" }
foreach ($d in $diff) {
    if ($d.SideIndicator -eq '=>') { "THIRD-PARTY.md に無い: $($d.InputObject)" } else { "THIRD-PARTY.md にだけある: $($d.InputObject)" }
}
$old = if (Test-Path $out) { [IO.File]::ReadAllText($out) -replace "`r`n", "`n" } else { '' }
if ($Check) {
    if ($old -cne $new) { throw 'THIRD-PARTY-LICENSES.txt が古いか、中身が違います。licenses.ps1 で作り直してください' }
} else {
    [IO.File]::WriteAllText($out, $new, $utf8)
    if ($old -cne $new) { 'THIRD-PARTY-LICENSES.txt を書き直しました' } else { 'THIRD-PARTY-LICENSES.txt は変わっていません' }
}
if ($diff.Count -gt 0) { throw 'THIRD-PARTY.md の表を直してください' }
