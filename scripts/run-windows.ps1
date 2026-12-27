<#
.SYNOPSIS
    Turnkey Windows 11 PowerShell launcher for knowgraph-app v2.0.
.EXAMPLE
    .\scripts\run-windows.ps1 -Root "G:\My Drive\knowledge-graphs"
.EXAMPLE
    .\scripts\run-windows.ps1 -Backend gdrive -FolderId "1pGOousmGfANqp567b9-Jmko6dln2_jp8"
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
    "--cache-dir", $CacheDir,
    "--host", $HostAddr,
    "--port", "$Port"
)
if (-not $NoWatch -and $Backend -eq "local") {
    $argsList += "--watch"
}
if ($FolderId -ne "") {
    $argsList += @("--gdrive-folder-id", $FolderId)
}

if ($OpenBrowser) {
    Start-Job -ScriptBlock {
        param($url)
        Start-Sleep -Seconds 2
        Start-Process $url
    } -ArgumentList "http://${HostAddr}:${Port}" | Out-Null
}

if (Get-Command uv -ErrorAction SilentlyContinue) {
    if ($Backend -eq "gdrive") {
        uv sync --extra gdrive --quiet
    } else {
        uv sync --quiet
    }
    Write-Host "[knowgraph-app] Launching via uv at http://${HostAddr}:${Port}" -ForegroundColor Cyan
    & uv run knowgraph @argsList
} else {
    Write-Host "[knowgraph-app] uv not found; launching via python -m knowgraph_app.cli" -ForegroundColor Yellow
    $env:PYTHONPATH = "$AppDir\src;$env:PYTHONPATH"
    & python -m knowgraph_app.cli @argsList
}
