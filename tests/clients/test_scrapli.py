"""Scrapli, through both the OpenSSH client and its own SSH library."""

import pytest
from scrapli import AuthOptions, Cli
from scrapli.transport import BinOptions, Ssh2Options

from conftest import PASSWORD, USERNAME


@pytest.fixture(params=["bin", "ssh2"])
def scrapli(request):
    def connect(target, definition):
        if request.param == "bin":
            transport = BinOptions(enable_strict_key=False)
        else:
            transport = Ssh2Options()
        return Cli(
            "127.0.0.1",
            port=target.port,
            definition_file_or_name=definition,
            auth_options=AuthOptions(username=USERNAME, password=PASSWORD),
            transport_options=transport,
        )

    return connect


def test_scrapli_cisco(server, scrapli):
    with scrapli(server.strict, "cisco_iosxe") as connection:
        assert connection.get_prompt().result == "sw-strict#"
        output = connection.send_input("show version")
        assert not output.failed
        assert output.result.startswith("Cisco IOS Software"), output.result
        assert "sw-strict#" not in output.result
        # Longer than a page, so paging must be off.
        output = connection.send_input("show running-config").result
        assert output.endswith("end")
        assert "More" not in output
        assert connection.send_input("show nonsense").failed

        connection.enter_mode(requested_mode="configuration")
        assert connection.get_prompt().result == "sw-strict(config)#"
        connection.enter_mode(requested_mode="exec")
        assert connection.get_prompt().result == "sw-strict>"
        connection.enter_mode(requested_mode="privileged_exec")
        assert "FOC" in connection.send_input("show inventory").result


def test_scrapli_nokia(server, scrapli):
    with scrapli(server.nokia, "nokia_sros") as connection:
        output = connection.send_input("show system information")
        assert not output.failed
        assert "System Name            : pe-1" in output.result
        output = connection.send_input("show port").result
        assert "1/1/c32" in output
        assert "Press Q" not in output
        assert connection.send_input("show nonsense").failed

        connection.enter_mode(requested_mode="configuration")
        assert "(ex)[/]" in connection.get_prompt().result
        connection.enter_mode(requested_mode="exec")
        assert "(ex)" not in connection.get_prompt().result
