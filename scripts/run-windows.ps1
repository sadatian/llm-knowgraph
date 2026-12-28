<#
.SYNOPSIS
    Turnkey Windows 11 PowerShell launcher for knowgraph-rs (Rust).
.EXAMPLE
    .\scripts\run-windows.ps1 -Root "G:\My Drive\knowledge-graphs"
.EXAMPLE
    .\scripts\run-windows.ps1 -Backend gdrive -FolderId "<YOUR_GDRIVE_FOLDER_ID>"
#>
param(
    [ValidateSet("local", "gdrive")]
    [string]$Backend = "local",
    [string]$Root = ".\tests\fixtures\sample_kg",
    [string]$CacheDir = ".knowgraph_cache",
    [string]$FolderId = "",
    [string]$HostAddr = "127.0.0.1",
    [int]$Port = 8420,
    [switch]$NoWatch,
    [switch]$OpenBrowser
)

$ErrorActionPreference = "Stop"
$AppDir = Split-Path -Parent $PSScriptRoot
Set-Location $AppDir

$argsList = @(
    "serve",
    "--backend", $Backend,
    "--root", $Root,
    "--host", $HostAddr,
    "--port", "$Port"
)
if (-not $NoWatch -and $Backend -eq "local") {
    $argsList += "--watch"
}
$env:KNOWGRAPH_CACHE_DIR = $CacheDir
if ($FolderId -ne "") {
    $env:KNOWGRAPH_GDRIVE_FOLDER_ID = $FolderId
}

if ($OpenBrowser) {
    Start-Job -ScriptBlock {
        param($url)
        Start-Sleep -Seconds 2
        Start-Process $url
    } -ArgumentList "http://${HostAddr}:${Port}" | Out-Null
}

$env:KNOWGRAPH_STATIC_DIR = if ($env:KNOWGRAPH_STATIC_DIR) { $env:KNOWGRAPH_STATIC_DIR } else { Join-Path $AppDir "web" }
Write-Host "[knowgraph-rs] Building (release) ..." -ForegroundColor Cyan
cargo build --release --manifest-path rust\Cargo.toml -p knowgraph-rs --quiet
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Write-Host "[knowgraph-rs] Launching at http://${HostAddr}:${Port}" -ForegroundColor Cyan
& "rust\target\release\knowgraph-rs.exe" @argsList
