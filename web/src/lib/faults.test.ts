import { expect, it } from "vitest";

import { describeFaults, describeTarget, percent } from "./faults";

it("faults are described in words", () => {
  const texts = (faults: Parameters<typeof describeFaults>[0]) =>
    describeFaults(faults).map(({ text }) => text);
  expect(texts({ delay: { min_ms: 100, max_ms: 1500 }, hang_rate: 0.05 })).toEqual([
    "Answers after 100 ms to 1.5 s",
    "Hangs 5% of connections",
  ]);
  expect(texts({ delay: { min_ms: 20, max_ms: 20 }, max_sessions: 1 })).toEqual([
    "Answers after 20 ms",
    "At most 1 session",
  ]);
  // Zero is a setting, too: it exempts devices from a wider policy.
  expect(texts({ drop_rate: 0, max_sessions: 0, refuse_rate: null })).toEqual([
    "Drops no sessions",
    "Any number of sessions",
  ]);
});

it("percentages keep small shares and hide rounding errors", () => {
  expect([0.07, 0.0001, 1, 0.29].map(percent)).toEqual(["7%", "0.01%", "100%", "29%"]);
});

it("targets are described in words", () => {
  const policy = { name: "p", faults: {} };
  expect(describeTarget(policy)).toBe("Nothing yet");
  expect(describeTarget({ ...policy, fleet: true })).toBe("Every device");
  expect(describeTarget({ ...policy, tags: ["a", "b"], devices: [7] })).toBe(
    "Tags a, b; 1 single device",
  );
});
