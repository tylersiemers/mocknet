"""Starts a real MockNet server for the client tests."""

import os
import socket
import subprocess
import time
from dataclasses import dataclass
from pathlib import Path

import paramiko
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
    nokia: Target
    mynewos: Target
    edge: Target  # extends mynewos, with custom commands
    config: Path
    log: Path
    api: int  # port

    def targets(self):
        return (self.strict, self.open, self.nokia, self.mynewos, self.edge)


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


class Terminal:
    """A Paramiko shell, for tests that care about every byte."""

    def __init__(self, target, rows):
        self.client = paramiko.SSHClient()
        self.client.set_missing_host_key_policy(paramiko.AutoAddPolicy())
        self.client.connect(
            "127.0.0.1",
            target.port,
            USERNAME,
            PASSWORD,
            look_for_keys=False,
            allow_agent=False,
        )
        self.channel = self.client.invoke_shell(width=80, height=rows)
        self.channel.settimeout(5)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.client.close()

    def until(self, ending):
        """Reads until the output ends in `ending`, a string or several."""
        text = ""
        while not text.endswith(ending):
            data = self.channel.recv(65536)
            assert data, f"the session ended after {text!r}"
            text += data.decode()
        return text

    def send(self, text, ending):
        self.channel.sendall(text.encode())
        return self.until(ending)


@pytest.fixture
def terminal():
    return Terminal


@pytest.fixture(scope="session")
def server(tmp_path_factory):
    folder = tmp_path_factory.mktemp("mocknet")
    strict, any_credentials, nokia, mynewos, edge = ports = free_ports(5)
    [api] = free_ports(1)
    config = folder / "mocknet.yaml"
    config.write_text(
        f"""
seed: 1
profiles: {ROOT / "profiles"}
api: 127.0.0.1:{api}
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
  - id: 3
    hostname: pe-1
    port: {nokia}
    profile: nokia-sros
    credentials: {{ username: {USERNAME}, password: {PASSWORD} }}
  - id: 4
    hostname: new-1
    port: {mynewos}
    profile: mynewos
    credentials: {{ username: {USERNAME}, password: {PASSWORD} }}
  - id: 5
    hostname: edge-1
    port: {edge}
    profile: mynewos-edge
    credentials: {{ username: {USERNAME}, password: {PASSWORD} }}
    variables: {{ version: "9.9" }}
    commands:
      - match: display tunnels
        output: "none on {{{{ hostname }}}}"
"""
    )
    log = folder / "server.log"
    process = start(config, log)
    try:
        wait_until_ready(process, ports)
        yield Running(
            strict=Target(strict, "sw-strict"),
            open=Target(any_credentials, "sw-open"),
            nokia=Target(nokia, "pe-1"),
            mynewos=Target(mynewos, "new-1"),
            edge=Target(edge, "edge-1"),
            config=config,
            log=log,
            api=api,
        )
    finally:
        process.terminate()
        process.wait(timeout=10)
