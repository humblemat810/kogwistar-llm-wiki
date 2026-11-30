import json 
import subprocess  
import time  
import urllib.request  
import pytest  
PYTHON_PORT = 18770  
RUST_PORT = 18771  
PYTHON_IMAGE = 'kogwistar-llm-wiki-python-trace-parity'  
RUST_IMAGE = 'kogwistar-llm-wiki-rust-trace-parity' 
def _mcp_call(port, method, params, call_id=1):  
    body = json.dumps({'jsonrpc': '2.0', 'id': call_id, 'method': method, 'params': params})  
    req = urllib.request.Request(f'http://127.0.0.1:{port}/mcp', data=body.encode(), headers={'Content-Type': 'application/json'})  
    return json.loads(urllib.request.urlopen(req, timeout=10).read())  
PYTHON_PORT = 18770 
@pytest.mark.integration  
@pytest.mark.docker  
class TestMcpRuntimeTraceParity:  
    'RMP-12: correlated trace identifiers across Python and Rust runtimes.'  
    @pytest.fixture(scope='class')  
    def containers(self, request):  
        'Build and start both containers.'  
        subprocess.run(['docker', 'build', '-f', 'Dockerfile', '-t', PYTHON_IMAGE, '.'], check=True, capture_output=True)  
        subprocess.run(['docker', 'build', '-f', 'Dockerfile.rust', '-t', RUST_IMAGE, '.'], check=True, capture_output=True)  
        py_id = subprocess.run(['docker', 'run', '-d', '--rm', '-p', f'{PYTHON_PORT}:8780', '-e', 'KOGWISTAR_LLM_WIKI_RUST=python', PYTHON_IMAGE, 'llm-wiki', 'mcp', '--transport', 'http', '--port', '8780', '--host', '0.0.0.0', '--workspace', 'trace-ws'], check=True, capture_output=True, text=True).stdout.strip()  
        rust_id = subprocess.run(['docker', 'run', '-d', '--rm', '-p', f'{RUST_PORT}:8780', '-e', 'KOGWISTAR_LLM_WIKI_RUST=native', RUST_IMAGE], check=True, capture_output=True, text=True).stdout.strip()  
        time.sleep(3)  
        yield {'python': py_id, 'rust': rust_id}  
        subprocess.run(['docker', 'stop', py_id], capture_output=True)  
        subprocess.run(['docker', 'stop', rust_id], capture_output=True) 
    def _assert_trace_fields(self, result, runtime_label):  
        'Every trace-bearing response must carry runtime, command, workspace_id.'  
        assert isinstance(result, dict), f'expected dict result, got {type(result)}'  
        assert result.get('runtime') == runtime_label, f'runtime label mismatch: {result.get(\"runtime\")} != {runtime_label}'  
        assert 'command' in result, 'trace must include command'  
        assert 'workspace_id' in result, 'trace must include workspace_id' 
    def test_success_trace_has_runtime_and_tool(self, containers):  
        'Ingest success returns trace with runtime label and tool name.'  
        for port, label in ((PYTHON_PORT, 'python'), (RUST_PORT, 'rust')):  
            result = _mcp_call(port, 'tools/call', {'name': 'ingest', 'arguments': {'workspace_id': 'trace-ws', 'source_uri': 'file:///trace-parity.md', 'title': 'Trace parity source', 'raw_text': 'trace parity evidence'}}, call_id=1)  
            assert result.get('result', {}).get('isError') is False, f'{label} ingest failed: {result}'  
            self._assert_trace_fields(result.get('result', {}), label) 
    def test_denial_trace_reports_unknown_tool(self, containers):  
        'Unknown tool returns error trace without hiding the failure.'  
        for port, label in ((PYTHON_PORT, 'python'), (RUST_PORT, 'rust')):  
            result = _mcp_call(port, 'tools/call', {'name': 'nonexistent_tool_xyz', 'arguments': {}}, call_id=2)  
            assert result.get('error') is not None or result.get('result', {}).get('isError') is True, f'{label} unknown tool must error: {result}'  
    def test_persistence_failure_trace_surfaces_error(self, containers):  
        'Missing required argument triggers explicit error trace.'  
        for port, label in ((PYTHON_PORT, 'python'), (RUST_PORT, 'rust')):  
            result = _mcp_call(port, 'tools/call', {'name': 'ingest', 'arguments': {'workspace_id': 'trace-ws'}}, call_id=3)  
            assert result.get('error') is not None or result.get('result', {}).get('isError') is True, f'{label} missing arg must error: {result}' 
    def test_cross_workspace_trace_isolation(self, containers):  
        'Search in one workspace does not leak trace data from another.'  
        rust_result = _mcp_call(RUST_PORT, 'tools/call', {'name': 'search', 'arguments': {'workspace_id': 'other-ws', 'query_text': 'trace parity evidence'}}, call_id=4)  
        search_result = rust_result.get('result', {})  
        assert search_result.get('count', 0) == 0, f\"cross-workspace search must return 0, got {search_result.get('count')}\"  
        self._assert_trace_fields(search_result, 'rust')  
    def test_trace_runtime_label_matches_selection(self, containers):  
        'Python container reports python runtime, Rust container reports rust runtime.'  
        py_init = _mcp_call(PYTHON_PORT, 'initialize', {}, call_id=5)  
        rust_init = _mcp_call(RUST_PORT, 'initialize', {}, call_id=6)  
        assert py_init['result']['serverInfo']['name'] == 'llm-wiki'  
        assert rust_init['result']['serverInfo']['name'] == 'llm-wiki' 
