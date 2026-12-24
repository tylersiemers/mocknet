"use client";

import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useRouter, useSearchParams } from "next/navigation";
import { useState } from "react";

import type { Command } from "@/lib/api/client";
import { draftSaved, setDraft, useDraft } from "@/lib/drafts";
import { plural } from "@/lib/format";
import { parse } from "@/lib/profile-yaml";
import {
  deleteProfile,
  devicePage,
  fetchYaml,
  restoreProfile,
  saveProfile,
  useBuiltInProfiles,
  useChange,
  useProfileChain,
  useProfiles,
  useProfileYaml,
  useTrial,
} from "@/lib/queries";

import {
  CommandsTab,
  type Editor,
  GeneralTab,
  ModesTab,
  VariablesTab,
} from "./profile-sections";
import { Terminal, useSettled } from "./terminal";
import {
  Badge,
  Button,
  buttonClass,
  Card,
  classes,
  CodeArea,
  Confirm,
  Empty,
  Failure,
  Field,
  Input,
  Notice,
  PageHeader,
  Select,
} from "./ui";

const TABS = ["Commands", "Modes", "Variables", "General", "YAML"] as const;
type Tab = (typeof TABS)[number];

function LivePreview({
  name,
  yaml,
  line,
  onLine,
}: {
  name: string;
  yaml: string;
  line: string;
  onLine: (line: string) => void;
}) {
  const [mode, setMode] = useState("");
  const [device, setDevice] = useState("");
  const samples = useQuery(devicePage({ profile: name }, { sort: "id" }, 0));
  const devices = samples.data?.items.slice(0, 20) ?? [];
  const deviceId = device ? Number(device) : devices[0]?.id;
  const request = { yaml, command: line, mode: mode || undefined, deviceId };
  const settled = useSettled(JSON.stringify(request));
  const trial = useTrial(JSON.parse(settled));
  return (
    <Card title="Live preview" note="Includes unsaved changes">
      <div className="space-y-3 p-4">
        <div className="grid grid-cols-2 gap-3">
          <Field label="Device">
            <Select
              value={device || (devices[0]?.id ?? "")}
              onChange={(event) => setDevice(event.target.value)}
            >
              {devices.length === 0 && <option value="">A made-up device</option>}
              {devices.map(({ id, hostname }) => (
                <option key={id} value={id}>
                  {hostname}
                </option>
              ))}
            </Select>
          </Field>
          <Field label="Mode">
            <Select value={mode} onChange={(event) => setMode(event.target.value)}>
              <option value="">After login</option>
              {trial.data?.modes.map((mode) => (
                <option key={mode}>{mode}</option>
              ))}
            </Select>
          </Field>
        </div>
        <Field label="Type a command">
          <Input
            value={line}
            onChange={(event) => onLine(event.target.value)}
            className="font-mono text-[13px]"
          />
        </Field>
        <Terminal command={line} preview={trial.data} error={trial.error} own={name} tall />
      </div>
    </Card>
  );
}

function Loaded({ name, stored }: { name: string; stored: string }) {
  const router = useRouter();
  const client = useQueryClient();
  const draft = useDraft(name);
  const yaml = draft?.yaml ?? stored;
  const [tab, setTab] = useState<Tab>("Commands");
  const [selected, setSelected] = useState(0);
  const [line, setLine] = useState("show version");
  const [open, setOpen] = useState<"delete" | "discard" | "conflict" | "restore">();
  const [saved, setSaved] = useState(false);
  const summary = useProfiles().data?.find((profile) => profile.name === name);
  const builtIn = useBuiltInProfiles().data?.find((profile) => profile.name === name);
  const save = useChange((yaml: string) => saveProfile(name, yaml));

  const parsed = parse(yaml);
  const parents = useProfileChain(parsed.ok ? parsed.source.extends : undefined);
  const change = (next: string) => {
    setSaved(false);
    save.reset();
    setDraft(name, { base: draft?.base ?? stored, yaml: next });
  };
  const store = async () => {
    await save.mutateAsync(yaml);
    draftSaved(name, yaml);
    setSaved(true);
  };
  const trySave = async () => {
    try {
      // Another tab, or the API, may have changed the profile meanwhile.
      if (draft && (await fetchYaml(name)) !== draft.base) setOpen("conflict");
      else await store();
    } catch {
      // Shown through `save.error`.
    }
  };
  const select = (index: number, command?: Command) => {
    setSelected(index);
    if (typeof command?.match === "string") setLine(command.match);
  };

  let content;
  if (tab === "YAML") {
    content = (
      <CodeArea
        aria-label="Profile as YAML"
        rows={34}
        value={yaml}
        onChange={(event) => change(event.target.value)}
      />
    );
  } else if (!parsed.ok) {
    content = (
      <Notice>
        {parsed.error}
        {"\n\n"}Correct this in the YAML tab first.
      </Notice>
    );
  } else {
    const chain = parents.data ?? [];
    const modes = new Set(
      [parsed.source, ...chain.map(({ source }) => source)].flatMap((source) =>
        Object.keys(source.modes ?? {}),
      ),
    );
    const editor: Editor = {
      yaml,
      source: parsed.source,
      parents: chain,
      modes: [...modes],
      onChange: change,
    };
    content = (
      <>
        {tab === "Commands" && (
          <CommandsTab editor={editor} selected={selected} onSelect={select} />
        )}
        {tab === "Modes" && <ModesTab editor={editor} />}
        {tab === "Variables" && <VariablesTab editor={editor} />}
        {tab === "General" && <GeneralTab editor={editor} />}
      </>
    );
  }
  const close = () => setOpen(undefined);
  const users = summary?.devices ?? 0;
  return (
    <div className="mx-auto max-w-[1800px] space-y-4 p-5">
      <PageHeader
        title={name}
        note={
          <span className="flex items-center gap-2">
            {parsed.ok && parsed.source.extends && <>extends {parsed.source.extends}, </>}
            used by {plural(users, "device")}
            {draft && <Badge tone="warn">Unsaved changes</Badge>}
            {saved && !draft && <Badge tone="good">Saved</Badge>}
          </span>
        }
      >
        <a
          download={`${name}.yaml`}
          href={`/api/v1/profiles/${encodeURIComponent(name)}/yaml`}
          className={buttonClass()}
        >
          Export YAML
        </a>
        {builtIn && (builtIn.state !== "unchanged" || builtIn.update_skipped) && (
          <Button onClick={() => setOpen("restore")}>Restore built-in</Button>
        )}
        <Button look="danger" onClick={() => setOpen("delete")}>
          Delete
        </Button>
        <Button disabled={!draft} onClick={() => setOpen("discard")}>
          Discard changes
        </Button>
        <Button look="primary" disabled={!draft || save.isPending} onClick={trySave}>
          {save.isPending ? "Saving…" : "Save"}
        </Button>
      </PageHeader>
      <Failure error={save.error} />
      {builtIn?.update_skipped && (
        <Notice tone="accent">
          This version of MockNet has an update for this profile, but it does not
          fit your devices, your other profiles or your changes. MockNet tries
          again at the next start, and its log says what is in the way.
        </Notice>
      )}
      <div className="grid items-start gap-4 xl:grid-cols-[minmax(0,1fr)_minmax(24rem,34%)]">
        <div className="min-w-0 rounded-lg border border-line bg-surface">
          <div role="tablist" className="flex gap-1 border-b border-line px-3">
            {TABS.map((name) => (
              <button
                key={name}
                type="button"
                role="tab"
                aria-selected={tab === name}
                onClick={() => setTab(name)}
                className={classes(
                  "-mb-px border-b-2 px-3 py-2.5 font-medium",
                  tab === name
                    ? "border-accent"
                    : "border-transparent text-muted hover:text-ink",
                )}
              >
                {name}
              </button>
            ))}
          </div>
          <div role="tabpanel" className="p-4">
            {content}
          </div>
        </div>
        <div className="min-w-0 xl:sticky xl:top-5">
          <LivePreview name={name} yaml={yaml} line={line} onLine={setLine} />
        </div>
      </div>
      {open === "discard" && (
        <Confirm
          title="Discard your changes?"
          action="Discard changes"
          onConfirm={async () => {
            setDraft(name, undefined);
            save.reset();
            await client.invalidateQueries({ queryKey: ["profiles"] });
          }}
          onClose={close}
        >
          The profile goes back to how it was last saved.
        </Confirm>
      )}
      {open === "conflict" && (
        <Confirm
          title="Overwrite newer changes?"
          action="Overwrite"
          onConfirm={store}
          onClose={close}
        >
          This profile was changed somewhere else since you started editing.
          Saving replaces that change with your version. To keep it, cancel and
          copy your edits from the YAML tab before you discard them.
        </Confirm>
      )}
      {open === "restore" && (
        <Confirm
          title={`Restore the built-in ${name}?`}
          action="Restore"
          onConfirm={async () => {
            await restoreProfile(name);
            setDraft(name, undefined);
            save.reset();
            setSaved(false);
            await client.invalidateQueries({ queryKey: ["profiles"] });
          }}
          onClose={close}
        >
          {builtIn?.state === "replaced"
            ? "The profile that comes with MockNet takes the place of yours."
            : "The profile becomes the one that comes with this version of MockNet, without your changes."}{" "}
          This cannot be undone. Export it first if you may need it again.
        </Confirm>
      )}
      {open === "delete" && (
        <Confirm
          title={`Delete profile ${name}?`}
          action="Delete"
          onConfirm={async () => {
            await deleteProfile(name);
            setDraft(name, undefined);
            // Not invalidated: this page would ask for the deleted profile.
            client.removeQueries({ queryKey: ["profiles"] });
            router.replace("/profiles/");
          }}
          onClose={close}
        >
          {users > 0
            ? `${plural(users, "device")} still use it, so MockNet will refuse.`
            : "This cannot be undone. Export it first if you may need it again."}
        </Confirm>
      )}
    </div>
  );
}

export function ProfileEditor() {
  const name = useSearchParams().get("name") ?? "";
  const yaml = useProfileYaml(name);
  if (yaml.data !== undefined) {
    return <Loaded key={name} name={name} stored={yaml.data} />;
  }
  return (
    <div className="p-5">
      {yaml.error ? <Failure error={yaml.error} /> : <Empty>Loading…</Empty>}
    </div>
  );
}
