$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

# Build frontend
npm run build
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# Ensure Rust + 64-bit WinLibs MinGW-w64 are prioritized in PATH
$winlibsBin = Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages" -Directory -Filter "BrechtSanders.WinLibs*" -ErrorAction SilentlyContinue |
    ForEach-Object { Join-Path $_.FullName "mingw64\bin" } |
    Where-Object { Test-Path $_ } |
    Select-Object -First 1

$cleanPath = ($env:Path -split ";" | Where-Object { $_ -notmatch "mingw32|LLVM-MinGW" }) -join ";"
if ($winlibsBin) {
    $env:Path = "$env:USERPROFILE\.cargo\bin;$winlibsBin;$cleanPath"
} else {
    $env:Path = "$env:USERPROFILE\.cargo\bin;$cleanPath"
}

Set-Location (Join-Path $root "src-tauri")
cargo build --release --features custom-protocol
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$exe = Join-Path $root "src-tauri\target\release\voxduck.exe"
$sizeMb = [Math]::Round((Get-Item $exe).Length / 1MB, 2)
Write-Host "Built successfully: $exe ($sizeMb MB)" -ForegroundColor Green
