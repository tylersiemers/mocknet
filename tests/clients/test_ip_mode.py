"""One IP address per device. Linux treats 127.0.0.0/8 as local, so these tests
need neither root nor a route."""

import platform
import signal
import subprocess
import sys
import time

import paramiko
import pytest
from conftest import PASSWORD, ROOT, SERVER, USERNAME, free_ports
from netmiko import ConnectHandler

pytestmark = pytest.mark.skipif(
    platform.system() != "Linux", reason="IP mode needs Linux"
)


def write_config(folder, network, port, count):
    [api] = free_ports(1)
    config = folder / "mocknet.yaml"
    config.write_text(
        f"""
seed: 1
profiles: {ROOT / "profiles"}
api: 127.0.0.1:{api}
ip_mode: {{ network: {network}, port: {port} }}
bulk:
  - count: {count}
    hostname: "dev-{{n:05}}"
    profiles: {{ cisco-ios: 1 }}
    credentials: {{ username: {USERNAME}, password: {PASSWORD} }}
"""
    )
    return config


def log_in(address, port):
    client = paramiko.SSHClient()
    client.set_missing_host_key_policy(paramiko.AutoAddPolicy())
    deadline = time.monotonic() + 10
    while True:
        try:
            client.connect(
                address, port, USERNAME, PASSWORD, look_for_keys=False, allow_agent=False
            )
            return client
        except (OSError, paramiko.SSHException):
            assert time.monotonic() < deadline
            time.sleep(0.05)


def test_devices_differ_by_address(tmp_path):
    [port] = free_ports(1)
    config = write_config(tmp_path, "127.77.0.0/22", port, 1000)
    process = subprocess.Popen([SERVER, config])
    try:
        keys, serials = set(), set()
        for number, address in [(1, "127.77.0.1"), (256, "127.77.1.0"), (1000, "127.77.3.232")]:
            with log_in(address, port) as client:
                keys.add(client.get_transport().get_remote_server_key().get_base64())
                _, stdout, _ = client.exec_command("show version")
                output = stdout.read().decode()
                assert f"dev-{number:05} uptime" in output
                serials.add(output.split("Processor board ID ")[1].split()[0])
        assert len(keys) == len(serials) == 3
        with ConnectHandler(
            device_type="cisco_ios",
            host="127.77.0.9",
            port=port,
            username=USERNAME,
            password=PASSWORD,
        ) as connection:
            assert connection.find_prompt() == "dev-00009#"
        listeners = subprocess.run(
            [sys.executable, "-c", LISTENERS, str(process.pid)],
            capture_output=True,
            text=True,
            check=True,
        ).stdout
        assert int(listeners) == 2, "one for all devices, one for the API"
    finally:
        # Also what `docker stop` sends.
        process.send_signal(signal.SIGTERM)
        assert process.wait(timeout=10) == 0


# Counts the listening TCP sockets of a process.
LISTENERS = r"""
import os, sys
folder = f"/proc/{sys.argv[1]}/fd"
files = set()
for name in os.listdir(folder):
    try:
        files.add(os.readlink(f"{folder}/{name}"))
    except OSError:
        pass
rows = [line.split() for line in open("/proc/net/tcp").readlines()[1:]]
print(sum(row[3] == "0A" and f"socket:[{row[9]}]" in files for row in rows))
"""


def test_a_missing_route_is_explained(tmp_path):
    config = write_config(tmp_path, "203.0.113.0/24", 22, 1)
    result = subprocess.run([SERVER, config], capture_output=True, text=True, timeout=10)
    assert result.returncode == 1
    assert "ip route add local 203.0.113.0/24 dev lo" in result.stderr
