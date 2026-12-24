import { execFile } from "node:child_process";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";

import { expect, type Page, test } from "@playwright/test";

const run = promisify(execFile);

/** Runs one command on a device with the real SSH client. */
async function ssh(port: number, command: string): Promise<string> {
  const askpass = join(mkdtempSync(join(tmpdir(), "askpass-")), "askpass");
  writeFileSync(askpass, "#!/bin/sh\necho mocknet\n", { mode: 0o700 });
  const options = [
    ["StrictHostKeyChecking", "no"],
    ["UserKnownHostsFile", "/dev/null"],
    ["PubkeyAuthentication", "no"],
    ["LogLevel", "ERROR"],
  ].flatMap(([name, value]) => ["-o", `${name}=${value}`]);
  const env = { ...process.env, SSH_ASKPASS: askpass, SSH_ASKPASS_REQUIRE: "force" };
  const args = ["-F", "/dev/null", ...options, "-p", String(port), "admin@127.0.0.1", command];
  const { stdout } = await run("ssh", args, { env, timeout: 10_000 });
  return stdout.replaceAll("\r\n", "\n");
}

const dialog = (page: Page) => page.getByRole("dialog");
const row = (page: Page, text: string) =>
  page.getByRole("row").filter({ hasText: text });

test.beforeEach(({ page }) => {
  // Anything the browser complains about is a mistake.
  page.on("pageerror", (error) => {
    throw error;
  });
});

test("an unmatched command can be added to the profile or the device", async ({ page }) => {
  await ssh(21000, "show clock detail | include UTC");
  await ssh(21001, "show users");
  await page.goto("/");
  await expect(page.getByText("1,000 devices")).toBeVisible();
  await expect(page.getByText("Live", { exact: true })).toBeVisible();

  await row(page, "show clock detail").getByRole("button", { name: "To profile" }).click();
  const command = dialog(page).getByLabel("Command", { exact: true });
  await expect(command).toHaveValue("show clock detail");
  await dialog(page).getByLabel("Output", { exact: true }).fill("12:00 UTC on {{ hostname }}\nsecond line\n");
  await expect(dialog(page).getByTestId("terminal")).toContainText("12:00 UTC on dev-00001");
  await dialog(page).getByRole("button", { name: "Save command" }).click();
  await expect(dialog(page)).toBeHidden();
  await expect(row(page, "show clock detail")).toBeHidden();
  // Another device of the profile answers, too, and pipes work.
  expect(await ssh(21001, "show clock detail | include UTC")).toBe("12:00 UTC on dev-00002\n");

  await row(page, "show users").getByRole("button", { name: "To device" }).click();
  await dialog(page).getByLabel("Output", { exact: true }).fill("only {{ hostname }}");
  await dialog(page).getByRole("button", { name: "Save command" }).click();
  await expect(row(page, "show users")).toBeHidden();
  expect(await ssh(21001, "show users")).toBe("only dev-00002\n");
  expect(await ssh(21000, "show users")).toContain("Invalid input");

  // The profile kept its comments.
  const yaml = await (await page.request.get("/api/v1/profiles/cisco-ios/yaml")).text();
  expect(yaml).toContain("# Automation libraries send these at login");
});

test("a mistake in a template is explained and not saved", async ({ page }) => {
  await page.goto("/devices/detail/?id=3");
  await page.getByRole("button", { name: "Add command" }).click();
  await dialog(page).getByLabel("Command", { exact: true }).fill("show x");
  await dialog(page).getByLabel("Output", { exact: true }).fill("{{ nothing }}");
  await expect(dialog(page).getByRole("alert")).toContainText("nothing");
  await dialog(page).getByRole("button", { name: "Save command" }).click();
  await expect(dialog(page).getByRole("alert")).toHaveCount(2);
  await page.keyboard.press("Escape");
  await expect(dialog(page)).toBeHidden();
  await expect(page.getByText("This device answers like every other")).toBeVisible();
});

test("the table scrolls through all devices but renders only a few", async ({ page }) => {
  await page.goto("/devices/");
  const table = page.getByTestId("devices");
  await expect(row(page, "dev-00001")).toBeVisible();
  await table.evaluate((element) => element.scrollTo(0, element.scrollHeight));
  await expect(row(page, "dev-01000")).toBeVisible();
  expect(await page.getByRole("row").count()).toBeLessThan(80);

  await page.getByRole("button", { name: "Hostname" }).click();
  await page.getByRole("button", { name: "Hostname" }).click();
  await expect(page.getByRole("row").nth(1)).toContainText("dev-01000");
  await page.getByLabel("Search").fill("0099");
  await expect(page.getByText("11 devices")).toBeVisible();
  await page.getByLabel("Search").fill("no such device");
  await expect(page.getByText("No device matches.")).toBeVisible();
});

test("devices are created, tagged, disabled and deleted in bulk", async ({ page }) => {
  await page.goto("/devices/");
  await page.getByRole("button", { name: "Create many" }).click();
  await dialog(page).getByLabel("Number of devices").fill("20");
  await dialog(page).getByLabel("First port").fill("23000");
  await dialog(page).getByLabel("Profile 1", { exact: true }).selectOption("cisco-ios");
  await dialog(page).getByRole("button", { name: "Mix in another profile" }).click();
  await dialog(page).getByLabel("Profile 2", { exact: true }).selectOption("nokia-sros");
  await dialog(page).getByLabel("Hostname pattern").fill("{role}-{n}");
  await dialog(page).getByLabel("Values for {role}").fill("core, edge");
  await dialog(page).getByLabel("Tags").fill("fresh");
  await dialog(page).getByRole("button", { name: "Create devices" }).click();
  await expect(page.getByText("20 devices created on ports 23000 to 23019.")).toBeVisible();
  expect(await ssh(23000, "show version")).toContain("core-1001 uptime");

  await page.getByLabel("Filter by tag").selectOption("fresh");
  await expect(page.getByText("20 devices", { exact: true })).toBeVisible();
  await page.getByLabel("Select all 20").click();
  await expect(page.getByText("20 devices selected")).toBeVisible();
  await page.getByRole("button", { name: "Add tags" }).click();
  await dialog(page).getByLabel("Tags").fill("second");
  await dialog(page).getByRole("button", { name: "Add tags" }).click();
  await expect(row(page, "core-1001")).toContainText("second");

  await page.getByRole("button", { name: "Disable" }).click();
  await expect(page.getByText("20 devices disabled.")).toBeVisible();
  await expect(row(page, "core-1001")).toContainText("Disabled");
  await expect(ssh(23000, "show version")).rejects.toThrow("refused");

  // Another filter must not leave hidden devices selected.
  await page.getByLabel("Search").fill("core");
  await expect(page.getByRole("toolbar")).toBeHidden();
  await expect(page.getByText("10 devices", { exact: true })).toBeVisible();
  await page.getByLabel("Select all 10").click();
  await page.getByRole("button", { name: "Delete" }).click();
  await dialog(page).getByRole("button", { name: "Delete" }).click();
  await expect(page.getByText("10 devices deleted.")).toBeVisible();
  await page.getByRole("button", { name: "Clear filters" }).click();
  await expect(page.getByText("1,010 devices", { exact: true })).toBeVisible();
});

test("a device can be changed and shows what clients did", async ({ page }) => {
  await ssh(21004, "show inventory");
  await page.goto("/devices/detail/?id=5");
  await expect(page.getByText("ssh -p 21004 admin@127.0.0.1")).toBeVisible();
  await expect(page.getByRole("listitem").filter({ hasText: "show inventory" })).toBeVisible();

  await row(page, "show inventory").getByRole("button", { name: "Override" }).click();
  await dialog(page).getByLabel("Output", { exact: true }).fill("mine");
  await dialog(page).getByRole("button", { name: "Save command" }).click();
  await expect(page.getByText("Overridden by a custom command")).toBeVisible();

  await page.getByRole("button", { name: "Edit variable version" }).click();
  await dialog(page).getByLabel("Value on this device").fill("99.1");
  await dialog(page).getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Set here")).toBeVisible();
  await page.getByRole("button", { name: "Run" }).click();
  await expect(page.getByTestId("terminal")).toContainText("Version 99.1");
  expect(await ssh(21004, "show inventory")).toBe("mine\n");

  await page.getByRole("button", { name: "Edit", exact: true }).first().click();
  await dialog(page).getByLabel("Hostname").fill("dev-00006");
  await dialog(page).getByRole("button", { name: "Save" }).click();
  await expect(dialog(page).getByRole("alert")).toContainText("already");
  await dialog(page).getByLabel("Hostname").fill("renamed");
  await dialog(page).getByRole("button", { name: "Save" }).click();
  await expect(page.getByRole("heading", { name: "renamed", exact: true })).toBeVisible();

  await page.getByRole("button", { name: "Delete" }).first().click();
  await dialog(page).getByRole("button", { name: "Delete" }).click();
  await expect(page).toHaveURL(/\/devices\/$/);
  await page.getByLabel("Search").fill("renamed");
  await expect(page.getByText("No device matches.")).toBeVisible();
});

test("a new vendor is created, edited with a live preview, and saved", async ({ page }) => {
  await page.goto("/profiles/");
  await page.getByRole("button", { name: "New profile" }).click();
  await dialog(page).getByLabel("Name").fill("acme");
  await dialog(page).getByLabel("Vendor").fill("Acme");
  await dialog(page).getByLabel("Operating system").fill("AcmeOS");
  await dialog(page).getByRole("button", { name: "Create profile" }).click();
  await expect(page).toHaveURL(/name=acme/);

  const terminal = page.getByTestId("terminal");
  await expect(terminal).toContainText("sample-00001 runs version 1.0");
  await page.getByLabel("Output", { exact: true }).fill("AcmeOS {{ version }}, serial {{ serial }}\n");
  await expect(page.getByRole("main").getByRole("alert")).toContainText("serial");
  await page.getByRole("tab", { name: "Variables" }).click();
  await page.getByLabel("Name of the new variable").fill("serial");
  await page.getByRole("button", { name: "Add variable" }).click();
  await page.getByLabel("Value of serial").fill("ACME######");
  await page.getByRole("checkbox", { name: "Generated" }).last().check();
  await expect(terminal).toContainText(/AcmeOS 1\.0, serial ACME\d{6}/);

  await page.getByRole("tab", { name: "Modes" }).click();
  await page.getByLabel("Prompt of mode main").fill("[{{ hostname }}] ");
  await page.getByLabel("Name of the new mode").fill("shell");
  await page.getByRole("button", { name: "Add mode" }).click();
  await page.getByRole("button", { name: "Add transition" }).click();
  await page.getByLabel("Command of transition 1").fill("start shell");
  await expect(terminal).toContainText("[sample-00001] show version");
  await page.getByLabel("Type a command").fill("start shell");
  await expect(page.getByText("Mode afterwards: shell")).toBeVisible();

  // Edits survive a look at another page.
  await page.getByRole("link", { name: "Dashboard" }).click();
  await page.getByRole("link", { name: "Profiles" }).click();
  await page.getByRole("link", { name: "acme" }).click();
  await expect(page.getByText("Unsaved changes", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText("Saved", { exact: true })).toBeVisible();

  // A change made elsewhere is not overwritten without asking.
  await page.getByRole("tab", { name: "General" }).click();
  await page.getByLabel("Ansible platform").fill("acme.os.os");
  const url = "/api/v1/profiles/acme/yaml";
  const theirs = `${await (await page.request.get(url)).text()}# theirs\n`;
  await page.request.put("/api/v1/profiles/acme", {
    data: theirs,
    headers: { "content-type": "application/yaml" },
  });
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(dialog(page)).toContainText("Overwrite newer changes?");
  await dialog(page).getByRole("button", { name: "Overwrite" }).click();
  await expect(page.getByText("Saved", { exact: true })).toBeVisible();
  const stored = await (await page.request.get(url)).text();
  expect(stored).toContain("ansible_network_os: acme.os.os");
  expect(stored).not.toContain("# theirs");

  await page.getByRole("button", { name: "Delete", exact: true }).click();
  await dialog(page).getByRole("button", { name: "Delete" }).click();
  await expect(page).toHaveURL(/\/profiles\/$/);
  await expect(page.getByRole("link", { name: "acme" })).toBeHidden();
});

test("profiles are imported from YAML", async ({ page }) => {
  await page.goto("/profiles/");
  const file = (text: string) => ({
    name: "child.yaml",
    mimeType: "application/yaml",
    buffer: Buffer.from(text),
  });
  const picker = page.getByLabel("Profile file");
  await picker.setInputFiles(file("{ name: child, extends: nobody }"));
  await expect(page.getByRole("main").getByRole("alert")).toContainText("nobody");
  await picker.setInputFiles(file("{ name: child, extends: cisco-ios }"));
  await expect(page.getByText("Profile child imported.")).toBeVisible();
  await picker.setInputFiles(file("{ name: child, extends: cisco-ios, os: Other }"));
  await dialog(page).getByRole("button", { name: "Replace" }).click();
  await expect(row(page, "child")).toContainText("Other");
});

test("a built-in profile is edited, restored, deleted and brought back", async ({ page }) => {
  const url = "/api/v1/profiles/mynewos-edge";
  const original = await (await page.request.get(`${url}/yaml`)).text();
  await page.request.put(url, {
    data: `${original}# edited\n`,
    headers: { "content-type": "application/yaml" },
  });
  await page.goto("/profiles/");
  await expect(row(page, "mynewos-edge")).toContainText("Built-in Edited");
  await expect(row(page, "nokia-sros")).not.toContainText("Edited");
  await page.getByRole("link", { name: "mynewos-edge" }).click();
  await page.getByRole("button", { name: "Restore built-in" }).click();
  await dialog(page).getByRole("button", { name: "Restore" }).click();
  await expect(page.getByRole("button", { name: "Restore built-in" })).toBeHidden();
  expect(await (await page.request.get(`${url}/yaml`)).text()).toBe(original);

  await page.getByRole("button", { name: "Delete", exact: true }).click();
  await dialog(page).getByRole("button", { name: "Delete" }).click();
  await expect(page.getByRole("link", { name: "mynewos-edge" })).toBeHidden();
  await page.getByRole("button", { name: "Restore mynewos-edge" }).click();
  await expect(page.getByRole("link", { name: "mynewos-edge" })).toBeVisible();
  await expect(page.getByText("Deleted built-in profiles")).toBeHidden();
});

test("faults are created, applied to devices, seen and turned off", async ({ page }) => {
  await page.goto("/faults/");
  await expect(page.getByText("Every device answers quickly and correctly.")).toBeVisible();
  await page.getByRole("button", { name: "New policy" }).click();
  await dialog(page).getByLabel("Name").fill("down");
  await expect(dialog(page).getByRole("button", { name: "Create policy" })).toBeDisabled();
  await dialog(page).getByLabel("Refused connections").check();
  await dialog(page).getByLabel("Share of refused connections").fill("100");
  await dialog(page).getByRole("button", { name: "Create policy" }).click();
  await expect(row(page, "down")).toContainText("Refuses 100% of connections");
  await expect(row(page, "down")).toContainText("Nothing yet");

  await page.getByRole("button", { name: "New policy" }).click();
  await dialog(page).getByLabel("Name").fill("slow lab");
  await dialog(page).getByLabel("Response delay").check();
  await dialog(page).getByLabel("Shortest delay").fill("700");
  await dialog(page).getByLabel("Longest delay").fill("700");
  await dialog(page).getByLabel("Tags").fill("lab");
  await dialog(page).getByRole("button", { name: "Create policy" }).click();
  await expect(row(page, "slow lab")).toContainText("Answers after 700 ms");
  let started = Date.now();
  expect(await ssh(21010, "show version")).toContain("dev-00011");
  expect(Date.now() - started).toBeGreaterThan(700);

  await page.getByRole("link", { name: "Devices" }).click();
  await page.getByLabel("Search").fill("dev-00014");
  await page.getByLabel("Select dev-00014").check();
  await page.getByRole("button", { name: "Faults" }).click();
  await dialog(page).getByLabel("Fault policy").selectOption("down");
  await dialog(page).getByRole("button", { name: "Apply" }).click();
  await expect(page.getByText("down applied to 1 device.")).toBeVisible();
  await expect(ssh(21013, "show version")).rejects.toThrow("refused");
  await row(page, "dev-00014").getByRole("link").click();
  await expect(row(page, "Refuses 100% of connections")).toContainText("down");
  await expect(row(page, "Answers after 700 ms")).toContainText("slow lab");

  await page.getByRole("link", { name: "Faults", exact: true }).click();
  await row(page, "down").getByRole("button", { name: "Edit" }).click();
  await expect(dialog(page).getByLabel("Device IDs")).toHaveValue("14");
  await dialog(page).getByLabel("Refused connections", { exact: true }).uncheck();
  await dialog(page).getByLabel("Failed logins").check();
  await dialog(page).getByLabel("Share of failed logins").fill("100");
  await dialog(page).getByRole("button", { name: "Save" }).click();
  await expect(row(page, "down")).toContainText("Rejects 100% of logins");
  await expect(ssh(21013, "show version")).rejects.toThrow("Permission denied");
  const rejected = page.locator("dl > div").filter({ hasText: "Logins rejected" });
  await expect(rejected.locator("dd")).toHaveText("1");

  await row(page, "down").getByRole("button", { name: "Delete" }).click();
  await dialog(page).getByRole("button", { name: "Delete" }).click();
  await row(page, "slow lab").getByRole("button", { name: "Turn off" }).click();
  await expect(row(page, "slow lab").getByText("Off", { exact: true })).toBeVisible();
  started = Date.now();
  expect(await ssh(21013, "show version")).toContain("dev-00014");
  expect(Date.now() - started).toBeLessThan(700);
});
