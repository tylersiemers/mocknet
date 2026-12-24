"""A larger fleet, connection storms and the open file limit."""

import contextlib
import os
import resource
import socket
import subprocess
import time
from pathlib import Path

import paramiko
import pytest
from conftest import PASSWORD, ROOT, SERVER, USERNAME, free_ports, wait_until_ready

BENCH = Path(os.environ.get("MOCKNET_BENCH", SERVER.with_name("mocknet-bench")))


def port_range(count):
    """The first of `count` consecutive free ports."""
    for first in range(20000, 32000, count):
        with contextlib.suppress(OSError), contextlib.ExitStack() as stack:
            for port in range(first, first + count):
                stack.enter_context(socket.create_server(("127.0.0.1", port)))
            return first
    pytest.fail(f"found no {count} consecutive free ports")


def write_config(folder, count, first_port, handshakes=256):
    config = folder / "mocknet.yaml"
    [api] = free_ports(1)
    config.write_text(
        f"""
seed: 1
profiles: {ROOT / "profiles"}
api: 127.0.0.1:{api}
max_concurrent_handshakes: {handshakes}
bulk:
  - count: {count}
    first_id: 1
    first_port: {first_port}
    hostname: "dev-{{n:05}}"
    profiles: {{ cisco-ios: 6, nokia-sros: 3, mynewos: 1 }}
    credentials: {{ username: {USERNAME}, password: {PASSWORD} }}
"""
    )
    return config


def run_with_file_limit(config, limit):
    def lower_limit():
        resource.setrlimit(resource.RLIMIT_NOFILE, (limit, limit))

    return subprocess.Popen(
        [SERVER, config], stderr=subprocess.PIPE, text=True, preexec_fn=lower_limit
    )


def log_in(port):
    with paramiko.SSHClient() as client:
        client.set_missing_host_key_policy(paramiko.AutoAddPolicy())
        client.connect(
            "127.0.0.1",
            port,
            USERNAME,
            PASSWORD,
            look_for_keys=False,
            allow_agent=False,
        )
        _, stdout, _ = client.exec_command("show version")
        return stdout.read().decode()


def test_storm_on_a_bulk_fleet(tmp_path):
    first_port = port_range(300)
    config = write_config(tmp_path, 300, first_port, handshakes=4)
    result = subprocess.run(
        [BENCH, "--server", SERVER, "--config", config]
        + ["--first-port", str(first_port), "--devices", "300", "--sessions", "600"]
        + ["--username", USERNAME, "--password", PASSWORD]
        + ["--idle", "0", "--active", "100", "--duration", "2"],
        capture_output=True,
        text=True,
        timeout=60,
    )
    assert result.returncode == 0, result.stdout + result.stderr
    assert "600 of 600 succeeded" in result.stdout
    assert "distinct devices seen: 300 by prompt, 300 by host key" in result.stdout
    assert "failures: 0" in result.stdout


def test_stalled_clients_do_not_block_logins(tmp_path):
    [port] = free_ports(1)
    config = write_config(tmp_path, 1, port, handshakes=1)
    process = subprocess.Popen([SERVER, config])
    try:
        wait_until_ready(process, [port])
        with contextlib.ExitStack() as stack:
            for _ in range(50):  # Says nothing, so never takes the only slot.
                stack.enter_context(socket.create_connection(("127.0.0.1", port)))
            for _ in range(2):  # Holds the slot until its time is up.
                stalled = socket.create_connection(("127.0.0.1", port))
                stack.enter_context(stalled).sendall(b"SSH-2.0-stalled\r\n")
            time.sleep(0.2)
            start = time.monotonic()
            assert "dev-00001" in log_in(port)
            assert time.monotonic() - start < 10
    finally:
        process.terminate()
        process.wait(timeout=10)


def test_too_low_file_limit_is_explained(tmp_path):
    config = write_config(tmp_path, 200, port_range(200))
    process = run_with_file_limit(config, 100)
    _, log = process.communicate(timeout=10)
    assert process.returncode == 1
    assert "the open file limit is 100" in log
    assert "ulimit -n 464" in log


def test_tight_file_limit_is_a_warning(tmp_path):
    first_port = port_range(200)
    config = write_config(tmp_path, 200, first_port)
    process = run_with_file_limit(config, 300)
    try:
        wait_until_ready(process, [first_port + 199])
        assert "dev-00001" in log_in(first_port)
    finally:
        process.terminate()
        _, log = process.communicate(timeout=10)
    assert "room for about 36 sessions on 200 devices" in log
