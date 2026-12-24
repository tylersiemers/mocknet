# MockNet

Simulates network devices over SSH for testing inventory and discovery systems. All output is mock data. See [CLAUDE.md](CLAUDE.md) for the full specification.

**Status:** milestone 3. The server loads YAML profiles and serves the devices listed in `mocknet.yaml`, each on its own port, with modes, abbreviations, paging, output pipes, profile inheritance and per-device commands. [docs/profiles.md](docs/profiles.md) explains how to write a profile. It serves 10,000 devices and as many sessions; [docs/scale.md](docs/scale.md) has the measurements.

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

Pass another configuration file as the only argument. Set `RUST_LOG=mocknet_ssh=debug` for more logging, including successful logins.

For many similar devices, use a `bulk` section instead of listing them. [mocknet-10k.yaml](mocknet-10k.yaml) defines 10,000 devices this way.

MockNet listens on `127.0.0.1` unless `listen` in the configuration file says otherwise.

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
