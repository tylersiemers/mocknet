# Writing profiles

A profile is one YAML document. Adding a vendor never needs a Rust change. The files in `profiles/` are the [built-in profiles](#built-in-profiles-and-updates). Add and change profiles in the web UI or [through the API](api.md#profiles). MockNet checks a profile when it is saved and refuses it if something is wrong. [cisco-ios.yaml](../profiles/cisco-ios.yaml), [nokia-sros.yaml](../profiles/nokia-sros.yaml), [mynewos.yaml](../profiles/mynewos.yaml) and [mynewos-edge.yaml](../profiles/mynewos-edge.yaml) use everything described here.

## Built-in profiles and updates

A new version of MockNet can bring new and better built-in profiles. At each start, MockNet compares the files in `profiles/` with its database:

- **New** profiles are added.
- Profiles that you **did not change** become the new version.
- Profiles that you **changed** get the new version with your changes on top. Settings, modes, variables, transitions and commands count one by one. If you and the new version changed the same one, yours stays, and the log names it.
- Profiles that you **deleted** stay deleted, and **your own** profiles are never touched, even if a built-in one has the same name.

If a new version would break one of your devices or profiles, MockNet keeps the version you have, says why in the log and tries again at the next start.

To drop your changes, or to get a deleted profile back, use **Restore** in the web UI or `POST /built-in-profiles/{name}/restore`.

If you and the new version changed neighbouring lines, the comments in that profile can get lost.

## Settings

| Setting | Meaning |
|---|---|
| `name` | Required. Devices refer to the profile by this name. |
| `extends` | Parent profile. Everything below can then be left out and comes from the parent. |
| `vendor`, `os` | Labels. |
| `ansible_network_os` | What Ansible calls the platform, such as `cisco.ios.ios`. Optional, and only used in the [Ansible export](api.md#ansible). |
| `ssh_version` | Software version the SSH server announces. |
| `login_banner` | Template shown before login. |
| `initial_mode` | Mode after login. |
| `modes` | `prompt` template for each mode. An optional `unknown_command` replaces the profile's; `""` accepts any line silently, as configuration modes do. |
| `transitions` | `command` moves the session `from` one mode, or a list of modes, `to` another. An optional `output` template is shown. |
| `logout_commands` | Default `[exit]`. A transition with the same command wins in its mode. |
| `paging` | `prompt`, `default_lines` for clients that do not send their screen height, `disable_commands`, and `length_command`, which takes a number (0 turns paging off). |
| `pipes` | Maps each keyword the client types to `include`, `exclude`, `begin`, `section` or `no-more`. |
| `unknown_command` | Template for the error. `{{ command }}` is what the client typed. |
| `variables` | Fixed values, or `{ generate: "FOC####@@@@" }`. |
| `commands` | See below. |

## Commands

```yaml
- match: show clock                       # the whole command
  output: "{{ hostname }}: 12:00"
- match: { regex: "show port (?P<port>[0-9]+)" }
  output: "port {{ port }} is up"         # named groups become variables
  modes: [privileged]                     # default: every mode
- match: show template
  raw: true                               # sent as it is
  output: "{{ not a template }}"
```

A line is looked up in the device's own commands, then its profile, then each parent, then transitions, logout and paging commands. The first level with a match wins. Within a level, an exact match beats an abbreviation, which beats a regex.

- Each word can be abbreviated, as in `sh ver`, if only one command fits. Words that end in a digit cannot, so `Gi1/0/1` never matches `Gi1/0/10`.
- A nearer level wins even with a weaker match. If a device has the custom command `show versions`, `show version` on that device runs it.
- A regex must match the whole line, and is not abbreviated.
- The commands under `paging` print nothing. Some libraries wait for an answer, as Netmiko does on Arista EOS for `Pagination disabled`. For those, leave `paging` out and add the command with its output.

## Templates

Output is a [MiniJinja](https://docs.rs/minijinja) template. A line that holds only a `{% %}` tag leaves no blank line. An unknown variable is an error when the profile is saved, even in a branch that is never taken.

These variables always exist: `hostname`, `device_id`, and, after login, `username`. All variables are text, so calculate with `{{ device_id | int + 1 }}`.

## Generated values

`#` becomes a digit, `@` an uppercase letter or digit, and `%` a lowercase hex digit. The same seed and device ID always give the same value, and no two devices share one. To keep that promise, MockNet refuses patterns that could produce the same value, whether in one profile or across the profiles in use. Give them different prefixes or lengths.

## Inheritance

A child replaces single settings, and adds to or overrides `modes`, `transitions`, `variables` and `commands` one by one. `paging`, `pipes` and `logout_commands` are replaced as a whole.
