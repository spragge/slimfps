# Builds slimfps and puts everything a user needs into dist\.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

cargo build --release --locked --bin slimfps
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
if (Test-Path dist) { Remove-Item dist -Recurse -Force }
New-Item -ItemType Directory dist | Out-Null
Copy-Item "$target\release\slimfps.exe", README.md, LICENSE, THIRD-PARTY.txt dist
Copy-Item docs dist\docs -Recurse
Copy-Item third_party\presentmon\PresentMon-2.6.1-x64.exe dist
Copy-Item third_party\presentmon\LICENSE.txt dist\PresentMon-LICENSE.txt
Get-ChildItem dist -File | Select-Object Name, Length
