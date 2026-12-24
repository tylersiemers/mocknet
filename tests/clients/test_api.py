"""Changes made through the API, as seen by SSH clients that stay connected."""

import json
import socket
import time
import urllib.error
import urllib.request

import paramiko
import pytest
from conftest import PASSWORD, USERNAME, Target, free_ports

NEW_VENDOR = """
name: api-test
vendor: Example
os: ExampleOS
initial_mode: main
modes: { main: { prompt: "{{ hostname }}> " } }
unknown_command: "no such command"
commands:
  - { match: show release, output: "release 1 of {{ hostname }}" }
"""


class Api:
    def __init__(self, port):
        self.base = f"http://127.0.0.1:{port}"

    def call(self, method, path, body=None, content_type="application/json"):
        if body is not None and content_type == "application/json":
            body = json.dumps(body)
        request = urllib.request.Request(
            f"{self.base}/api/v1{path}",
            method=method,
            data=None if body is None else body.encode(),
            headers={"content-type": content_type},
        )
        with urllib.request.urlopen(request, timeout=10) as response:
            text = response.read()
        return json.loads(text) if text else None

    def metric(self, name):
        with urllib.request.urlopen(f"{self.base}/metrics", timeout=10) as response:
            lines = response.read().decode().splitlines()
        [value] = [line.split()[-1] for line in lines if line.startswith(f"{name} ")]
        return float(value)


@pytest.fixture(scope="module")
def api(server):
    api = Api(server.api)
    api.call("POST", "/profiles", NEW_VENDOR, "application/yaml")
    return api


@pytest.fixture
def device(api):
    """A device of a vendor that MockNet has just heard of."""
    [port] = free_ports(1)
    body = {
        "hostname": f"api-{port}",
        "port": port,
        "profile": "api-test",
        "credentials": {"username": USERNAME, "password": PASSWORD},
    }
    created = api.call("POST", "/devices", body)
    yield created
    try:
        api.call("DELETE", f"/devices/{created['id']}")
    except urllib.error.HTTPError as error:
        assert error.code == 404


def target(device):
    return Target(device["port"], device["hostname"])


def eventually(check):
    deadline = time.monotonic() + 5
    while not check():
        assert time.monotonic() < deadline, "did not happen in time"
        time.sleep(0.05)


def test_edits_reach_an_open_session(api, device, terminal):
    name, path = device["hostname"], f"/devices/{device['id']}"
    prompt = f"{name}> "
    with terminal(target(device), rows=0) as shell:
        shell.until(prompt)
        assert f"release 1 of {name}" in shell.send("show release\r", prompt)

        edited = NEW_VENDOR.replace("release 1", "release 2")
        api.call("PUT", "/profiles/api-test", edited, "application/yaml")
        assert f"release 2 of {name}" in shell.send("show release\r", prompt)

        command = {"match": "show release", "output": "mine"}
        api.call("POST", f"{path}/commands", command)
        assert "mine" in shell.send("show release\r", prompt)

        api.call("PATCH", path, {"hostname": f"new-{name}"})
        shell.send("\r", f"\nnew-{prompt}")

        # A new port is for new connections; this one goes on.
        [port] = free_ports(1)
        api.call("PATCH", path, {"port": port})
        assert "mine" in shell.send("show release\r", prompt)
        with pytest.raises(ConnectionRefusedError):
            socket.create_connection(("127.0.0.1", device["port"]))
        with terminal(Target(port, name), rows=0) as second:
            second.until(prompt)


@pytest.mark.parametrize("how", ["disable", "delete"])
def test_disabled_and_deleted_devices_drop_their_sessions(api, device, terminal, how):
    path = f"/devices/{device['id']}"
    with terminal(target(device), rows=0) as shell:
        shell.until("> ")
        if how == "disable":
            api.call("PATCH", path, {"enabled": False})
        else:
            api.call("DELETE", path)
        assert shell.channel.recv(100) == b""
        with pytest.raises(ConnectionRefusedError):
            socket.create_connection(("127.0.0.1", device["port"]))
    if how == "disable":
        api.call("PATCH", path, {"enabled": True})
        with terminal(target(device), rows=0) as shell:
            shell.until("> ")


def test_preview_is_what_a_client_sees(api, server):
    devices = api.call("GET", "/devices")["items"]
    [strict] = [d for d in devices if d["port"] == server.strict.port]
    with paramiko.SSHClient() as client:
        client.set_missing_host_key_policy(paramiko.AutoAddPolicy())
        login = {"look_for_keys": False, "allow_agent": False}
        client.connect("127.0.0.1", strict["port"], USERNAME, PASSWORD, **login)
        for command in ["show version", "sh inv | include SN", "show nonsense"]:
            _, stdout, _ = client.exec_command(command)
            seen = stdout.read().decode()
            preview = api.call(
                "POST", f"/devices/{strict['id']}/preview", {"command": command}
            )
            assert seen == preview["output"].replace("\n", "\r\n") != ""


def test_activity_is_reported(api, device, terminal):
    name = device["hostname"]
    api.call("DELETE", "/commands/unmatched")
    before = api.metric("mocknet_sessions_active")
    events = urllib.request.urlopen(f"{api.base}/api/v1/events", timeout=10)
    with events, terminal(target(device), rows=0) as shell:
        shell.until("> ")
        for _ in range(3):
            shell.send("show  me\r", "> ")
        assert api.metric("mocknet_sessions_active") == before + 1
        assert api.metric("mocknet_command_duration_seconds_count") >= 3
        seen = []
        while not any(e["hostname"] == name for e in seen):
            line = events.readline().decode()
            if line.startswith("data: "):
                seen += json.loads(line.removeprefix("data: "))["sessions"]["events"]
        [login] = [e for e in seen if e["hostname"] == name]
        assert (login["kind"], login["username"]) == ("logged_in", USERNAME)

    [missing] = api.call("GET", "/commands/unmatched")
    assert (missing["command"], missing["count"]) == ("show me", 3)
    assert (missing["profile"], missing["last_hostname"]) == ("api-test", name)
    eventually(lambda: api.metric("mocknet_sessions_active") == before)


def test_passwords_are_neither_logged_nor_reported(api, server, device):
    with paramiko.SSHClient() as client:
        client.set_missing_host_key_policy(paramiko.AutoAddPolicy())
        with pytest.raises(paramiko.AuthenticationException):
            client.connect(
                "127.0.0.1",
                device["port"],
                USERNAME,
                "wrong-secret",
                look_for_keys=False,
                allow_agent=False,
            )
    assert "login rejected" in server.log.read_text()
    assert "wrong-secret" not in server.log.read_text()
