import { expect, it } from "vitest";

import type { ProfileDetail } from "./api/client";
import { withoutPipe } from "./pipes";

const profile = (name: string, pipes?: object) =>
  ({ name, source: { name, pipes } }) as ProfileDetail;

it("only pipes that the profile knows are cut off", () => {
  const chain = [profile("child"), profile("base", { include: "include" })];
  expect(withoutPipe("show log | include up|down", chain)).toBe("show log");
  expect(withoutPipe("show log | inc up", chain)).toBe("show log");
  expect(withoutPipe("show log | count", chain)).toBe("show log | count");
  expect(withoutPipe("show log | include up", [profile("other")])).toBe(
    "show log | include up",
  );
  expect(withoutPipe("| include x", chain)).toBe("| include x");
  expect(withoutPipe("show log", chain)).toBe("show log");
});
