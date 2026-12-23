"""Netmiko, and the Paramiko library underneath it."""

import subprocess
import time

import paramiko
import pytest
from netmiko import ConnectHandler, NetmikoAuthenticationException

from conftest import PASSWORD, USERNAME


def netmiko(target, password=PASSWORD, device_type="cisco_ios"):
    return ConnectHandler(
        device_type=device_type,
        host="127.0.0.1",
        port=target.port,
        username=USERNAME,
        password=password,
    )


def test_netmiko_show_version(server):
    with netmiko(server.strict) as connection:
        assert connection.find_prompt() == "sw-strict#"
        output = connection.send_command("show version")
        assert output.startswith("Cisco IOS Software, C2960X Software"), output
        assert "sw-strict uptime is" in output
        assert "sw-strict#" not in output, "the prompt was not stripped"
        assert "show version" not in output, "the echo was not stripped"
        # The session stays in step over several commands.
        assert "PID: WS-C2960X-48FPD-L" in connection.send_command("show inventory")
        assert connection.send_command("show version") == output


def test_netmiko_modes_and_long_output(server):
    with netmiko(server.strict) as connection:
        output = connection.send_command("show running-config")
        assert output.endswith("end"), "output was cut short by paging"
        output = connection.send_config_set(["interface Gi1/0/1", "description x"])
        assert "sw-strict(config-if)#" in output
        assert "Invalid input" not in output
        assert connection.find_prompt() == "sw-strict#"
        connection.exit_enable_mode()
        assert connection.find_prompt() == "sw-strict>"
        connection.enable()
        assert connection.find_prompt() == "sw-strict#"


def test_netmiko_nokia(server):
    with netmiko(server.nokia, device_type="nokia_sros") as connection:
        assert connection.base_prompt == "A:admin@pe-1"
        output = connection.send_command("show system information")
        assert "System Name            : pe-1" in output
        assert "A:admin" not in output
        output = connection.send_command("show port")
        assert "1/1/c32" in output
        assert "Press Q" not in output
        output = connection.send_command('show port | match "Link Up"')
        assert len(output.split("Link Up")) == 5
        assert not connection.check_config_mode()
        connection.config_mode()
        assert connection.check_config_mode()
        connection.exit_config_mode()
        assert not connection.check_config_mode()


def test_netmiko_wrong_password(server):
    started = time.monotonic()
    with pytest.raises(NetmikoAuthenticationException):
        netmiko(server.strict, password="wrong")
    assert time.monotonic() - started < 5, "the rejection was slow"


@pytest.fixture
def client(server):
    with paramiko.SSHClient() as client:
        client.set_missing_host_key_policy(paramiko.AutoAddPolicy())
        client.connect(
            "127.0.0.1",
            server.strict.port,
            USERNAME,
            PASSWORD,
            look_for_keys=False,
            allow_agent=False,
        )
        yield client


def test_paramiko_exec(client):
    _, stdout, _ = client.exec_command("show version", timeout=10)
    assert b"sw-strict uptime is" in stdout.read()
    assert stdout.channel.recv_exit_status() == 0


def read_all(channel):
    received = b""
    while chunk := channel.recv(65536):
        received += chunk
    return received


def test_client_that_reads_late_still_gets_everything(client):
    """Output far beyond the SSH window arrives complete and in order."""
    count = 3000
    channel = client.get_transport().open_session(window_size=32768)
    channel.settimeout(20)
    channel.invoke_shell()
    channel.sendall(b"show version\n" * count + b"exit\n")
    time.sleep(1)
    assert read_all(channel).count(b"sw-strict uptime is") == count


def test_client_that_never_reads_is_cut_off(client):
    """Unread output stalls the shell, and queued input has a limit."""
    channel = client.get_transport().open_session(window_size=32768)
    channel.settimeout(20)
    channel.invoke_shell()
    with pytest.raises(OSError):
        for _ in range(100):
            channel.sendall(b"show version\n" * 1000)
    # Other channels on the same connection are unaffected.
    _, stdout, _ = client.exec_command("show inventory", timeout=10)
    assert b"WS-C2960X-48FPD-L" in stdout.read()


def test_paramiko_falls_back_from_key_to_password(server, tmp_path):
    """Inventory systems often offer a key before the password."""
    key = tmp_path / "key"
    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", key], check=True)
    with paramiko.SSHClient() as client:
        client.set_missing_host_key_policy(paramiko.AutoAddPolicy())
        client.connect(
            "127.0.0.1",
            server.strict.port,
            USERNAME,
            PASSWORD,
            key_filename=str(key),
            look_for_keys=False,
            allow_agent=False,
            auth_timeout=4,
        )
        _, stdout, _ = client.exec_command("show version", timeout=10)
        assert b"sw-strict uptime is" in stdout.read()
