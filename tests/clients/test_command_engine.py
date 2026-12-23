"""Modes, paging, pipes and inheritance, seen through a raw terminal."""

MORE = " --More-- "
ERASE = "\x08" * len(MORE) + " " * len(MORE) + "\x08" * len(MORE)
PROMPT = "sw-strict#"


def test_modes_and_abbreviations(server, terminal):
    with terminal(server.strict, rows=100) as t:
        t.until(PROMPT)
        output = t.send("sh ver\r", PROMPT)
        assert "Processor board ID FOC" in output
        output = t.send("conf t\r", "sw-strict(config)#")
        assert "Enter configuration commands" in output
        t.send("int Gi1/0/1\r", "sw-strict(config-if)#")
        output = t.send("description uplink\r", "sw-strict(config-if)#")
        assert output == "description uplink\r\nsw-strict(config-if)#"
        t.send("exit\r", "sw-strict(config)#")
        t.send("end\r", PROMPT)
        t.send("disable\r", "sw-strict>")
        t.send("en\r", PROMPT)
        t.channel.sendall(b"exit\r")
        assert t.channel.recv_exit_status() == 0


def test_paging_keys(server, terminal):
    # A command ending in CR LF must not count as a key press at the prompt.
    with terminal(server.strict, rows=11) as t:
        t.until(PROMPT)
        first = t.send("show running-config\r\n", MORE)
        lines = first.removesuffix(MORE).splitlines()[1:]
        assert len(lines) == 10, "one row is left for the paging prompt"
        assert lines[0] == "Building configuration..."

        one_line = t.send("\r\n", MORE)
        assert one_line == ERASE + " spanning-tree portfast\r\n" + MORE
        page = t.send(" ", MORE)
        assert page.startswith(ERASE)
        assert page.count("\r\n") == 10
        assert t.send("q", PROMPT) == ERASE + PROMPT

        t.send("terminal length 0\r", PROMPT)
        assert "\r\nend\r\n" in t.send("show running-config\r", PROMPT)


def test_whole_output_survives_paging(server, terminal):
    with terminal(server.strict, rows=20) as t:
        t.until(PROMPT)
        paged = t.send("show running-config\r", MORE)
        while not paged.endswith(PROMPT):
            paged += t.send(" ", (MORE, PROMPT))
        paged = paged.replace(MORE, "").replace(ERASE, "")
        t.send("terminal length 0\r", PROMPT)
        assert t.send("show running-config\r", PROMPT) == paged


def test_pipes(server, terminal):
    with terminal(server.strict, rows=100) as t:
        t.until(PROMPT)
        output = t.send("sh int gi1/0/3\r", PROMPT)
        assert "GigabitEthernet1/0/3 is up" in output.splitlines()[1]
        output = t.send("show version | include uptime|Model\r", PROMPT)
        assert [line.split()[0] for line in output.splitlines()[1:-1]] == [
            "sw-strict",
            "Model",
        ]
        output = t.send("sh run | sec Vlan1\r", PROMPT)
        assert output.splitlines()[1:-1] == [
            "interface Vlan1",
            " ip address 10.0.0.1 255.0.0.0",
        ]


def test_an_invented_vendor(server, terminal):
    with terminal(server.mynewos, rows=0) as t:
        banner = t.client.get_transport().get_banner()
        assert banner == b"*** new-1: authorized testing only ***\r\n"
        t.until("new-1:view> ")
        assert "serial   MNC-" in t.send("disp sys\r", "view> ")
        output = t.send("restart now\r", "view> ")
        assert "error: no such command 'restart now'" in output
        output = t.send("become admin\r", "admin# ")
        assert "Hello admin, you are now" in output
        assert "restart scheduled" in t.send("restart now\r", "admin# ")
        output = t.send("display port 3\r", "admin# ")
        assert output.startswith("display port 3\r\nport 3\r\n  state down\r\n")
        t.send("display ports\r", "-- more (space, enter, q) --")
        t.send("q", "admin# ")
        output = t.send("display ports | hide down | all\r", "admin# ")
        assert output.count("up") == 16


def test_inheritance_and_custom_commands(server, terminal):
    with terminal(server.edge, rows=200) as t:
        prompt = "edge-1:view> "
        t.until(prompt)
        output = t.send("display system\r", prompt)
        assert "model    MN-900-EDGE" in output, "from the child profile"
        assert "version  9.9" in output, "from the device"
        assert t.send("display ports\r", prompt).count("10G") == 96
        assert "none on edge-1" in t.send("display tunnels\r", prompt)
    with terminal(server.mynewos, rows=200) as t:
        t.until("view> ")
        assert "no such command" in t.send("display tunnels\r", "view> ")
