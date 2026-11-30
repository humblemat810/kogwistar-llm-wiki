import asyncio, sys
import httpx
from mcp.client.streamable_http import streamable_http_client
from mcp import ClientSession

async def main():
    url = sys.argv[1]
    expected_tools = int(sys.argv[2]) if len(sys.argv) > 2 else 18
    async with httpx.AsyncClient() as http_client:
        async with streamable_http_client(url, http_client=http_client) as streams:
            read_stream, write_stream = streams[:2]
            async with ClientSession(read_stream, write_stream) as client:
                init = await client.initialize()
                server_info = getattr(init, "serverInfo", None) or getattr(init, "server_info", None)
                if server_info is None or getattr(server_info, "name", None) != "llm-wiki":
                    print("FAIL: serverInfo.name =", getattr(server_info, "name", None))
                    sys.exit(1)
                print("MCP initialize OK: serverInfo.name=llm-wiki")
                tools = await client.list_tools()
                count = len(tools.tools)
                if count != expected_tools:
                    print("FAIL: tools/list count =", count)
                    sys.exit(1)
                print("tools/list OK:", count, "tools")
                print("PASS")

if __name__ == "__main__":
    asyncio.run(main())
