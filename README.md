# MockNet

Simulates network devices over SSH for testing inventory and discovery systems. All output is mock data. See [CLAUDE.md](CLAUDE.md) for the full specification.

**Status:** milestone 4. MockNet serves up to 10,000 devices, each on its own port. Profiles and devices are kept in a SQLite database and can be changed through a REST API while clients are connected. There is no web UI yet.

- [docs/api.md](docs/api.md): the API, with examples
- [docs/profiles.md](docs/profiles.md): how to write a profile
- [docs/scale.md](docs/scale.md): measurements

## Run

Needs stable Rust 1.89 or later.

```sh
cargo run --release -p mocknet-server            # reads ./mocknet.yaml
ssh -p 20000 admin@127.0.0.1                     # password: mocknet
ssh -p 20000 admin@127.0.0.1 "show version"
ssh -p 20001 admin@127.0.0.1                     # Nokia SR OS
ssh -p 20002 admin@127.0.0.1                     # mynewos, an invented vendor
ssh -p 20003 admin@127.0.0.1                     # mynewos-edge, with custom commands
```

The API is at `http://127.0.0.1:8080/api/v1`:

```sh
curl http://127.0.0.1:8080/api/v1/devices
```

On the first start, MockNet fills the database `mocknet.db` with the profiles in `profiles/` and the devices in `mocknet.yaml`. From then on the database counts, and editing those files changes nothing. To start over, stop MockNet and delete `mocknet.db`, `mocknet.db-wal` and `mocknet.db-shm`.

Pass another configuration file as the only argument. Set `RUST_LOG=mocknet_ssh=debug` for more logging, including successful logins.

For many similar devices, use a `bulk` section instead of listing them. [mocknet-10k.yaml](mocknet-10k.yaml) defines 10,000 devices this way.

| Setting | Meaning |
|---|---|
| `seed` | Every generated value and host key derives from it. |
| `listen` | IP address of the devices. Default `127.0.0.1`. |
| `api` | Address and port of the API. Default `127.0.0.1:8080`. The API has no login, so think before opening it to a network. |
| `advertise` | IP address of the devices in exports, if it is not `listen`. |
| `database` | Default: the configuration file's name, ending in `.db`. |
| `max_concurrent_handshakes` | See [docs/scale.md](docs/scale.md#connection-storms). Default 256. |
| `profiles`, `devices`, `bulk` | What a new database starts with. |

## Test

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test

# Real clients against a running server; needs OpenSSH and Python 3.10 or later.
cargo build
python3 -m venv .venv
.venv/bin/pip install -r tests/clients/requirements.txt
.venv/bin/pytest tests/clients
```

## Known limitations

- Configuration commands are accepted but change nothing.
- `enable` never asks for a password.
- Tab completion and `?` help are not simulated.
- A session that is idle for 10 minutes is closed.
- Paging counts lines of output, not rows after wrapping.
- The Nokia profile simulates the MD-CLI, and only its root context.
