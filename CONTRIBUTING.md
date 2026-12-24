# Contributing

The most useful thing you can add is a vendor, or a command that is missing from one. Both are a YAML file in [profiles/](profiles), never code. Once merged, a profile is part of MockNet for everybody, starting with the next Docker image.

No time to write one? [Request a vendor](https://github.com/tylersiemers/mocknet/issues/new?template=vendor.yml). To pick up a request, see the [open ones](https://github.com/tylersiemers/mocknet/issues?q=is%3Aopen+label%3A%22help+wanted%22).

## Let your agent do it

Start MockNet and [connect your agent](docs/mcp.md#connect). MockNet's skill comes with it. Then ask, for example:

> Write a MockNet profile for Arista EOS that my inventory tool can work with, and open a pull request.

You are the author of the pull request, so read the profile before you send it.

## The steps, for agents and people

1. **See what exists.** Look in [profiles/](https://github.com/tylersiemers/mocknet/tree/main/profiles) and the [open pull requests](https://github.com/tylersiemers/mocknet/pulls). To add to a vendor that is there, change its file. For another model or OS version of it, write a small profile that `extends` it.
2. **Know what is needed.** The best list of commands is what a real tool sends: run it against a simulated device, and `list_unmatched_commands` or the dashboard shows what is missing. Without a tool, start with the commands for the version, the inventory, the interfaces and the configuration, and with those that automation libraries send at login, such as the ones that turn paging off.
3. **Write it.** The format is in [docs/profiles.md](docs/profiles.md). Follow the [rules for mock output](#mock-output).
4. **Try it.** `preview_profile` checks a draft without saving it. Then save it with `create_profile`, create a device, and log in with a real client: `ssh -p <port> admin@127.0.0.1`. Check the prompt, every mode, logging out, and an unknown command. If an automation library such as Netmiko supports the vendor, log in with it, too: it can wait for text that you would not miss by hand. Then see whether tools can read the output. [ntc-templates](https://github.com/networktocode/ntc-templates) has parsers for many commands, and Netmiko runs them with `send_command("show inventory", use_textfsm=True)`. That should return a list with the right values, not text or an error.
5. **Check it.** Save the profile as `profiles/<name>.yaml` in a fork of this repository, with a name such as `arista-eos`. From the root of the fork, run one of these:
   ```sh
   docker run --rm -v "$PWD/profiles:/profiles:ro" ghcr.io/tylersiemers/mocknet mocknet-server check-profiles /profiles
   cargo run -p mocknet-server -- check-profiles     # with Rust instead of Docker
   ```
6. **Open a pull request**, one vendor each. Say which commands you added, which tool or client you tried, and what you are not sure about. The same check runs there.
   - With GitHub's command line tool, `gh pr create` opens it.
   - Without it, push the branch to the fork and open `https://github.com/tylersiemers/mocknet/compare/main...<user>:<branch>?expand=1`. An agent that has no `gh` gives the user this link, with a title and a description to paste. If there is no fork yet, the user makes one [here](https://github.com/tylersiemers/mocknet/fork).
   - Without Git, [create the file on GitHub](https://github.com/tylersiemers/mocknet/new/main/profiles), which makes the fork and the pull request for you.

## Mock output

Write the mock output that you add to this repository yourself:

- Follow the format of the real command, so that tools can parse it, but invent the data: no real serial numbers, customer names, passwords or public IP addresses. Use private addresses, or those for documentation such as `192.0.2.1`.
- Do not paste text from vendor manuals or vendor software, or captures from real devices.
- Do not add a vendor's copyright notice. If the format needs one, name `MockData` as the owner, as `show version` in [profiles/nokia-sros.yaml](profiles/nokia-sros.yaml) does.
- Give every device its own serial number, with a variable `serial` that has a `generate` pattern. Its fixed letters must differ from those of the other profiles.

**For agents:** you may remember vendor manuals and real captures word for word. Reciting them is copying, too. Take only the structure that a parser relies on, such as field names, column order and units. Leave out license texts, legal notices and long descriptions, and make up every value. If you are not sure how a command's output looks, say so in the pull request instead of guessing silently.

This is about what goes into this repository. What you put in the profiles of your own MockNet is up to you.

## Change a published profile

People have devices that use it, and each release [updates the built-in profiles](docs/profiles.md#built-in-profiles-and-updates) they have. So that their devices stay the same devices, keep the profile's `name` and its `generate` patterns. The check on the pull request refuses changes to them. Leave `crates/mocknet-api/migrations/earlier-profiles` alone: it is a record of old versions.

## Changes to the code

The [README](README.md#development) lists the checks to run after a change. For anything larger than a fix, open an issue first.
