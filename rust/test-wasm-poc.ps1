# test-wasm-poc.ps1
#
# End-to-end automation for the kogwistar-llm-wiki-wasm (application layer)
# WASM PGlite POC.
#
# The application crate depends on the vendored kogwistar core crates, so the
# dependency direction stays downstream -> upstream. The core crate owns its
# own proof page and script; this script only owns the application page.
#
# Run from anywhere:
#   pwsh -File rust/test-wasm-poc.ps1
#
# Parameters:
#   -SkipBuild   never build; reuse the artifacts that are already present
#   -ForceBuild  rebuild even when the artifacts are current
#   -NoBrowser   do not open a browser tab
#   -NoServe     build and copy only, do not start the HTTP server
#   -Port        HTTP port for the browser proof page (default 8001)

param(
    [switch]$SkipBuild,
    [switch]$ForceBuild,
    [switch]$NoBrowser,
    [switch]$NoServe,
    [int]$Port = 8001
)

$ErrorActionPreference = "Stop"
$AppRustRoot = $PSScriptRoot
$RepoRoot = Split-Path $AppRustRoot -Parent
$CoreRustRoot = Join-Path $RepoRoot "kogwistar\rust"
$CoreHelper = Join-Path $CoreRustRoot "wasm-tools.ps1"
if (-not (Test-Path $CoreHelper)) {
    throw "kogwistar core wasm tools not found at $CoreHelper; refresh the vendored core checkout"
}
. $CoreHelper

$Package = "kogwistar-llm-wiki-wasm"
$ArtifactName = "kogwistar_llm_wiki_wasm"
$BindgenVersion = "0.2.130"
$CrateDir = Join-Path $AppRustRoot "crates\kogwistar-llm-wiki-wasm"
$ServeDir = Join-Path $CrateDir "tests"
$ToolRoot = Get-WasmToolRoot -Root $AppRustRoot
$BuildDir = Join-Path $AppRustRoot "target\wasm32-unknown-unknown\debug"

$WatchPaths = @(
    (Join-Path $CrateDir "src"),
    (Join-Path $CrateDir "Cargo.toml"),
    (Join-Path $CoreRustRoot "crates\kogwistar-store-pglite\src"),
    (Join-Path $CoreRustRoot "crates\kogwistar-store-sql\src"),
    (Join-Path $AppRustRoot "Cargo.toml"),
    (Join-Path $AppRustRoot "Cargo.lock")
)

Write-Host "=== kogwistar-llm-wiki-wasm (application layer) WASM PGlite POC ===" -ForegroundColor Cyan

$state = Get-WasmArtifactState -ArtifactName $ArtifactName -BuildDir $BuildDir -ServeDir $ServeDir
$stale = Test-WasmArtifactStale -State $state -WatchPaths $WatchPaths

if ($SkipBuild) {
    Write-Host "`n[skip-build] build suppressed by -SkipBuild" -ForegroundColor Yellow
    if (-not ($state.BuildReady -or $state.ServeReady)) {
        Write-Host "  [warn] no artifacts found; run without -SkipBuild to build them" -ForegroundColor Yellow
    }
}
else {
    $state = Build-WasmCrate -Workspace $AppRustRoot -Package $Package -ArtifactName $ArtifactName `
        -BindgenVersion $BindgenVersion -ToolRoot $ToolRoot -ServeDir $ServeDir `
        -WatchPaths $WatchPaths -ForceBuild:$ForceBuild
}

if ($state.ServeReady) {
    Write-Host "  [ok] browser artifacts ready in $ServeDir" -ForegroundColor Green
}
else {
    Write-Host "  [warn] browser artifacts missing in $ServeDir" -ForegroundColor Yellow
}

if ($NoServe) {
    Write-Host "`nBuild and copy only; server not started." -ForegroundColor Gray
    return
}

$server = Start-WasmHttpServer -Directory $ServeDir -Port $Port
Write-Host "`n=== SERVER RUNNING ===" -ForegroundColor Cyan
Write-Host "App PGlite POC: http://localhost:$Port/browser_test.html" -ForegroundColor Green
Write-Host "The core proof page is served by the core repository on port 8000." -ForegroundColor Gray

if (-not $NoBrowser) {
    Start-Process "http://localhost:$Port/browser_test.html"
    Write-Host "`nBrowser page opened." -ForegroundColor Green
}

Write-Host "`nPress Ctrl+C to stop the server." -ForegroundColor Gray
try {
    while ($true) { Start-Sleep -Seconds 5 }
}
finally {
    Stop-WasmHttpServer -Process $server
}
