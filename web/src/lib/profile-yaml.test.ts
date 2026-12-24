import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

import type { ProfileSource } from "./api/client";
import { newProfile, parse, putCommand, set, trialProfile } from "./profile-yaml";

const cisco = readFileSync("../profiles/cisco-ios.yaml", "utf8");

function source(yaml: string): ProfileSource {
  const parsed = parse(yaml);
  if (!parsed.ok) throw new Error(parsed.error);
  return parsed.source;
}

describe("reading", () => {
  it("keeps unquoted values as they are written", () => {
    const { variables, paging, commands } = source(
      "{ name: p, variables: { version: 1.10, on: yes }, paging: { prompt: x, default_lines: 24 }, commands: [{ match: a, output: 007, raw: true }] }",
    );
    expect(variables).toEqual({ version: "1.10", on: "yes" });
    expect(paging?.default_lines).toBe(24);
    expect(commands?.[0]).toEqual({ match: "a", output: "007", raw: true });
  });

  it("reports mistakes", () => {
    expect(parse("name: [").ok).toBe(false);
    expect(parse("just text").ok).toBe(false);
    expect(parse("").ok).toBe(false);
  });
});

describe("editing", () => {
  it("keeps comments and everything else", () => {
    const edited = set(cisco, ["variables", "version"], "16.1");
    expect(edited).toContain("# '#' = digit, '@' = uppercase letter or digit");
    expect(edited).toContain("# Automation libraries send these at login");
    const [before, after] = [source(cisco), source(edited)];
    expect(after.variables).toEqual({ ...before.variables, version: "16.1" });
    expect({ ...after, variables: null }).toEqual({ ...before, variables: null });
  });

  it.each([
    "one line",
    "two\nlines\n",
    "  leading spaces\n\n  stay\n",
    "no newline at the end\nof this",
    "trailing newlines\n\n\n",
    "\n\nfirst lines empty",
    "tabs\there\nand # hashes: {{ colons }}\n",
    "trailing space \non a line \n",
    " ",
    "",
    "yes",
    "1.10",
    "- dash",
    "'quoted' \"twice\"",
  ])("output survives unchanged: %j", (output) => {
    const added = putCommand(cisco, { match: "show x", output });
    expect(source(added).commands?.at(-1)).toEqual({ match: "show x", output });
    const changed = putCommand(cisco, { match: "show version", output }, 0);
    expect(source(changed).commands?.[0]).toEqual({ match: "show version", output });
    // As a value next to others on one line.
    const inline = set(cisco, ["modes", "user", "prompt"], output);
    expect(source(inline).modes?.user.prompt).toBe(output);
  });

  it("changes only the fields that differ", () => {
    const command = source(cisco).commands![0];
    expect(putCommand(cisco, command, 0)).toBe(cisco);
    const limited = putCommand(cisco, { ...command, modes: ["user"], raw: true }, 0);
    expect(source(limited).commands?.[0]).toEqual({ ...command, modes: ["user"], raw: true });
    const back = putCommand(limited, command, 0);
    expect(source(back)).toEqual(source(cisco));
  });

  it("turns text into a regex and back", () => {
    const regex = { match: { regex: "show (a|b)" }, output: "x" };
    const changed = putCommand(cisco, regex, 0);
    expect(source(changed).commands?.[0]).toEqual(regex);
    const back = putCommand(changed, { match: "show a", output: "x" }, 0);
    expect(source(back).commands?.[0].match).toBe("show a");
  });

  it("creates and removes sections", () => {
    const bare = "name: p # mine\nextends: q\n";
    const added = putCommand(bare, { match: "a", output: "1\n2\n" });
    expect(added).toBe(
      "name: p # mine\nextends: q\ncommands:\n  - match: a\n    output: |\n      1\n      2\n",
    );
    expect(set(added, ["commands", 0], undefined)).toBe(bare);
    expect(set(bare, ["vendor"], undefined)).toBe(bare);
  });
});

describe("new profiles", () => {
  it("are valid, whatever the name", () => {
    const name = 'x: "y" # z';
    const fields = { name, vendor: "V", os: "O" };
    expect(source(newProfile({ ...fields, parent: "" })).name).toBe(name);
    const child = source(newProfile({ ...fields, vendor: "", parent: "base" }));
    expect(child).toEqual({ name, extends: "base", os: "O" });
    const trial = source(trialProfile("base", { match: "a", output: "b\nc" }));
    expect(trial.extends).toBe("base");
    expect(trial.commands).toEqual([{ match: "a", output: "b\nc" }]);
  });
});
