import { expect, it } from "vitest";

import type { Credentials, DeviceSummary } from "./api/client";
import { ago, milliseconds, number, placeholders, sshCommand, words } from "./format";

it("numbers are short but exact enough", () => {
  expect([0, 0.4, 3, 9.96, 1234.5, 123_456].map(number)).toEqual([
    "0", "0.4", "3", "10", "1,235", "123.5K",
  ]);
  expect([0.123, 4.25, 38.2, 1500].map(milliseconds)).toEqual([
    "0.12 ms", "4.3 ms", "38 ms", "1.5 s",
  ]);
  expect([0, 30, 90, 7200, 200_000].map((s) => ago(0, s * 1000))).toEqual([
    "just now", "30 s ago", "1 min ago", "2 h ago", "2 d ago",
  ]);
});

it("ssh commands are safe to paste", () => {
  const device = (credentials: Credentials) =>
    ({ address: "127.0.0.1", port: 20000, credentials }) as DeviceSummary;
  expect(sshCommand(device("accept-any"))).toBe("ssh -p 20000 admin@127.0.0.1");
  const odd = { username: "a'; rm x", password: "" };
  expect(sshCommand(device(odd))).toBe(`ssh -p 20000 'a'\\''; rm x'@127.0.0.1`);
});

it("lists and placeholders are found", () => {
  expect(words(" a, b;a  c ")).toEqual(["a", "b", "c"]);
  expect(placeholders("{role}-{site}-{n:05}-{n}-{site}")).toEqual(["role", "site"]);
});
