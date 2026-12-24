---
name: mocknet
description: Run and control MockNet, which simulates up to 10,000 network devices over SSH with mock output. Use it to create or change simulated devices, write vendor profiles and contribute them, add missing command output, inject delays and faults, or test an inventory, discovery or automation tool against a fake network, through MockNet's MCP tools or REST API.
---

# MockNet

MockNet simulates network devices over SSH. Each device has its own address, hostname, serial number, prompt and command output, and all of it is made up. Use it as the network that an inventory, discovery or automation tool is tested against.

- A **profile** is a vendor template in YAML: prompts, modes, variables and commands with their output. It can extend another profile.
- A **device** is an instance of a profile, with its own variables and custom commands on top.
- A **fault policy** makes devices slow or unreliable. It applies to the fleet, to tags or to single devices.

## Connect

MockNet has to be running. In its repository, `docker compose up` starts it. `README.md` has a `docker run` command that needs no repository. Without Docker, `cargo run --release -p mocknet-server` does, which needs Rust. With Docker, clients on the computer reach only the ports 20000 to 20099 unless `MOCKNET_PORTS` says otherwise; see `docs/docker.md` in the repository.

- **MCP:** `http://127.0.0.1:8080/mcp` (Streamable HTTP). In Claude Code: `claude mcp add --transport http mocknet http://127.0.0.1:8080/mcp`. For other clients, see [docs/mcp.md](docs/mcp.md).
- **REST:** `http://127.0.0.1:8080/api/v1`, described in `/api/v1/openapi.json` and [docs/api.md](docs/api.md).

Both do the same. The MCP tools are named after the API's operation IDs. Prefer the tools if you have them. The names below are tools.

## Common tasks

**Look around.** `list_devices` and `list_profiles` first, then `read_device`. `address` and `port` are where SSH clients connect. `list_devices` returns 100 devices unless you set `limit`, so narrow it with `search`, `tag` or `profile`.

**Create a fleet.** `create_devices` takes `count`, a mix of `profiles` such as `{"cisco-ios": 3, "nokia-sros": 1}`, and a `hostname` pattern such as `sw-{n:05}`. Always set `tags`, so that you can find and delete exactly these devices later. Without `credentials`, devices accept any login.

**See what a device answers.** `preview_device` returns the exact output and where it came from, without SSH. `level: unknown` means that no mock data matches. To test the whole path, use a real client: `ssh -p <port> <username>@<address> "show version"`.

**Fill in missing output.** After the system under test has run:

1. `list_unmatched_commands` shows what it asked for and did not get.
2. For one device, use `add_command`. For a vendor, get the YAML with `export_profile`, add the command, and send all of it back with `replace_profile`.
3. Check with `preview_device`, then remove the entry with `clear_unmatched_commands`.

**Undo changes to a built-in profile.** `list_profiles` shows them with the origin `edited`. `restore_built_in_profile` drops all of the user's changes to one, so ask first. Updates of MockNet keep these changes.

**Add a vendor.** Start from `export_profile` of a similar one. Try the draft with `preview_profile`, which saves nothing, then `create_profile`. The format is in [docs/profiles.md](docs/profiles.md). A new vendor never needs a Rust change.

**Contribute a vendor or a command.** Profiles that others can use are welcome in MockNet itself, as a pull request to <https://github.com/tylersiemers/mocknet>. When the user asks for that, follow [CONTRIBUTING.md](CONTRIBUTING.md) from step 1. When you have written a profile for the user's own MockNet, you may offer it once. A pull request is public and carries the user's name: show them the profile, and open it only after they agree. Leave out everything that comes from their real network.

**Make devices misbehave.** `create_fault_policy`, for example with `{"name": "slow lab", "tags": ["lab"], "faults": {"delay": {"min_ms": 200, "max_ms": 2000}}}`. `restart_faults` repeats the same random faults for a second run. Delete the policy afterwards. See [docs/faults.md](docs/faults.md).

**Give the inventory to the system under test.** `export_devices` with `format` set to `csv`, `json` or `ansible`. It includes the generated serial numbers, so that you can compare them with what the system found.

**Watch a test.** `read_metrics` for the load right now, `watch_events` for sessions over some seconds, and `read_device_activity` for one device.

## Rules

- `update_device` replaces `tags`, `variables` and `commands` as a whole. To add one command, use `add_command`; to add a tag, `update_devices` with `add_tags`.
- Output is a template: `{{ hostname }}` is filled in. Set `raw: true` for text that contains `{{` or `{%` itself.
- Changes are saved and apply at once, to open sessions as well. There is no undo. Before you delete or replace something that you did not create, make sure that the user wants it.
- `delete_matching_devices` deletes everything that matches. Check with `list_devices` and the same filter first.
- Use invented data only: no real serial numbers, customer names, public IP addresses or passwords.
- The API and the MCP server have no login and listen on 127.0.0.1. Do not open them to a network unless the user asks for it.

## Work on MockNet's code

This part is only for changes to MockNet itself, in its repository. `CLAUDE.md` is the specification and holds the working rules; read it first. `README.md` lists the checks to run.

- Tools come from the API: a new route in `crates/mocknet-api/src/http` with an `operation_id` is a new MCP tool. A test fails until it is covered, and until `npm run types` in `web/` has updated the generated types.
- `CONTRIBUTING.md` has the rules for built-in profiles. `cargo run -p mocknet-server -- check-profiles` checks them.
- This file is also the skill `mocknet`. `.claude/skills/mocknet` and `.agents/skills/mocknet` link to it, and the MCP server serves it, so edit only this file.
