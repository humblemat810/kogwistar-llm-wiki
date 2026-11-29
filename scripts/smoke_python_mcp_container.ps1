# RMP-08: Python MCP container smoke test
# Uses the existing Dockerfile (already has MCP entrypoint on port 8780).

param(
    [string]$ImageName = "kogwistar-llm-wiki-python-mcp",
    [int]$Port = 18765
)

$ErrorActionPreference = "Stop"

Write-Host "=== RMP-08 Python MCP Container Smoke Test ==="

Write-Host "[1/4] Building $ImageName..."
docker build -f Dockerfile -t $ImageName .
if ($LASTEXITCODE -ne 0) { throw "Docker build failed" }

Write-Host "[2/4] Starting container on port $Port..."
$containerId = docker run -d --rm -p "${Port}:8780" -e "KOGWISTAR_LLM_WIKI_RUST=python" $ImageName "mcp"
if ($LASTEXITCODE -ne 0) { throw "Docker run failed" }
Start-Sleep -Seconds 3

Write-Host "[3/4] Verifying MCP initialize..."
try {
    $body = '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}'
    $response = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/mcp" -Method Post -Body $body -ContentType "application/json"
    if ($response.result.serverInfo.name -ne "llm-wiki") {
        throw "Expected serverInfo.name=llm-wiki, got: $($response.result.serverInfo.name)"
    }
    Write-Host "  MCP initialize OK"
} catch {
    docker stop $containerId 2>$null | Out-Null
    throw "MCP initialize failed: $_"
}

Write-Host "[4/4] Verifying tools/list returns 18 tools..."
try {
    $body = '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}'
    $response = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/mcp" -Method Post -Body $body -ContentType "application/json"
    $count = $response.result.tools.Count
    if ($count -ne 18) { throw "Expected 18 tools, got: $count" }
    Write-Host "  tools/list OK: 18 tools"
} catch {
    docker stop $containerId 2>$null | Out-Null
    throw "tools/list failed: $_"
}

docker stop $containerId 2>$null | Out-Null
Write-Host "=== RMP-08 PASS: Python container serves MCP ==="