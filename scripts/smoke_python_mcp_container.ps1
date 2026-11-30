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
$containerId = docker run -d --rm -p "${Port}:8780" -e "KOGWISTAR_LLM_WIKI_RUST=python" $ImageName "llm-wiki" "mcp" "--transport" "http" "--port" "8780" "--host" "0.0.0.0" "--workspace" "default"
if ($LASTEXITCODE -ne 0) { throw "Docker run failed" }
Start-Sleep -Seconds 5

Write-Host "[3/4] Verifying MCP initialize + tools/list via Streamable HTTP..."
$check = & .venv\Scripts\python.exe scripts/smoke_mcp_check.py "http://127.0.0.1:$Port/mcp" 18
if ($LASTEXITCODE -ne 0) {
    docker stop $containerId 2>$null | Out-Null
    throw "MCP checks failed: $_"
}

Write-Host "  $check"

docker stop $containerId 2>$null | Out-Null
Write-Host "=== RMP-08 PASS: Python container serves MCP ==="
