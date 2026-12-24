"""An agent's work through MCP, with the official MCP client and real SSH."""

import asyncio
import json

import pytest
from conftest import PASSWORD, USERNAME, Target, free_ports
from mcp import Client


@pytest.mark.parametrize("mode", ["auto", "legacy"])
def test_an_agent_fills_in_missing_output(server, terminal, mode):
    """`legacy` is how clients connected before MCP 2026-07-28."""
    [port] = free_ports(1)
    hostname = f"mcp-{mode}"
    prompt = f"{hostname}#"

    async def work():
        async with Client(f"http://127.0.0.1:{server.api}/mcp", mode=mode) as client:

            async def call(tool, **arguments):
                result = await client.call_tool(tool, arguments)
                text = result.content[0].text
                assert not result.is_error, text
                return text

            tools = await client.list_tools()
            assert "create_device" in [tool.name for tool in tools.tools]
            created = await call(
                "create_device",
                hostname=hostname,
                profile="cisco-ios",
                port=port,
                credentials={"username": USERNAME, "password": PASSWORD},
            )
            device = json.loads(created)["id"]
            with terminal(Target(port, hostname), rows=0) as shell:
                shell.until(prompt)
                shell.send(f"show {mode}\r", prompt)
                missing = json.loads(await call("list_unmatched_commands", limit=1000))
                assert f"show {mode}" in [entry["command"] for entry in missing]

                command = {"match": f"show {mode}", "output": "from {{ hostname }}"}
                await call("add_command", id=device, **command)
                assert f"from {hostname}" in shell.send(f"show {mode}\r", prompt)
            await call("delete_device", id=device)
            failed = await client.call_tool("read_device", {"id": device})
            assert failed.is_error

            guide = await client.read_resource("skill://mocknet/SKILL.md")
            assert "name: mocknet" in guide.contents[0].text

    asyncio.run(work())
