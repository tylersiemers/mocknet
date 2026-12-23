"""Starts a real MockNet server for the client tests."""

import os
import socket
import subprocess
import time
from dataclasses import dataclass
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
SERVER = Path(
    os.environ.get("MOCKNET_SERVER", ROOT / "target" / "debug" / "mocknet-server")
)

USERNAME = "admin"
PASSWORD = "mocknet-test-password"


@dataclass
class Target:
    port: int
    hostname: str


@dataclass
class Running:
    strict: Target  # requires USERNAME and PASSWORD
    open: Target  # accepts any credentials
    config: Path
    log: Path


def free_ports(count):
    sockets = [socket.create_server(("127.0.0.1", 0)) for _ in range(count)]
    ports = [s.getsockname()[1] for s in sockets]
    for s in sockets:
        s.close()
    return ports


def start(config, log):
    with log.open("ab") as output:
        return subprocess.Popen([SERVER, config], stderr=output)


def wait_until_ready(process, ports):
    deadline = time.monotonic() + 10
    for port in ports:
        while True:
            assert process.poll() is None, "the server exited during startup"
            try:
                socket.create_connection(("127.0.0.1", port), timeout=1).close()
                break
            except OSError:
                assert time.monotonic() < deadline, "the server did not start"
                time.sleep(0.05)


@pytest.fixture(scope="session")
def server(tmp_path_factory):
    folder = tmp_path_factory.mktemp("mocknet")
    strict, any_credentials = free_ports(2)
    config = folder / "mocknet.yaml"
    config.write_text(
        f"""
seed: 1
profiles: {ROOT / "profiles"}
devices:
  - id: 1
    hostname: sw-strict
    port: {strict}
    profile: cisco-ios
    credentials: {{ username: {USERNAME}, password: {PASSWORD} }}
  - id: 2
    hostname: sw-open
    port: {any_credentials}
    profile: cisco-ios
    credentials: accept-any
"""
    )
    log = folder / "server.log"
    process = start(config, log)
    try:
        wait_until_ready(process, [strict, any_credentials])
        yield Running(
            strict=Target(strict, "sw-strict"),
            open=Target(any_credentials, "sw-open"),
            config=config,
            log=log,
        )
    finally:
        process.terminate()
        process.wait(timeout=10)
