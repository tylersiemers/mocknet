# API

The API is at `http://127.0.0.1:8080/api/v1` and speaks JSON. `/api/v1/openapi.json` describes every request and answer in OpenAPI format. An error is `{"error": "what went wrong"}`. Agents can use the same operations as [MCP tools](mcp.md).

A change is checked in full, then stored, then applied. If any part of it is not possible, nothing changes. Open SSH sessions stay connected and use the new settings from their next command on. Only disabling or deleting a device drops its sessions.

## Devices

| Request | Purpose |
|---|---|
| `GET /devices` | List, with `search`, `profile`, `tag`, `enabled`, `sort`, `descending`, `offset` and `limit` |
| `POST /devices` | Create one |
| `POST /devices/bulk` | Create many |
| `GET /devices/ids` | Only the IDs, with the same filters as the list |
| `PATCH /devices` | Enable, disable or tag many, given their `ids` |
| `POST /devices/delete` | Delete many, given their `ids` |
| `DELETE /devices` | Delete all that match `search`, `profile`, `tag` or `enabled` |
| `GET`, `PATCH`, `DELETE /devices/{id}` | Read, change or delete one |
| `GET`, `PUT`, `POST /devices/{id}/commands` | Read, replace or add custom commands |
| `GET /devices/{id}/effective-commands` | List custom and inherited commands, and which ones another overrides |
| `GET /devices/{id}/activity` | The last 20 logins and commands |
| `POST /devices/{id}/preview` | Show what the device would answer |
| `GET /devices/export` | Export as `format=csv`, `json` or `ansible`, with the same filters as the list |
| `GET /tags` | Tags in use, with how many devices have them |

```sh
API=http://127.0.0.1:8080/api/v1
JSON='content-type: application/json'

# 1,000 devices on the first free ports from 20000, three Cisco for each Nokia.
curl -X POST $API/devices/bulk -H "$JSON" -d '{
  "count": 1000,
  "profiles": { "cisco-ios": 3, "nokia-sros": 1 },
  "hostname": "sw-{site}-{n:05}",
  "placeholders": { "site": ["ams", "fra"] },
  "tags": ["load-test"],
  "credentials": { "username": "admin", "password": "mocknet" }
}'

# A custom command, and what it prints.
curl -X POST $API/devices/1/commands -H "$JSON" \
  -d '{ "match": "show clock", "output": "12:00 on {{ hostname }}" }'
curl -X POST $API/devices/1/preview -H "$JSON" -d '{ "command": "sh clock" }'

# The inventory for the system under test.
curl -o devices.csv "$API/devices/export?format=csv&enabled=true"

curl -X DELETE "$API/devices?tag=load-test"
```

- In [IP mode](ip-mode.md), devices have an `address` to choose instead of a `port`, and `POST /devices/bulk` takes `first_address`. `GET /addressing` tells which mode is active.
- `{n}` in a hostname is the device ID. IDs are never used twice, because serial numbers and host keys derive from them.
- Without `credentials`, a device accepts any login.
- The exports also contain the generated values, such as serial numbers, to compare with what the system under test found.

### Ansible

```sh
pip install ansible ansible-pylibssh   # includes the cisco.ios collection
curl -o inventory.yaml "$API/devices/export?format=ansible&enabled=true"
export ANSIBLE_HOST_KEY_CHECKING=False
ansible cisco_ios -i inventory.yaml -m cisco.ios.ios_command -a "commands='show version'"
```

The inventory has a group for each profile, such as `cisco_ios`, and one for each tag, such as `tag_load_test`. Every host has its address, port and login.

Ansible also has to know the platform. It comes from `ansible_network_os` in the [profile](profiles.md#settings), which child profiles inherit:

| Profile | `ansible_network_os` | Ansible collection |
|---|---|---|
| `cisco-ios` | `cisco.ios.ios` | `cisco.ios` |
| `nokia-sros` | `nokia.sros.md` | `nokia.sros` |
| `mynewos` | not set, since Ansible has no such platform | |

Devices with this setting also get `ansible_connection: ansible.netcommon.network_cli`. For your own profile, name the platform whose Ansible plugin should talk to it.

## Profiles

| Request | Purpose |
|---|---|
| `GET /profiles` | List |
| `POST /profiles` | Create or import |
| `GET`, `PUT`, `DELETE /profiles/{name}` | Read, replace or delete one |
| `GET /profiles/{name}/yaml` | Export |
| `GET /built-in-profiles` | List the profiles that come with this version of MockNet, and whether the stored ones are `unchanged`, `edited`, `replaced` by your own or `missing` |
| `POST /built-in-profiles/{name}/restore` | Drop all changes to a built-in profile, or bring a deleted one back |
| `POST /profiles/preview` | Check an unsaved profile and show what a device of it would answer |

`POST` and `PUT` take JSON or, with `content-type: application/yaml`, a profile as described in [profiles.md](profiles.md). YAML keeps its comments. A change is refused if it would break a device or a child profile.

```sh
curl -X POST $API/profiles -H 'content-type: application/yaml' --data-binary @my-vendor.yaml
```

[Updates of MockNet](profiles.md#built-in-profiles-and-updates) also update the built-in profiles and keep your changes. `origin` in the list tells `built_in`, `edited` and `own` profiles apart.

## Faults

| Request | Purpose |
|---|---|
| `GET`, `POST /faults/policies` | List or create fault policies |
| `GET`, `PUT`, `DELETE /faults/policies/{name}` | Read, replace or delete one |
| `PATCH /faults/policies/{name}/devices` | Apply one to more devices or fewer, as `{"add": [1, 2], "remove": [3]}` |
| `GET /faults/injected` | Count what was injected since the start |
| `POST /faults/restart` | Repeat the random faults from the beginning |

[faults.md](faults.md) explains the settings and how policies combine. `GET /devices/{id}` shows what applies to a device in `faults`.

## Live data

| Request | Purpose |
|---|---|
| `GET /events` | Server-Sent Events: one `update` per second with metrics and at most 50 session events |
| `GET /metrics` | The metrics of the latest update |
| `GET /metrics/history` | The metrics of the last five minutes |
| `GET /commands/top` | Most-used commands |
| `GET`, `DELETE /commands/unmatched` | Commands that got an unknown-command error, or forget them. With `profile` and `command`, forget one |

`http://127.0.0.1:8080/metrics`, without `/api/v1`, has metrics for Prometheus.

All of this starts from zero when MockNet restarts. A response time runs from reading a command until its answer was handed to the connection. The percentiles are estimates from histogram buckets. Lines that a mode accepts silently, such as configuration commands, do not count as unmatched.
