# Builds slimfps and puts everything a user needs into dist\.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

# Rust writes source paths into the program. Shorten them, so they don't give
# away the name of the Windows account that built it. This variable replaces
# the flags in .cargo\config.toml, so crt-static is repeated here.
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$env:USERPROFILE\.cargo" }
$before = $env:CARGO_ENCODED_RUSTFLAGS
$env:CARGO_ENCODED_RUSTFLAGS = @(
    '-Ctarget-feature=+crt-static'
    "--remap-path-prefix=$cargoHome=cargo"
    "--remap-path-prefix=$PSScriptRoot=slimfps"
) -join [char]0x1f
cargo build --release --locked --bin slimfps
$env:CARGO_ENCODED_RUSTFLAGS = $before
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
if (Test-Path dist) { Remove-Item dist -Recurse -Force }
New-Item -ItemType Directory dist | Out-Null
Copy-Item "$target\release\slimfps.exe", README.md, LICENSE, THIRD-PARTY.txt dist
Copy-Item docs dist\docs -Recurse
Copy-Item third_party\presentmon\PresentMon-2.6.1-x64.exe dist
Copy-Item third_party\presentmon\LICENSE.txt dist\PresentMon-LICENSE.txt
Get-ChildItem dist -File | Select-Object Name, Length
