"use client";

import { useSearchParams } from "next/navigation";
import { type FormEvent, useState } from "react";

import type { DeviceFilter } from "@/lib/api/client";
import { plural, words } from "@/lib/format";
import {
  deleteDevices,
  deviceIds,
  type Order,
  updateDevices,
  useChange,
  useIpMode,
  useProfiles,
  useTags,
} from "@/lib/queries";

import { CreateDevices } from "./create-devices";
import { DeviceTable } from "./device-table";
import { ApplyPolicyDialog } from "./fault-dialogs";
import { useSettled } from "./terminal";
import {
  Button,
  buttonClass,
  Confirm,
  Dialog,
  Failure,
  Field,
  Input,
  Notice,
  PageHeader,
  Select,
} from "./ui";

/** Leaves out what is not set, for the address bar and for exports. */
function queryText(filter: DeviceFilter): string {
  const set = Object.entries(filter).filter(([, value]) => value !== undefined);
  return new URLSearchParams(set.map(([key, value]) => [key, String(value)])).toString();
}

function TagDialog({
  add,
  count,
  save,
  onClose,
}: {
  add: boolean;
  count: number;
  save: (tags: string[]) => Promise<unknown>;
  onClose: () => void;
}) {
  const [text, setText] = useState("");
  const [error, setError] = useState<unknown>();
  const known = useTags().data ?? [];
  const submit = async (event: FormEvent) => {
    event.preventDefault();
    try {
      await save(words(text));
      onClose();
    } catch (e) {
      setError(e);
    }
  };
  return (
    <Dialog
      title={`${add ? "Add tags to" : "Remove tags from"} ${plural(count, "device")}`}
      onClose={onClose}
    >
      <form onSubmit={submit} className="space-y-4">
        <Field label="Tags" hint="Separated by spaces or commas.">
          <Input
            required
            list="known-tags"
            value={text}
            onChange={(event) => setText(event.target.value)}
          />
        </Field>
        <datalist id="known-tags">
          {known.map(({ tag }) => (
            <option key={tag} value={tag} />
          ))}
        </datalist>
        <Failure error={error} />
        <div className="flex justify-end gap-2">
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" look="primary" disabled={words(text).length === 0}>
            {add ? "Add tags" : "Remove tags"}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function ExportMenu({ filter }: { filter: DeviceFilter }) {
  const query = queryText(filter);
  const formats = [
    ["csv", "CSV"],
    ["json", "JSON"],
    ["ansible", "Ansible inventory"],
  ];
  return (
    <details
      className="relative"
      onBlur={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget)) {
          event.currentTarget.open = false;
        }
      }}
    >
      <summary className={`${buttonClass()} list-none`}>Export ▾</summary>
      <div className="absolute right-0 z-20 mt-1 w-60 rounded-md border border-line bg-surface p-1 shadow-lg">
        {formats.map(([format, label]) => (
          <a
            key={format}
            download
            href={`/api/v1/devices/export?format=${format}${query && `&${query}`}`}
            className="block rounded px-3 py-1.5 hover:bg-sunken"
          >
            {label}
          </a>
        ))}
        <p className="px-3 py-1.5 text-[13px] text-muted">
          {query ? "Only the devices that match the filters." : "All devices."}
        </p>
      </div>
    </details>
  );
}

type Open = "faults" | "create" | "create-many" | "delete" | "add-tags" | "remove-tags";

export function Devices() {
  // Links from other pages set the filters; from then on, this page does.
  const start = useSearchParams();
  const [search, setSearch] = useState(start.get("search") ?? "");
  const [profile, setProfile] = useState(start.get("profile") ?? "");
  const [tag, setTag] = useState(start.get("tag") ?? "");
  const [enabled, setEnabled] = useState(start.get("enabled") ?? "");
  const [order, setOrder] = useState<Order>({ sort: "id", descending: false });
  const [selected, setSelected] = useState<ReadonlySet<number>>(new Set());
  const [open, setOpen] = useState<Open>();
  const [done, setDone] = useState<string>();
  const [error, setError] = useState<unknown>();
  const profiles = useProfiles().data ?? [];
  const tags = useTags().data ?? [];
  const update = useChange(updateDevices);
  const remove = useChange(deleteDevices);

  const ipMode = useIpMode();

  const settledSearch = useSettled(search.trim(), 200);
  const filter: DeviceFilter = {
    search: settledSearch || undefined,
    profile: profile || undefined,
    tag: tag || undefined,
    enabled: enabled ? enabled === "true" : undefined,
  };
  const filtered = queryText(filter) !== "";

  // Hidden devices must not stay selected, or a bulk action would hit them.
  const change = (set: (value: string) => void) => (value: string) => {
    set(value);
    setSelected(new Set());
  };
  const select = (id: number, on: boolean) => {
    const next = new Set(selected);
    if (on) next.add(id);
    else next.delete(id);
    setSelected(next);
  };
  const selectAll = async (on: boolean) => {
    try {
      setSelected(new Set(on ? await deviceIds(filter) : []));
    } catch (e) {
      setError(e);
    }
  };
  const ids = [...selected];
  const enable = (enabled: boolean) => {
    setError(undefined);
    update.mutate(
      { ids, enabled },
      {
        onError: setError,
        onSuccess: ({ updated }) =>
          setDone(`${plural(updated, "device")} ${enabled ? "enabled" : "disabled"}.`),
      },
    );
  };
  const close = () => setOpen(undefined);

  return (
    <div className="flex h-full flex-col gap-3 p-5">
      <PageHeader title="Devices">
        <ExportMenu filter={filter} />
        <Button onClick={() => setOpen("create")}>Create one</Button>
        <Button look="primary" onClick={() => setOpen("create-many")}>
          Create many
        </Button>
      </PageHeader>
      <div className="flex flex-wrap items-center gap-2">
        <Input
          type="search"
          aria-label="Search"
          placeholder={`Search hostname, tag or ${ipMode ? "address" : "port"}`}
          value={search}
          onChange={(event) => change(setSearch)(event.target.value)}
          className="max-w-72"
        />
        <Select
          aria-label="Filter by profile"
          value={profile}
          onChange={(event) => change(setProfile)(event.target.value)}
          className="max-w-44"
        >
          <option value="">All profiles</option>
          {profiles.map(({ name }) => (
            <option key={name}>{name}</option>
          ))}
        </Select>
        <Select
          aria-label="Filter by tag"
          value={tag}
          onChange={(event) => change(setTag)(event.target.value)}
          className="max-w-44"
        >
          <option value="">All tags</option>
          {tags.map(({ tag }) => (
            <option key={tag}>{tag}</option>
          ))}
        </Select>
        <Select
          aria-label="Filter by state"
          value={enabled}
          onChange={(event) => change(setEnabled)(event.target.value)}
          className="max-w-36"
        >
          <option value="">Any state</option>
          <option value="true">Enabled</option>
          <option value="false">Disabled</option>
        </Select>
        {filtered && (
          <Button
            look="quiet"
            onClick={() => {
              for (const set of [setSearch, setProfile, setTag, setEnabled]) set("");
              setSelected(new Set());
            }}
          >
            Clear filters
          </Button>
        )}
        {selected.size > 0 && (
          <div
            role="toolbar"
            aria-label="Selected devices"
            className="ml-auto flex flex-wrap items-center gap-2"
          >
            <strong className="mr-1">{plural(selected.size, "device")} selected</strong>
            <Button small disabled={update.isPending} onClick={() => enable(true)}>
              Enable
            </Button>
            <Button small disabled={update.isPending} onClick={() => enable(false)}>
              Disable
            </Button>
            <Button small onClick={() => setOpen("add-tags")}>
              Add tags
            </Button>
            <Button small onClick={() => setOpen("remove-tags")}>
              Remove tags
            </Button>
            <Button small onClick={() => setOpen("faults")}>
              Faults
            </Button>
            <Button small look="danger" onClick={() => setOpen("delete")}>
              Delete
            </Button>
          </div>
        )}
      </div>
      <Failure error={error} />
      {done && (
        <Notice tone="accent">
          <span className="flex">
            {done}
            <button
              type="button"
              aria-label="Dismiss"
              className="ml-auto px-1"
              onClick={() => setDone(undefined)}
            >
              ×
            </button>
          </span>
        </Notice>
      )}
      <DeviceTable
        filter={filter}
        order={order}
        onOrder={setOrder}
        selected={selected}
        onSelect={select}
        onSelectAll={selectAll}
      />
      {(open === "create" || open === "create-many") && (
        <CreateDevices many={open === "create-many"} onDone={setDone} onClose={close} />
      )}
      {(open === "add-tags" || open === "remove-tags") && (
        <TagDialog
          add={open === "add-tags"}
          count={selected.size}
          save={(tags) =>
            update.mutateAsync({
              ids,
              [open === "add-tags" ? "add_tags" : "remove_tags"]: tags,
            })
          }
          onClose={close}
        />
      )}
      {open === "faults" && (
        <ApplyPolicyDialog ids={ids} onDone={setDone} onClose={close} />
      )}
      {open === "delete" && (
        <Confirm
          title={`Delete ${plural(selected.size, "device")}?`}
          action="Delete"
          onConfirm={async () => {
            const { deleted } = await remove.mutateAsync(ids);
            setSelected(new Set());
            setDone(`${plural(deleted, "device")} deleted.`);
          }}
          onClose={close}
        >
          Their sessions are dropped, and their custom commands are lost. This
          cannot be undone.
        </Confirm>
      )}
    </div>
  );
}
