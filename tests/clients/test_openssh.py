"""The OpenSSH command-line client."""

import re
import socket
import subprocess
import time
from concurrent.futures import ThreadPoolExecutor

import pytest

from conftest import PASSWORD, USERNAME, free_ports, start, wait_until_ready


@pytest.fixture
def ssh(tmp_path):
    askpass = tmp_path / "askpass"
    askpass.write_text('#!/bin/sh\nprintf "%s\\n" "$MOCKNET_TEST_PASSWORD"\n')
    askpass.chmod(0o700)

    def run(target, *remote, password=PASSWORD, user=USERNAME, options=(), **kwargs):
        command = ["ssh", "-F", "none", "-p", str(target.port)]
        for option in (
            "StrictHostKeyChecking=no",
            "UserKnownHostsFile=/dev/null",
            "LogLevel=ERROR",
            "NumberOfPasswordPrompts=1",
            "IdentityAgent=none",
            *options,
        ):
            command += ["-o", option]
        return subprocess.run(
            [*command, f"{user}@127.0.0.1", *remote],
            env={
                "PATH": "/usr/bin:/bin",
                "HOME": str(tmp_path),
                "SSH_ASKPASS": str(askpass),
                "SSH_ASKPASS_REQUIRE": "force",
                "MOCKNET_TEST_PASSWORD": password,
            },
            capture_output=True,
            timeout=30,
            **kwargs,
        )

    return run


@pytest.mark.parametrize("method", ["password", "keyboard-interactive"])
def test_exec_show_version(server, ssh, method):
    result = ssh(
        server.strict, "show version", options=[f"PreferredAuthentications={method}"]
    )
    assert result.returncode == 0, result.stderr
    assert result.stdout.startswith(b"Cisco IOS Software, C2960X Software")
    assert b"sw-strict uptime is" in result.stdout
    assert b"\r\n" in result.stdout
    assert b"\n" not in result.stdout.replace(b"\r\n", b"")


def test_interactive_shell(server, ssh):
    result = ssh(
        server.strict,
        options=["RequestTTY=force"],
        input=b"show versiom\x7fn\rbogus\rexit\r",
    )
    assert result.returncode == 0, result.stderr
    text = result.stdout.decode()
    assert text.startswith("sw-strict#"), text
    assert "show versiom\x08 \x08n\r\nCisco IOS Software" in text, text
    assert "% Invalid input detected at '^' marker.\r\nsw-strict#" in text, text
    assert text.endswith("sw-strict#exit\r\n"), text


def test_shell_without_pty_reads_piped_commands(server, ssh):
    result = ssh(server.strict, options=["RequestTTY=no"], input=b"show version")
    assert result.returncode == 0, result.stderr
    assert b"Processor board ID FOC" in result.stdout


def test_piped_input_is_never_missed(server, ssh):
    """Input can arrive together with the first prompt. That is a race, so many
    sessions run at once to hit it."""

    def run(_):
        return ssh(server.strict, options=["RequestTTY=no"], input=b"show version")

    with ThreadPoolExecutor(8) as pool:
        for result in pool.map(run, range(80)):
            assert b"Processor board ID FOC" in result.stdout


def test_wrong_password_is_rejected_and_never_logged(server, ssh):
    secret = "wrong-secret-value"
    result = ssh(server.strict, "show version", password=secret)
    assert result.returncode == 255
    assert b"Permission denied" in result.stderr
    log = server.log.read_text()
    assert "login rejected" in log
    assert secret not in log


def test_accept_any_allows_unknown_users_and_keys(server, ssh, tmp_path):
    result = ssh(server.open, "show version", user="nobody", password="whatever")
    assert b"sw-open uptime is" in result.stdout, result.stderr

    key = tmp_path / "key"
    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", key], check=True)
    options = ["PreferredAuthentications=publickey", f"IdentityFile={key}"]
    result = ssh(server.open, "show version", options=options)
    assert b"sw-open uptime is" in result.stdout, result.stderr
    result = ssh(server.strict, "show version", options=options)
    assert result.returncode == 255


def host_key(port):
    scan = subprocess.run(
        ["ssh-keyscan", "-p", str(port), "127.0.0.1"],
        capture_output=True,
        text=True,
        timeout=30,
    )
    return re.findall(r"^\S+ (ssh-\S+ \S+)$", scan.stdout, re.MULTILINE)


def test_host_keys_are_ed25519_stable_and_distinct(server, tmp_path):
    strict = host_key(server.strict.port)
    assert len(strict) == 1 and strict[0].startswith("ssh-ed25519 ")
    assert strict != host_key(server.open.port)

    # A second server with the same seed and IDs, on other ports.
    config = server.config.read_text()
    shifted = {}
    for target in server.targets():
        with socket.create_server(("127.0.0.1", 0)) as free:
            shifted[target.port] = free.getsockname()[1]
    for old, new in shifted.items():
        config = config.replace(f"port: {old}", f"port: {new}")
    [api] = free_ports(1)
    config = config.replace(f"api: 127.0.0.1:{server.api}", f"api: 127.0.0.1:{api}")
    path = tmp_path / "again.yaml"
    path.write_text(config)
    process = start(path, tmp_path / "again.log")
    try:
        wait_until_ready(process, shifted.values())
        assert host_key(shifted[server.strict.port]) == strict
    finally:
        process.terminate()
        process.wait(timeout=10)


def test_version_string_comes_from_the_profile(server):
    with socket.create_connection(("127.0.0.1", server.strict.port), timeout=5) as s:
        assert s.recv(100) == b"SSH-2.0-Cisco-1.25\r\n"
    time.sleep(0.1)
    assert host_key(server.strict.port), "still serving after a client hung up early"
