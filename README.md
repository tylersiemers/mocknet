# MockNet

MockNet simulates up to 10,000 network devices over SSH on one computer. Use it to test inventory, discovery and automation tools against a large network without owning one.

To an SSH client, each device looks like a separate machine with its own address, hostname, serial number, host key, prompt and command output. All of it is mock data.

![The MockNet dashboard: live load, and the commands that no mock data covers](docs/images/dashboard.png)

- **Any vendor:** a device type is a YAML [profile](docs/profiles.md), not code. Cisco IOS, Nokia SR OS and an invented vendor, mynewos, are included as examples, each with a small set of commands to build on.
- **Realistic sessions:** interactive shells and single commands, modes such as `enable` and `configure terminal`, paging, abbreviations such as `sh ver`, and output pipes such as `| include`.
- **Broken devices on purpose:** [faults](docs/faults.md) add delays, slow output, failed logins, refused connections and dropped sessions. Random faults can be repeated exactly.
- **Finds the gaps:** the dashboard lists every command that your tool sent and MockNet had no output for, with buttons to add it.
- **Three ways to control it:** a web UI, a [REST API](docs/api.md), and an [MCP server](docs/mcp.md) for AI agents. Changes apply at once, without dropping sessions.
- **Two ways to reach devices:** one port per device, or on Linux [one IP address per device](docs/ip-mode.md).

MockNet does not forward traffic or run routing protocols, and it has no SNMP, NETCONF or Telnet. It answers commands over SSH, nothing more.

## Quick start

You need [Docker](https://docs.docker.com/get-started/get-docker/), nothing else.

```sh
docker run --rm -it --name mocknet \
  -p 127.0.0.1:8080:8080 -p 127.0.0.1:20000-20099:20000-20099 \
  -v mocknet-data:/data ghcr.io/tylersiemers/mocknet
```

Then open the web UI at <http://127.0.0.1:8080>, or log in to a simulated Cisco switch from another terminal. The password is `mocknet`:

```sh
ssh -p 20000 admin@127.0.0.1 "show version"
```

```
Cisco IOS Software, C2960X Software, Version 15.2(7)E3, RELEASE SOFTWARE (fc3)
dev-00001 uptime is 12 weeks, 3 days, 4 hours, 11 minutes
Processor board ID FOC1489J3Y9
Model number                    : WS-C2960X-48FPD-L
```

Leave out `"show version"` for an interactive session; `exit` ends it. Ten devices are running on the ports 20000 to 20009, all with the same password. Two of the others to try:

| Port | Device | Try | Log out with |
|---|---|---|---|
| 20003 | mynewos, the invented vendor | `display system` | `bye` |
| 20004 | Nokia SR OS | `show version` | `logout` |

Ctrl-C stops MockNet. Your devices and profiles are kept for the next start; `docker volume rm mocknet-data` deletes them. To update, run `docker pull ghcr.io/tylersiemers/mocknet`. [docs/docker.md](docs/docker.md) has more, such as Docker Compose and using your own configuration. To run MockNet without Docker, [build it from source](#build-from-source).

### Create more devices

In the web UI, open **Devices** and create as many as you like. Or use the API, here for 80 devices, three Cisco for each Nokia:

```sh
curl http://127.0.0.1:8080/api/v1/devices/bulk -H 'content-type: application/json' -d '{
  "count": 80,
  "profiles": { "cisco-ios": 3, "nokia-sros": 1 },
  "hostname": "sw-{n:05}",
  "tags": ["lab"]
}'
```

These devices accept any username and password. Export the list for the tool you are testing, as CSV, JSON or an Ansible inventory:

```sh
curl "http://127.0.0.1:8080/api/v1/devices/export?format=csv"
```

The command above opens 100 ports, enough for 100 devices. [docs/docker.md](docs/docker.md#port-mode) shows how to open more, and what to use for thousands.

### Connect an AI agent

Agents can do everything the API can. In Claude Code, for example:

```sh
claude mcp add --transport http mocknet http://127.0.0.1:8080/mcp
```

[docs/mcp.md](docs/mcp.md) covers other clients. [AGENTS.md](AGENTS.md) tells agents how to use MockNet.

### Add your vendor

MockNet gets better with every vendor that people add, and you do not have to write the YAML yourself. Connect your agent and ask it:

> Write a MockNet profile for Arista EOS that my inventory tool can work with, and open a pull request.

[CONTRIBUTING.md](CONTRIBUTING.md) has the steps, for agents and people. If you would rather have somebody else write it, [request a vendor](https://github.com/tylersiemers/mocknet/issues/new?template=vendor.yml). The [profiles](profiles) folder shows which ones are there.

## Safety

By default only your own computer can reach MockNet. The web UI, the API and the MCP server have **no login**, so think before you open them to a network. What clients type is only compared with mock data and never executed.

## Build from source

To run MockNet without Docker, clone this repository. You need stable [Rust](https://rustup.rs) 1.89 or later and, for the web UI, [Node.js](https://nodejs.org) 22.12 or later.

```sh
(cd web && npm ci && npm run build)       # optional: the web UI; again after each update
cargo run --release -p mocknet-server
```

This starts the four devices in [mocknet.yaml](mocknet.yaml), on the ports 20000 to 20003 and with the password `mocknet`. There is no limit of 100 ports here. To start with 10,000 devices, run `cargo run --release -p mocknet-server mocknet-10k.yaml`. That needs a high limit on open files, and MockNet says so at startup if yours is too low.

## Configuration

Built from source, MockNet reads `mocknet.yaml`, or the file you name as its only argument. In Docker, it reads [docker/mocknet.yaml](docker/mocknet.yaml), and [docs/docker.md](docs/docker.md#port-mode) shows how to use your own.

On the first start, it fills a database with the devices in the configuration file. From then on the database counts, and editing those devices in the file changes nothing. The built-in profiles in `profiles/` are different: each start [brings them up to date](docs/profiles.md#built-in-profiles-and-updates) and keeps what you changed. To start over, stop MockNet and delete the database. With `docker run` that is the volume `mocknet-data`, with Compose `docker compose down -v` deletes it, and without Docker it is the files `mocknet.db`, `mocknet.db-wal` and `mocknet.db-shm`.

| Setting | Meaning |
|---|---|
| `seed` | Every generated value and host key derives from it. |
| `listen` | IP address of the devices in port mode. Default `127.0.0.1`. |
| `ip_mode` | Gives every device its own address instead, for example `{ network: 10.50.0.0/16, port: 22 }`. See [docs/ip-mode.md](docs/ip-mode.md). |
| `api` | Address and port of the web UI, the API and the MCP server. Default `127.0.0.1:8080`. None of them has a login. |
| `web` | Folder of the built web UI. Default `web/out`. |
| `advertise` | IP address of the devices in the web UI and in exports, if it is not `listen`. |
| `database` | Default: the configuration file's name, ending in `.db`. |
| `max_concurrent_handshakes` | See [docs/scale.md](docs/scale.md#connection-storms). Default 256. |
| `profiles` | Folder of the built-in profiles. |
| `devices`, `bulk`, `fault_policies` | What a new database starts with. |

For many similar devices, use a `bulk` section instead of listing them, as [mocknet-10k.yaml](mocknet-10k.yaml) does. Set `RUST_LOG=mocknet_ssh=debug` for more logging, including successful logins.

## How well it works

On a 4-core, 16 GB Linux virtual machine that also ran the test client, MockNet held 10,000 SSH sessions to 10,000 devices in 0.4 GB of memory. With 5,000 of them sending a command every second, 99 % of the answers arrived within 3 ms. [docs/scale.md](docs/scale.md) has the method and all results.

Automated tests log in with OpenSSH, Paramiko, Netmiko and Scrapli on Linux. The Docker image is built and tried on Intel/AMD and ARM Linux machines after every change. Not tested so far:

- Comparison with real Cisco or Nokia devices
- Windows, and macOS without Docker (the Docker image was tried by hand on a Mac: logins, commands, faults and the web UI work)
- The web UI in Safari and Firefox (it was tested in Chromium)
- Ansible with Nokia devices (it was tried with Cisco devices only)

### Known limitations

- Configuration commands are accepted but change nothing.
- `enable` never asks for a password.
- Tab completion and `?` help are not simulated.
- A session that is idle for 10 minutes is closed.
- Paging counts lines of output, not rows after wrapping.
- The Nokia profile simulates the MD-CLI, and only its root context.

## Development

[CLAUDE.md](CLAUDE.md) is the original specification, with the design rules and what is out of scope. [CONTRIBUTING.md](CONTRIBUTING.md) says how to add a vendor and what mock output may be added. GitHub runs these checks on every pull request, except the browser tests.

Run these checks after a change:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test

# Real clients against a running server; needs OpenSSH and Python 3.10 or later.
cargo build
python3 -m venv .venv
.venv/bin/pip install -r tests/clients/requirements.txt
.venv/bin/pytest tests/clients

# The web UI, in web/. The browser tests need `cargo build`, `npm run build`
# and OpenSSH.
npm run lint
npm run typecheck
npm test
npx playwright install chromium                  # once
npm run e2e
```

### Work on the web UI

Start MockNet, then run `npm run dev` in `web/` and open <http://localhost:3000>. It passes API requests on to `http://127.0.0.1:8080`, or to the address in `MOCKNET_API`.

After a change to the API, `npm run types` writes `web/openapi.json` and the TypeScript types that are generated from it. A Rust test fails until that is done.

## License

MockNet is available under the [MIT License](LICENSE).

`vendor/russh` is a copy of the [russh](https://github.com/Eugeny/russh) SSH library with one fix. It is not covered by that license but by its own, the [Apache License 2.0](vendor/russh/LICENSE). [vendor/README.md](vendor/README.md) says what was changed.

Cisco, Nokia and other product names belong to their owners. MockNet is not affiliated with them.
