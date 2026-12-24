# MCP server

MockNet has an [MCP](https://modelcontextprotocol.io) server, so that agents can do everything the [REST API](api.md) can. It runs inside MockNet, at `http://127.0.0.1:8080/mcp`, and needs no setup.

## Connect

Claude Code:

```sh
claude mcp add --transport http mocknet http://127.0.0.1:8080/mcp
```

In MockNet's own repository that is not needed: `.mcp.json` already names the server, and Claude Code asks whether to use it.

Most other clients take an entry like this:

```json
{ "mcpServers": { "mocknet": { "type": "http", "url": "http://127.0.0.1:8080/mcp" } } }
```

The transport is Streamable HTTP. A client that can only start local programs needs a bridge between the two. The server speaks MCP 2026-07-28 and the earlier versions with Streamable HTTP. It keeps no sessions, so restarting MockNet does not disconnect anybody.

## Tools

There is one tool for each API operation, named after its `operationId`: `list_devices`, `create_devices`, `preview_device`, `replace_profile`, `create_fault_policy` and so on. They are generated from the API's description and run through the same code, with the same checks and error messages.

- Parameters and the fields of the request body are arguments, side by side.
- `create_profile` and `replace_profile` take the profile as text in `yaml`. JSON works there, too.
- `replace_commands` takes the list as `commands`.
- `watch_events` collects the live events for up to 30 seconds and then returns them, because a tool call has a single answer.
- Unknown arguments are refused, so that a misspelled filter cannot go unnoticed.
- Tools that only read are marked as such, and so are those that change or delete something. Clients can use this to decide when to ask you.

An export of thousands of devices is too long for most agents. Download it from `/api/v1/devices/export` instead.

## Skill

[AGENTS.md](../AGENTS.md) explains to agents how to use MockNet. It is also a skill in the [Agent Skills](https://agentskills.io) format, which agents load when a task calls for it:

- **Over MCP:** the server offers it as `skill://mocknet/SKILL.md`, for clients that support [skills over MCP](https://modelcontextprotocol.io/extensions/skills/overview). Others can read it as a resource.
- **In this repository:** `.claude/skills/mocknet` and `.agents/skills/mocknet` link to it.
- **In all your projects:** copy it, following the links:
  ```sh
  mkdir -p ~/.claude/skills && cp -rL .claude/skills/mocknet ~/.claude/skills/
  ```

On Windows, Git only creates the links if `core.symlinks` is on. The skill over MCP works without them.

## Safety

Like the API, the MCP server has no login. It listens on 127.0.0.1 unless you change `api` in `mocknet.yaml`. Whoever reaches it can change and delete every device.

Web pages from other computers are refused, even if they reach MockNet through your browser.
