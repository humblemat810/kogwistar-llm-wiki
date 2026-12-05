# test-wasm-poc-tui.ps1
#
# Interactive TUI for the WASM PGlite POC.
#
# Routes the two crates that take part in the proof:
#   * core : kogwistar/rust/crates/kogwistar-wasm            (port 8000)
#   * app  : rust/crates/kogwistar-llm-wiki-wasm             (port 8001)
#
# The core crate and its proof page belong to the kogwistar core repository.
# The application crate and its proof page belong to this repository. This TUI
# drives both, but it never copies core assets into this repository.
#
# Run from anywhere:
#   pwsh -File rust/test-wasm-poc-tui.ps1
#
# Parameters:
#   -SkipBuild   never build; reuse the artifacts that are already present
#   -ForceBuild  rebuild even when the artifacts are current
#   -NoBrowser   do not open browser tabs

param(
    [switch]$SkipBuild,
    [switch]$ForceBuild,
    [switch]$NoBrowser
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

$CorePort = 8000
$AppPort = 8001
$Servers = @{}

function Write-Section {
    param([string]$Title)
    Write-Host ""
    Write-Host "================================================" -ForegroundColor Cyan
    Write-Host " $Title" -ForegroundColor Cyan
    Write-Host "================================================" -ForegroundColor Cyan
}
function Write-Ok { param([string]$Message) Write-Host "  [ok] $Message" -ForegroundColor Green }
function Write-Warn { param([string]$Message) Write-Host "  [warn] $Message" -ForegroundColor Yellow }
function Write-Fail { param([string]$Message) Write-Host "  [fail] $Message" -ForegroundColor Red }

function Get-CoreTarget {
    return [PSCustomObject]@{
        Label = "core"
        Workspace = $CoreRustRoot
        Package = "kogwistar-wasm"
        ArtifactName = "kogwistar_wasm"
        BindgenVersion = "0.2.126"
        CrateDir = Join-Path $CoreRustRoot "crates\kogwistar-wasm"
        ToolRoot = Get-WasmToolRoot -Root $CoreRustRoot
        Port = $CorePort
        WatchPaths = @(
            (Join-Path $CoreRustRoot "crates\kogwistar-wasm\src"),
            (Join-Path $CoreRustRoot "crates\kogwistar-wasm\Cargo.toml"),
            (Join-Path $CoreRustRoot "crates\kogwistar-store\src"),
            (Join-Path $CoreRustRoot "crates\kogwistar-store-pglite\src"),
            (Join-Path $CoreRustRoot "crates\kogwistar-store-sql\src"),
            (Join-Path $CoreRustRoot "Cargo.toml"),
            (Join-Path $CoreRustRoot "Cargo.lock")
        )
    }
}

function Get-AppTarget {
    return [PSCustomObject]@{
        Label = "app"
        Workspace = (Join-Path $AppRustRoot "crates\kogwistar-llm-wiki-wasm")
        Package = "kogwistar-llm-wiki-wasm"
        ArtifactName = "kogwistar_llm_wiki_wasm"
        BindgenVersion = "0.2.130"
        CrateDir = Join-Path $AppRustRoot "crates\kogwistar-llm-wiki-wasm"
        ToolRoot = Get-WasmToolRoot -Root $AppRustRoot
        Port = $AppPort
        WatchPaths = @(
            (Join-Path $AppRustRoot "crates\kogwistar-llm-wiki-wasm\src"),
            (Join-Path $AppRustRoot "crates\kogwistar-llm-wiki-wasm\Cargo.toml"),
            (Join-Path $CoreRustRoot "crates\kogwistar-store-pglite\src"),
            (Join-Path $CoreRustRoot "crates\kogwistar-store-sql\src"),
            (Join-Path $AppRustRoot "crates\kogwistar-llm-wiki-wasm\Cargo.toml"),
            (Join-Path $AppRustRoot "crates\kogwistar-llm-wiki-wasm\Cargo.lock")
        )
    }
}

function Get-TargetState {
    param($Target)
    $buildDir = Join-Path $Target.Workspace "target\wasm32-unknown-unknown\debug"
    $serveDir = Join-Path $Target.CrateDir "tests"
    $state = Get-WasmArtifactState -ArtifactName $Target.ArtifactName -BuildDir $buildDir -ServeDir $serveDir
    $stale = Test-WasmArtifactStale -State $state -WatchPaths $Target.WatchPaths
    return [PSCustomObject]@{ State = $state; Stale = $stale; BuildDir = $buildDir; ServeDir = $serveDir }
}

function Invoke-Build {
    param($Target, [switch]$Force)
    Write-Section "Build $($Target.Label) ($($Target.Package))"
    if ($SkipBuild -and -not $Force) {
        Write-Warn "-SkipBuild is set; reusing the existing artifacts"
        return
    }
    try {
        $state = Build-WasmCrate -Workspace $Target.Workspace -Package $Target.Package `
            -ArtifactName $Target.ArtifactName -BindgenVersion $Target.BindgenVersion `
            -ToolRoot $Target.ToolRoot -ServeDir (Join-Path $Target.CrateDir "tests") `
            -WatchPaths $Target.WatchPaths -ForceBuild:$Force
        if ($state.ServeReady) {
            Write-Ok "browser artifacts ready in $($Target.CrateDir)\tests"
        }
        else {
            Write-Warn "browser artifacts missing"
        }
    }
    catch {
        Write-Fail $_.Exception.Message
    }
}

function Invoke-Copy {
    param($Target)
    Write-Section "Copy $($Target.Label) artifacts"
    $info = Get-TargetState -Target $Target
    if ($info.State.BuildReady) {
        Install-WasmArtifacts -State $info.State | Out-Null
        Write-Ok "copied to $($info.ServeDir)"
    }
    elseif ($info.State.ServeReady) {
        Write-Ok "serve directory already holds the artifacts"
    }
    else {
        Write-Warn "no build artifacts found in $($info.BuildDir)"
    }
}

function Invoke-Serve {
    param($Target)
    Write-Section "Serve $($Target.Label)"
    $info = Get-TargetState -Target $Target
    if (-not $info.State.ServeReady) {
        Write-Fail "browser artifacts are missing; build or copy them first"
        return
    }
    if ($Servers.ContainsKey($Target.Label)) {
        Stop-WasmHttpServer -Process $Servers[$Target.Label]
    }
    $Servers[$Target.Label] = Start-WasmHttpServer -Directory $info.ServeDir -Port $Target.Port
    Write-Ok "serving $($info.ServeDir) on port $($Target.Port)"
    Write-Host "  proof page: http://localhost:$($Target.Port)/browser_test.html" -ForegroundColor Green
}

function Invoke-OpenBrowser {
    Write-Section "Open the browser proof pages"
    foreach ($target in @((Get-CoreTarget), (Get-AppTarget))) {
        $info = Get-TargetState -Target $target
        if ($info.State.ServeReady) {
            Start-Process "http://localhost:$($target.Port)/browser_test.html"
            Write-Ok "opened http://localhost:$($target.Port)/browser_test.html"
        }
        else {
            Write-Warn "$($target.Label) artifacts are missing"
        }
    }
}

function Invoke-E2e {
    Write-Section "Run the end-to-end proof"
    $test = Join-Path $RepoRoot "tests\wasm_poc_e2e.py"
    if (-not (Test-Path $test)) {
        Write-Fail "end-to-end test not found at $test"
        return
    }
    Push-Location $RepoRoot
    python $test
    $exitCode = $LASTEXITCODE
    Pop-Location
    if ($exitCode -eq 0) { Write-Ok "end-to-end proof passed" }
    else { Write-Fail "end-to-end proof failed with exit code $exitCode" }
}

try {
    $running = $true
    while ($running) {
        Write-Section "WASM PGlite POC TUI"
        foreach ($target in @((Get-CoreTarget), (Get-AppTarget))) {
            $info = Get-TargetState -Target $target
            Write-Host ("  {0,-4} built={1,-5} served={2,-5} stale={3,-5} port={4}" -f `
                $target.Label, [string]$info.State.BuildReady, [string]$info.State.ServeReady, `
                [string]$info.Stale, $target.Port) -ForegroundColor Gray
        }
        Write-Host ""
        Write-Host "  1. Build core (kogwistar-wasm)" -ForegroundColor White
        Write-Host "  2. Build app (kogwistar-llm-wiki-wasm)" -ForegroundColor White
        Write-Host "  3. Build both" -ForegroundColor White
        Write-Host "  4. Copy artifacts to the serve directories" -ForegroundColor White
        Write-Host "  5. Serve core (8000) and app (8001)" -ForegroundColor White
        Write-Host "  6. Open the browser proof pages" -ForegroundColor White
        Write-Host "  7. Run the end-to-end proof" -ForegroundColor White
        Write-Host "  8. Full pipeline (build both, serve, open)" -ForegroundColor Green
        Write-Host "  0. Exit" -ForegroundColor Gray
        Write-Host ""
        $choice = Read-Host "Select option"

        switch ($choice) {
            "1" { Invoke-Build -Target (Get-CoreTarget) -Force:$ForceBuild }
            "2" { Invoke-Build -Target (Get-AppTarget) -Force:$ForceBuild }
            "3" {
                Invoke-Build -Target (Get-CoreTarget) -Force:$ForceBuild
                Invoke-Build -Target (Get-AppTarget) -Force:$ForceBuild
            }
            "4" {
                Invoke-Copy -Target (Get-CoreTarget)
                Invoke-Copy -Target (Get-AppTarget)
            }
            "5" {
                Invoke-Serve -Target (Get-CoreTarget)
                Invoke-Serve -Target (Get-AppTarget)
            }
            "6" { Invoke-OpenBrowser }
            "7" { Invoke-E2e }
            "8" {
                Invoke-Build -Target (Get-CoreTarget) -Force:$ForceBuild
                Invoke-Build -Target (Get-AppTarget) -Force:$ForceBuild
                Invoke-Serve -Target (Get-CoreTarget)
                Invoke-Serve -Target (Get-AppTarget)
                if (-not $NoBrowser) { Invoke-OpenBrowser }
            }
            "0" {
                Write-Host "Exiting." -ForegroundColor Gray
                $running = $false
                continue
            }
            default { Write-Fail "invalid option: $choice" }
        }

        if ($running) {
            Write-Host ""
            $null = Read-Host "Press Enter to continue"
        }
    }
}
catch {
    Write-Fail $_.Exception.Message
}
finally {
    foreach ($key in $Servers.Keys) { Stop-WasmHttpServer -Process $Servers[$key] }
}
