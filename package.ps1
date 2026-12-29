# Makes the zip other people can download: dist\jitto-<version>-windows.zip
# It holds the app, its engine and the licences. No models, no settings, nothing from this PC.
$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$engine = Get-ChildItem "$root\engine" -Directory | Sort-Object Name | Select-Object -Last 1
if (-not $engine) { throw 'Put a llama.cpp release for Windows (Vulkan) in engine\<build> first.' }
# Without this the exe would carry the builder's user name in its error messages.
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$env:USERPROFILE\.cargo" }
$env:CARGO_ENCODED_RUSTFLAGS = "-C", "target-feature=+crt-static", "--remap-path-prefix=$cargoHome=cargo", "--remap-path-prefix=$root=jitto" -join [char]0x1f
cargo build --release --manifest-path "$root\Cargo.toml"
Remove-Item Env:CARGO_ENCODED_RUSTFLAGS
if ($LASTEXITCODE) { throw 'The build failed.' }

$meta = cargo metadata --format-version 1 --filter-platform x86_64-pc-windows-msvc --manifest-path "$root\Cargo.toml" | ConvertFrom-Json
$version = ($meta.packages | Where-Object name -eq 'jitto').version
$out = "$root\target\package\jitto"
if (Test-Path $out) { Remove-Item $out -Recurse -Force }
New-Item -ItemType Directory -Force "$out\engine", "$out\licences" | Out-Null
Copy-Item "$root\target\release\jitto.exe" $out
Copy-Item "$root\README.md" "$out\README.txt"

# Only what the server needs, not llama.cpp's other tools.
$need = 'llama-server.exe', 'llama-server-impl.dll', 'llama-common.dll', 'llama.dll', 'mtmd.dll', 'libomp.dll', 'ggml.dll', 'ggml-base.dll', 'ggml-vulkan.dll', 'ggml-cpu-*.dll'
Copy-Item ($need | ForEach-Object { "$($engine.FullName)\$_" }) "$out\engine"
Copy-Item "$root\licences\*" "$out\licences"
Copy-Item "$($engine.FullName)\LICENSE*" "$out\licences"
Copy-Item "$root\LICENSE" "$out\licences\Jitto.txt"

# Every Rust library in the app, with identical licence texts listed once.
$texts = [ordered]@{}
foreach ($p in $meta.packages | Where-Object source | Sort-Object name) {
    $files = Get-ChildItem (Split-Path $p.manifest_path) -File | Where-Object Name -Match '^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE)'
    $t = if ($files) { ($files | ForEach-Object { (Get-Content $_ -Raw).Trim() }) -join "`n`n" } else { "Licence: $($p.license)`nAuthors: $($p.authors -join ', ')" }
    if (-not $texts.Contains($t)) { $texts[$t] = @() }
    $texts[$t] += "$($p.name) $($p.version) ($($p.license))"
}
($texts.GetEnumerator() | ForEach-Object { ($_.Value -join "`n") + "`n`n" + $_.Key }) -join "`n`n$('-' * 78)`n`n" | Set-Content "$out\licences\Rust libraries.txt"

New-Item -ItemType Directory -Force "$root\dist" | Out-Null
$zip = "$root\dist\jitto-$version-windows.zip"
Compress-Archive "$out" $zip -Force
"$zip  {0:N0} MB" -f ((Get-Item $zip).Length / 1MB)
"SHA-256 $((Get-FileHash $zip).Hash.ToLower())"
