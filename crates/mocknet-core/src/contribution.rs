//! The rules for profiles in this repository, beyond being valid.
//!
//! They find common mistakes. Whether output was copied from a vendor is for a
//! person to judge.

use std::net::{Ipv4Addr, Ipv6Addr};

use crate::profile::{ProfileSource, check_fleet, compile_all};

/// Checks a whole profiles folder, given as file names and their YAML. Returns
/// what the author has to fix.
pub fn check_contribution(files: &[(String, String)]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut sources = Vec::new();
    for (file, yaml) in files {
        match ProfileSource::from_yaml(yaml) {
            Ok(source) => {
                check_name(file, source.name(), &mut problems);
                check_texts(file, &source, &mut problems);
                sources.push(source);
            }
            Err(e) => problems.push(format!("{file}: {e}")),
        }
    }
    // Without every profile, a child could seem to have no parent.
    if sources.len() < files.len() {
        return problems;
    }
    let profiles = match compile_all(sources) {
        Ok(profiles) => profiles,
        Err(e) => {
            problems.push(e.to_string());
            return problems;
        }
    };
    if let Err(e) = check_fleet(profiles.values().map(AsRef::as_ref)) {
        problems.push(e.to_string());
    }
    let mut same_serial: Vec<&str> = profiles
        .values()
        .filter(|profile| profile.generated_variables().all(|name| name != "serial"))
        .map(|profile| profile.name())
        .collect();
    same_serial.sort_unstable();
    for name in same_serial {
        problems.push(format!(
            "profile {name:?}: needs a variable `serial` with a `generate` pattern, so that every device has its own serial number"
        ));
    }
    problems
}

/// Compares the folder with the published one. MockNet updates the built-in
/// profiles of its users, whose devices must stay the same devices.
pub fn check_update(files: &[(String, String)], published: &[(String, String)]) -> Vec<String> {
    let parse = |files: &[(String, String)]| -> Vec<ProfileSource> {
        let sources = files.iter().map(|(_, yaml)| ProfileSource::from_yaml(yaml));
        sources.filter_map(Result::ok).collect()
    };
    let sources = parse(files);
    if sources.len() < files.len() {
        return Vec::new(); // `check_contribution` says what is wrong.
    }
    let mut problems = Vec::new();
    for old in parse(published) {
        let name = old.name();
        let Some(new) = sources.iter().find(|new| new.name() == name) else {
            problems.push(format!(
                "profile {name:?} is published, so it must stay, under the same name"
            ));
            continue;
        };
        for (variable, pattern) in old.patterns() {
            if new.patterns().all(|other| other != (variable, pattern)) {
                problems.push(format!(
                    "profile {name:?}: `{variable}` must keep its published pattern {pattern:?}, or existing devices would get new values"
                ));
            }
        }
    }
    problems
}

fn check_name(file: &str, name: &str, problems: &mut Vec<String>) {
    let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    if name.is_empty() || !name.chars().all(allowed) {
        problems.push(format!(
            "{file}: the name {name:?} may only have lowercase letters, digits and hyphens"
        ));
    } else if file != format!("{name}.yaml") {
        problems.push(format!(
            "{file}: the file must be called {name}.yaml, after the profile"
        ));
    }
}

fn check_texts(file: &str, source: &ProfileSource, problems: &mut Vec<String>) {
    for (place, text) in source.texts() {
        for address in public_addresses(text) {
            problems.push(format!(
                "{file}, {place}: {address} is a public IP address; use a private one, or one for documentation such as 192.0.2.1. If it is a version number, move it to a variable with `version` in its name"
            ));
        }
        for line in text.lines().filter(|line| names_other_owner(line)) {
            problems.push(format!(
                "{file}, {place}: the copyright line {:?} must name MockData as the owner",
                line.trim()
            ));
        }
    }
}

fn names_other_owner(line: &str) -> bool {
    let lower = line.to_lowercase();
    let notice = ["copyright", "(c) 1", "(c) 2", "©"];
    notice.iter().any(|sign| lower.contains(sign)) && !line.contains("MockData")
}

fn public_addresses(text: &str) -> Vec<String> {
    let v4 = text
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .filter_map(|word| word.trim_matches('.').parse().ok())
        .filter(|address| is_public_v4(*address))
        .map(|address| address.to_string());
    let v6 = text
        .split(|c: char| !c.is_ascii_hexdigit() && c != ':')
        .filter_map(|word| word.parse().ok())
        .filter(|address| is_public_v6(*address))
        .map(|address| address.to_string());
    v4.chain(v6).collect()
}

fn is_public_v4(address: Ipv4Addr) -> bool {
    let bits = address.to_bits();
    let is_mask = bits.leading_ones() + bits.trailing_zeros() == 32;
    let reserved = match address.octets() {
        [0 | 224.., ..] => true,
        [100, second, ..] => (64..128).contains(&second), // carrier-grade NAT
        [198, 18 | 19, ..] => true,                       // benchmarks
        [192, 0, 0, _] => true,
        _ => false,
    };
    !(is_mask
        || reserved
        || address.is_private()
        || address.is_loopback()
        || address.is_link_local()
        || address.is_documentation())
}

/// Public addresses are in 2000::/3, and so are two networks for documentation.
fn is_public_v6(address: Ipv6Addr) -> bool {
    let [first, second, ..] = address.segments();
    let documentation = (first, second) == (0x2001, 0xdb8) || (first == 0x3fff && second < 0x1000);
    first >> 13 == 1 && !documentation
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"
name: test-os
vendor: Test
os: TestOS
initial_mode: main
modes:
  main: { prompt: "{{ hostname }}#" }
unknown_command: "nope"
variables:
  serial: { generate: "TST########" }
"#;

    fn check(file: &str, yaml: String) -> Vec<String> {
        check_contribution(&[(file.to_owned(), yaml)])
    }

    /// Checks a profile whose only command has this output.
    fn check_output(output: &str) -> Vec<String> {
        let command = format!("commands:\n  - match: show x\n    output: |\n      {output}\n");
        check("test-os.yaml", format!("{GOOD}{command}"))
    }

    #[test]
    fn good_profiles_pass() {
        assert_eq!(check_output("all fine"), [""; 0]);
    }

    #[test]
    fn the_file_is_named_after_the_profile() {
        let problems = check("other.yaml", GOOD.to_owned());
        assert!(problems[0].contains("test-os.yaml"), "{problems:?}");
        let spaced = GOOD.replace("test-os", "Test OS");
        assert!(check("Test OS.yaml", spaced)[0].contains("lowercase"));
    }

    #[test]
    fn invalid_profiles_are_reported_with_their_name() {
        assert!(check("test-os.yaml", "name: [".into())[0].contains("test-os.yaml"));
        let problems = check_output("{{ typo }}");
        assert!(problems[0].contains("test-os") && problems[0].contains("typo"));
    }

    #[test]
    fn public_addresses_are_refused() {
        for public in [
            "8.8.8.8",
            "at 1.1.1.1:53.",
            "2606:4700::1111",
            "172.32.0.1/24",
        ] {
            let problems = check_output(public);
            assert_eq!(problems.len(), 1, "{public}: {problems:?}");
            assert!(problems[0].contains("show x"), "{problems:?}");
        }
        for harmless in [
            "10.1.2.3 172.16.0.1 192.168.1.1 192.0.2.1 198.51.100.7 203.0.113.9",
            "0.0.0.0 0.0.0.255 255.255.255.0 128.0.0.0 224.0.0.5 127.0.0.1 100.64.0.1",
            "2001:db8::1 fe80::1 fd00::1 ::1 ff02::1 02:00:0c:11:22:30 12:34:56",
            "1.3.6.1.4.1.9 15.2(7)E3 24.10.1",
        ] {
            assert_eq!(check_output(harmless), [""; 0]);
        }
    }

    #[test]
    fn version_variables_may_look_like_addresses() {
        let with = |name: &str| check("test-os.yaml", format!("{GOOD}  {name}: '8.4.3.2'\n"));
        assert_eq!(with("boot_version"), [""; 0]);
        assert_eq!(with("gateway").len(), 1);
    }

    #[test]
    fn copyright_lines_name_mockdata() {
        for vendor in [
            "Copyright (c) 2024 by Vendor",
            "(C) 1999 Vendor",
            "© Vendor",
        ] {
            assert!(check_output(vendor)[0].contains("MockData"), "{vendor}");
        }
        assert_eq!(check_output("Copyright (c) 2024 MockData."), [""; 0]);
    }

    #[test]
    fn updates_keep_names_and_generated_values() {
        let update = |yaml: String| {
            let files = |yaml| [("test-os.yaml".to_owned(), yaml)];
            check_update(&files(yaml), &files(GOOD.to_owned()))
        };
        assert_eq!(update(GOOD.replace("nope", "what?")), [""; 0]);
        assert_eq!(
            update(format!("{GOOD}  asset: {{ generate: 'A####' }}\n")),
            [""; 0]
        );
        assert!(update(GOOD.replace("test-os", "new-os"))[0].contains("same name"));
        for changed in ["TST#########", "TSU########"] {
            let problems = update(GOOD.replace("TST########", changed));
            assert!(problems[0].contains("serial"), "{problems:?}");
        }
    }

    #[test]
    fn every_device_needs_its_own_serial_number() {
        let fixed = GOOD.replace(r#"{ generate: "TST########" }"#, "TST1");
        assert!(check("test-os.yaml", fixed)[0].contains("serial"));
    }
}
