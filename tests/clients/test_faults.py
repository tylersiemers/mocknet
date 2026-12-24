"""Injected faults and delays, as real clients see them."""

import contextlib
import socket
import subprocess
import time

import paramiko
import pytest
from conftest import PASSWORD, USERNAME, Target, free_ports
from netmiko import ConnectHandler
from test_api import Api


@pytest.fixture(scope="module")
def api(server):
    return Api(server.api)


@pytest.fixture
def device(api):
    """A device with a tag of its own, and a function that sets its faults."""
    [port] = free_ports(1)
    body = {
        "hostname": f"flaky-{port}",
        "port": port,
        "profile": "cisco-ios",
        "tags": [f"tag-{port}"],
        "credentials": {"username": USERNAME, "password": PASSWORD},
    }
    created = api.call("POST", "/devices", body)
    name = f"policy-{port}"

    def inject(**faults):
        policy = {"name": name, "tags": [f"tag-{port}"], "faults": faults}
        known = [p["name"] for p in api.call("GET", "/faults/policies")]
        if name in known:
            api.call("PUT", f"/faults/policies/{name}", policy)
        else:
            api.call("POST", "/faults/policies", policy)

    target = Target(port, body["hostname"])
    target.id, target.inject = created["id"], inject
    yield target
    with contextlib.suppress(OSError):
        api.call("DELETE", f"/faults/policies/{name}")
    api.call("DELETE", f"/devices/{created['id']}")


def log_in(target, timeout=5):
    client = paramiko.SSHClient()
    client.set_missing_host_key_policy(paramiko.AutoAddPolicy())
    try:
        client.connect(
            "127.0.0.1",
            target.port,
            USERNAME,
            PASSWORD,
            look_for_keys=False,
            allow_agent=False,
            banner_timeout=timeout,
        )
    except BaseException:
        client.close()
        raise
    return client


def run(client, command):
    _, stdout, _ = client.exec_command(command, timeout=10)
    return stdout.read()


def can_log_in(target):
    try:
        log_in(target).close()
        return True
    except paramiko.AuthenticationException:
        return False


def test_delay_reaches_open_sessions(device, terminal):
    with terminal(device, rows=0) as shell:
        shell.until("#")
        started = time.monotonic()
        plain = shell.send("show version\r", f"{device.hostname}#")
        assert time.monotonic() - started < 0.3
        device.inject(delay={"min_ms": 500, "max_ms": 500})
        started = time.monotonic()
        shell.send("show version\r", "show version\r\n")
        assert time.monotonic() - started < 0.3, "the echo is not held back"
        rest = shell.until(f"{device.hostname}#")
        assert 0.5 <= time.monotonic() - started < 1.5
        assert plain == "show version\r\n" + rest


def test_slow_output_arrives_whole_and_in_pieces(device):
    with log_in(device) as client:
        whole = run(client, "show version")
        device.inject(slow_output={"chunk_bytes": 50, "interval_ms": 20})
        started = time.monotonic()
        assert run(client, "show version") == whole
        least = (len(whole) // 50 - 1) * 0.02
        assert least <= time.monotonic() - started < least + 2


def test_netmiko_copes_with_a_slow_device(device):
    device.inject(
        delay={"min_ms": 50, "max_ms": 300},
        slow_output={"chunk_bytes": 200, "interval_ms": 10},
    )
    with ConnectHandler(
        device_type="cisco_ios",
        host="127.0.0.1",
        port=device.port,
        username=USERNAME,
        password=PASSWORD,
    ) as connection:
        assert "Cisco IOS Software" in connection.send_command("show version")
        assert connection.send_command("show running-config").endswith("end")


def test_rejected_logins_repeat_from_the_seed(api, device):
    device.inject(auth_failure_rate=0.5)
    first = [can_log_in(device) for _ in range(12)]
    assert set(first) == {True, False}
    assert [can_log_in(device) for _ in range(12)] != first
    api.call("POST", "/faults/restart")
    assert [can_log_in(device) for _ in range(12)] == first


def test_openssh_is_told_that_the_password_is_wrong(device):
    device.inject(auth_failure_rate=1)
    result = subprocess.run(
        ["ssh", "-F", "/dev/null", "-p", str(device.port), "-o", "BatchMode=yes"]
        + ["-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null"]
        + ["admin@127.0.0.1", "show version"],
        capture_output=True,
        text=True,
        timeout=20,
    )
    assert result.returncode == 255
    assert "Permission denied" in result.stderr


def test_refused_connections(device):
    device.inject(refuse_rate=1)
    with pytest.raises(ConnectionRefusedError):
        socket.create_connection(("127.0.0.1", device.port))
    device.inject(refuse_rate=0.999999)
    with socket.create_connection(("127.0.0.1", device.port), timeout=5) as sock:
        with pytest.raises(ConnectionResetError):
            sock.recv(1)
    device.inject(refuse_rate=0)
    assert can_log_in(device)


def test_hanging_connections(api, device):
    device.inject(hang_rate=1)
    with socket.create_connection(("127.0.0.1", device.port), timeout=1) as sock:
        sock.sendall(b"SSH-2.0-test\r\n")
        with pytest.raises(TimeoutError):
            sock.recv(1)
        # The policy no longer applies, but this connection already hangs.
        device.inject(hang_rate=0)
        assert can_log_in(device)
        # Disabling the device ends it.
        api.call("PATCH", f"/devices/{device.id}", {"enabled": False})
        sock.settimeout(5)
        with contextlib.suppress(ConnectionResetError):
            assert sock.recv(1) == b""


def test_sessions_dropped_partway_repeat_from_the_seed(api, device):
    with log_in(device) as client:
        whole = run(client, "show version")
    device.inject(drop_rate=1)

    def output():
        client = log_in(device)
        try:
            transport = client.get_transport()
            text = run(client, "show version")
            transport.join(5)
            assert not transport.is_active(), "the connection is gone, too"
            return text
        finally:
            client.close()

    api.call("POST", "/faults/restart")
    first = [output() for _ in range(4)]
    for text in first:
        assert whole.startswith(text) and 0 < len(text) < len(whole)
    assert len(set(first)) > 1
    api.call("POST", "/faults/restart")
    assert [output() for _ in range(4)] == first

    kinds = [a["kind"] for a in api.call("GET", f"/devices/{device.id}/activity")]
    assert "fault" in kinds


def test_drop_in_paged_output(device, terminal):
    device.inject(drop_rate=1)
    with terminal(device, rows=10) as shell:
        shell.until("#")
        shell.channel.sendall(b"show running-config\r")
        text = b""
        while data := shell.channel.recv(4096):
            text += data
        assert text.startswith(b"show running-config\r\n")
        assert b"--More--" not in text


def test_session_limit(api, device):
    device.inject(max_sessions=2)
    before = api.call("GET", "/faults/injected")["over_session_limit"]
    with log_in(device), log_in(device) as second:
        with pytest.raises(paramiko.SSHException):
            log_in(device)
        # A limit of one device does not count sessions on others.
        assert run(second, "show version")
    injected = api.call("GET", "/faults/injected")
    assert injected["over_session_limit"] == before + 1
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        with contextlib.suppress(paramiko.SSHException):
            log_in(device).close()
            return
    pytest.fail("the places were not given back")
