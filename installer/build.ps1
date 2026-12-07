param([string]$SigningThumbprint)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$wix = Join-Path $root '.local/build-tools/wix/wix.exe'
$out = Join-Path $root 'dist'
if (-not (Test-Path -LiteralPath $wix)) { throw 'WiX 5.0.2 is not installed in .local/build-tools/wix.' }
if (-not $env:VCToolsRedistDir) { throw 'Run this script in the Visual Studio Developer PowerShell.' }
$crt = Get-ChildItem (Join-Path $env:VCToolsRedistDir 'x64') -Directory -Filter 'Microsoft.VC*.CRT' |
    Select-Object -First 1 -ExpandProperty FullName
if (-not $crt) { throw 'The redistributable x64 Visual C++ runtime was not found.' }
New-Item -ItemType Directory -Force $out | Out-Null
Push-Location $root
try {
    New-Item -ItemType Directory -Force target/release/build/examples,target/release/build/deps | Out-Null
    cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw 'Rust release build failed.' }
    if ($SigningThumbprint) {
        & signtool.exe sign /sha1 $SigningThumbprint /fd sha256 /tr 'http://timestamp.digicert.com' /td sha256 'target/release/speech-studio.exe'
        if ($LASTEXITCODE -ne 0) { throw 'Application signing failed.' }
    }
    $msi = Join-Path $out 'Note-with-GigaAM-0.8.14-x64.msi'
    $directML = @("target/release/DirectML.dll", "target/release/build/DirectML.dll") | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
    if (-not $directML) { throw "DirectML.dll missing from Cargo release output." }
    & $wix build -d "DirectML=$((Resolve-Path $directML).Path)" -arch x64 -d "ProjectDir=$root" -d "CrtDir=$crt" -out $msi "$PSScriptRoot/SpeechStudio.wxs"
    if ($LASTEXITCODE -ne 0) { throw 'WiX installer build failed.' }
    if ($SigningThumbprint) {
        & signtool.exe sign /sha1 $SigningThumbprint /fd sha256 /tr 'http://timestamp.digicert.com' /td sha256 $msi
        if ($LASTEXITCODE -ne 0) { throw 'Installer signing failed.' }
    }
    $checksum = (Get-FileHash -LiteralPath $msi -Algorithm SHA256).Hash.ToLowerInvariant()
    Set-Content -LiteralPath "$msi.sha256" -Encoding ASCII -Value "$checksum  $(Split-Path -Leaf $msi)"
} finally {
    Pop-Location
}
