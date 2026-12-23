# MockNet

Simulates network devices over SSH for testing inventory and discovery systems. All output is mock data. See [CLAUDE.md](CLAUDE.md) for the full specification.

**Status:** milestone 1. The server loads YAML profiles and serves the devices listed in `mocknet.yaml`, each on its own port. Commands must be typed in full.

## Run

Needs stable Rust 1.89 or later.

```sh
cargo run --release -p mocknet-server            # reads ./mocknet.yaml
ssh -p 20000 admin@127.0.0.1                     # password: mocknet
ssh -p 20000 admin@127.0.0.1 "show version"
```

Pass another configuration file as the only argument. Set `RUST_LOG=mocknet_ssh=debug` for more logging.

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

- A Paramiko login that is refused a key and then tries a password on the same connection times out, because `russh` 0.67 does not answer Paramiko's repeated service request. Password-only logins work. One client test records this as an expected failure.
- `transitions`, `paging.prompt` and `paging.default_lines` in a profile are checked but have no effect until milestone 2.
