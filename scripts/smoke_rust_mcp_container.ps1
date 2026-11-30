# RMP-09: Rust MCP container smoke test.

param(
    [string]$ImageName = "kogwistar-llm-wiki-rust",
    [int]$Port = 18780
)

$ErrorActionPreference = "Stop"
$Python = if (Test-Path ".venv\Scripts\python.exe") {
    ".venv\Scripts\python.exe"
} else {
    "python"
}

Write-Host "=== RMP-09 Rust MCP Container Smoke Test ==="
Write-Host "[1/4] Building $ImageName..."
docker build -f Dockerfile.rust -t $ImageName .
if ($LASTEXITCODE -ne 0) { throw "Docker build failed" }

Write-Host "[2/4] Starting container on port $Port..."
$containerId = docker run -d --rm -p "${Port}:8780" $ImageName
if ($LASTEXITCODE -ne 0) { throw "Docker run failed" }

try {
    Write-Host "[3/4] Waiting for MCP initialize, tools/list, and tools/call..."
    $ready = $false
    $lastOutput = ""
    for ($attempt = 1; $attempt -le 30; $attempt++) {
        $lastOutput = & $Python scripts/smoke_mcp_check.py "http://127.0.0.1:$Port/mcp" 18 rust 2024-11-05 2>&1
        if ($LASTEXITCODE -eq 0) {
            $ready = $true
            $lastOutput | Write-Host
            break
        }
        Start-Sleep -Seconds 2
    }
    if (-not $ready) {
        throw "MCP checks failed: $lastOutput"
    }

    Write-Host "[4/4] Verifying no Python process..."
    $processes = docker exec $containerId sh -c "ls /proc/*/cmdline 2>/dev/null | while read f; do cat `"$f`" 2>/dev/null; done"
    if ($LASTEXITCODE -eq 0 -and $processes -match "python") {
        throw "Python process found in Rust container"
    }
    Write-Host "=== RMP-09 PASS: Rust container serves MCP without Python ==="
}
finally {
    docker stop -t 10 $containerId 2>$null | Out-Null
}
