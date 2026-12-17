param([switch]$SkipEngine)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
if (!$env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = "$root\engine\target" }
if (!$SkipEngine) {
    cargo build --manifest-path "$root\engine\Cargo.toml" --release --locked --lib
    if ($LASTEXITCODE) { throw "cargo failed" }
}
$framework = "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319"
$out = "$root\build\win-x64"
New-Item -ItemType Directory -Force -Path $out | Out-Null
& "$framework\csc.exe" /nologo /target:winexe /platform:x64 /optimize+ /codepage:65001 "/out:$out\TwinSend.exe" "/reference:$framework\WPF\WindowsBase.dll" "/reference:$framework\WPF\PresentationFramework.dll" "/reference:$framework\WPF\PresentationCore.dll" /reference:System.Xaml.dll /reference:System.Web.Extensions.dll "$root\windows\TwinSend.cs"
if ($LASTEXITCODE) { throw 'csc failed' }
Copy-Item "$env:CARGO_TARGET_DIR\release\twinsend.dll" $out -Force
Copy-Item "$root\..\LICENSE","$root\..\NOTICE" $out -Force
Compress-Archive -Path "$out\*" -DestinationPath "$root\build\TwinSend-win-x64.zip" -Force
Get-ChildItem -Path $out | Select-Object Name,Length
