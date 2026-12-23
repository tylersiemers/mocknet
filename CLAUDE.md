# MockNet

MockNet simulates up to 10,000 network devices over SSH from a single host. Every response is mock data. It exists to test network inventory and discovery systems at scale: point one at MockNet and see how it behaves with thousands of devices, including slow and broken ones.

To a client, each device must look like a separate, real device with its own address, hostname, serial number, prompt, and command output.

## Scope

In scope:
- SSH server simulating 1 to 10,000 devices at once
- Vendor profiles (Cisco, Nokia, or user-invented ones such as "mynewos"), created and edited by the user
- Per-device custom commands layered on top of the profile
- Web UI to manage profiles and devices and to watch live activity
- Fault and latency injection
- A load-test client to prove the scale targets

Out of scope unless I ask:
- Real protocol behavior (routing, forwarding, neighbor state)
- Configuration changes that persist or alter later output
- SNMP, NETCONF, RESTCONF, gNMI, Telnet
- Multi-user accounts, clustering, or cloud deployment

## Stack

- **Backend:** Rust (stable), `tokio`, `russh` for SSH, `axum` for the API, `sqlx` with SQLite for storage, `minijinja` for output templates, `tracing` for logs
- **Frontend:** Next.js (App Router), TypeScript in strict mode, Tailwind, TanStack Query, and TanStack Table with row virtualization
- **API contract:** the backend generates an OpenAPI spec; the frontend's TypeScript types are generated from it, never handwritten

Check current crate and package docs before using an API. Do not rely on memory for `russh` in particular.

```
mocknet/
  crates/
    mocknet-core/     # profiles, devices, command resolution, rendering; no network or database code
    mocknet-ssh/      # SSH listeners, sessions, shell behavior
    mocknet-api/      # REST, live events, storage
    mocknet-server/   # binary that wires everything together
    mocknet-bench/    # load-test client
  profiles/           # built-in profiles as YAML
  web/                # Next.js app
```

## Core concepts

### Profile
A reusable vendor template. It defines:
- Name, vendor, OS, and an optional parent profile to extend
- Prompt for each mode (for example user, privileged, config) and the commands that move between modes
- Login banner, unknown-command error text, and paging behavior
- Commands: what the client sends, and the mock output to return
- Default variables and how per-device values are generated

Profiles are data. Adding a new vendor must never require a Rust change. Profiles can be imported and exported as YAML.

```yaml
name: cisco-ios
vendor: Cisco
os: IOS
initial_mode: privileged
modes:
  user:       { prompt: "{{ hostname }}>" }
  privileged: { prompt: "{{ hostname }}#" }
  config:     { prompt: "{{ hostname }}(config)#" }
transitions:
  - { from: user,       command: enable,             to: privileged }
  - { from: privileged, command: disable,            to: user }
  - { from: privileged, command: configure terminal, to: config }
  - { from: config,     command: end,                to: privileged }
paging:
  prompt: " --More-- "
  default_lines: 24
  disable_commands: ["terminal length 0"]
unknown_command: "% Invalid input detected at '^' marker."
variables:
  version: "15.2(7)E3"
  model: "WS-C2960X-48FPD-L"
  serial: { generate: "FOC####@@@@" }   # '#' = digit, '@' = uppercase letter or digit
commands:
  - match: show version
    output: |
      Cisco IOS Software, C2960X Software, Version {{ version }}, RELEASE SOFTWARE (fc3)
      {{ hostname }} uptime is 12 weeks, 3 days, 4 hours, 11 minutes
      Processor board ID {{ serial }}
      Model number                    : {{ model }}
  - match: show inventory
    output: |
      NAME: "1", DESCR: "{{ model }}"
      PID: {{ model }}  , VID: V02  , SN: {{ serial }}
```

This shows the intended shape. Improve the schema if you find a problem, but tell me what changed and why.

### Device
An instance of a profile: a unique ID, hostname, address, profile, credentials, variable overrides, custom commands, and an optional fault policy. Devices have an enabled state and can be tagged.

### Custom commands
Any device can add its own command and output pairs without affecting the profile or other devices. If a custom command matches one in the profile, the device's version wins.

### Command resolution
Resolve in this order; the first match wins:
1. Device custom commands
2. The device's profile
3. Parent profiles, nearest first
4. Session built-ins (`exit`, paging control, mode transitions)
5. The profile's unknown-command error

Within one level, exact matches beat unambiguous abbreviations (`sh ver`), which beat regex matches. Trim and collapse whitespace before matching. A command may be limited to specific modes. When a command contains an output pipe, support `| include`, `| exclude`, `| begin`, and `| section` for profiles that enable them.

### Output rendering
- Output is a template by default. Commands can set `raw: true` to skip templating, because real CLI output can contain `{{` or `{%`.
- A template error must be caught when the profile is saved, not during an SSH session.
- Generated values are deterministic: the same seed and device ID always give the same serial number, MAC addresses, and so on, across restarts. They must be unique across the fleet, since inventory systems often use them as keys.

## Device addressing

An inventory system must be able to reach each device separately. Support two modes:

- **Port mode (default):** one IP, one port per device, starting at 20000. Works anywhere, including macOS and Docker.
- **IP mode (Linux):** one IP per device, all on the same port. Route a whole subnet to the host with `ip route add local <cidr> dev lo`, bind a single wildcard listener, and identify the device by the connection's local address. Do not open 10,000 listeners in this mode. Use this for systems that assume port 22 or identify devices by IP.

Put address-to-device lookup behind one interface so the session code does not know which mode is active.

## SSH behavior

- Support both interactive shell (with PTY) and `exec` requests. Automation libraries use both.
- Support password, keyboard-interactive, and public key authentication, with an "accept any credentials" option.
- Echo input, handle backspace, Ctrl-C, and both CR and LF line endings, and use CRLF in output. Prompt-matching libraries break when these are wrong.
- Give each device a stable host key derived from the seed and device ID. Do not store 10,000 keys.
- Offer modern algorithms by default, with an opt-in legacy set for older clients.
- Must work with OpenSSH, Netmiko, Scrapli, and Paramiko. Cover Netmiko and Scrapli with automated tests.

## Scale requirements

Treat these as acceptance criteria, measured on an 8-core, 16 GB Linux machine with `mocknet-bench`:

| Target | Goal |
|---|---|
| Devices defined and reachable | 10,000 |
| Concurrent open SSH sessions | 10,000 |
| Server memory with 10,000 idle sessions | under 2 GB |
| Command response time at 5,000 active sessions, no injected delay | p99 under 50 ms |
| Server startup with 10,000 devices | under 5 seconds |
| Creating 10,000 devices through the API | under 10 seconds |

These are initial goals, not measured facts. If one proves unrealistic, show me the numbers and propose a new one.

Design rules that follow from this:
- One lightweight async task per session. Never an OS thread or process per device.
- Devices share parsed profiles and compiled templates through `Arc`. A device holds only its own differences.
- No database access on the command path. Serve from memory; load at startup and update on change.
- SSH handshakes are CPU-heavy, so a connection storm must queue gracefully. Make the concurrent handshake limit configurable.
- Check the file descriptor limit at startup. If it is too low for the configured fleet, say so clearly and explain how to raise it.
- Bound every buffer and queue. A slow client must not grow server memory.
- Profile and device edits apply to new commands without a restart and without dropping sessions.

## Fault and latency injection

Configurable for the whole fleet, by tag, or per device:
- Response delay: fixed, or random within a range
- Slow output, sent in small chunks
- Authentication failure rate
- Connection refused, or accepted and then left hanging
- Session dropped partway through output
- Limit on concurrent sessions per device, as real devices have

Random faults must be reproducible from a seed.

## API

REST under `/api/v1`:
- Create, read, update, delete, import, and export for profiles
- Create, read, update, delete for devices, with pagination, filtering, and search done on the server
- Bulk device creation: count, profile (or a weighted mix of profiles), hostname pattern such as `sw-{site}-{n:05}`, starting address, and tags
- Custom commands per device
- Command preview: given a device and a command, return the exact output and which level it resolved from
- Export the device list as CSV, JSON, and Ansible inventory, to load into the system under test
- Fault policies
- Live metrics and session events over Server-Sent Events, aggregated so 10,000 devices cannot flood the browser
- Prometheus metrics at `/metrics`

## Web UI

- **Dashboard:** active sessions, connections per second, commands per second, response times, authentication failures, most-used commands, and unmatched commands. Unmatched commands matter most: they show which mock data is missing.
- **Devices:** virtualized table that stays smooth at 10,000 rows, with search, filters, bulk actions, and a bulk-create form
- **Device detail:** connection details with a copyable SSH command, variables, custom commands, inherited profile commands with overrides marked, and recent activity
- **Profiles:** list and editor for prompts, modes, variables, and commands, with a multi-line output editor and live preview against a sample device
- **Faults:** create policies and apply them to the fleet, tags, or devices

From an unmatched command, one click should let the user add it to the profile or to that device.

## Safety

- Client input is only matched against mock data. Never pass it to a shell or execute it.
- Bind SSH and the API to `127.0.0.1` by default. Listening on other interfaces requires explicit configuration.
- Mock credentials are fake by design, but do not log passwords that clients send.
- Built-in profiles use invented data: no real serial numbers, customer names, or public IPs. Use documentation or private address ranges.

## Engineering standards

- Keep `cargo fmt`, `cargo clippy -- -D warnings`, `cargo test`, and the frontend's lint, type check, and tests passing.
- No `unwrap()` or `expect()` outside tests and startup. One bad session must never affect another.
- Test command resolution and rendering heavily in `mocknet-core`; test SSH with a real client against a running server.
- Back performance claims with `mocknet-bench` output.
- Prefer simple code. Do not add abstractions for features that are out of scope.

## Milestones

Work on one at a time. Finish, demonstrate, and stop for my review before starting the next.

1. **One device:** load a YAML profile and serve one Cisco device in port mode. OpenSSH and Netmiko can both log in and run `show version`.
2. **Command engine:** inheritance, custom commands, abbreviations, modes, paging, pipes, and generated variables. Add Nokia SR OS and "mynewos" profiles, with no vendor-specific Rust code.
3. **Scale:** 10,000 devices in port mode, plus `mocknet-bench` and a first set of measurements against the targets.
4. **API and storage:** everything in the API section except fault policies, with live reload.
5. **Web UI:** dashboard, devices, and profiles.
6. **Faults and IP mode:** fault injection with its API and UI, IP mode on Linux, and Docker packaging.

## How to work with me

- Start with milestone 1. First give me a short plan and any questions that would change the design, then wait for my go-ahead.
- Make routine decisions yourself and mention them. Ask before adding a major dependency, changing the scope, or changing the profile format after milestone 2.
- When you finish something, tell me how to run it and what you did not test.
