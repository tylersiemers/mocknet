"use client";

import Link from "next/link";
import { useState } from "react";

import type { CommandCount, ProfileDetail } from "@/lib/api/client";
import { ago, clock, milliseconds, number, plural } from "@/lib/format";
import { useLive } from "@/lib/live";
import { withoutPipe } from "@/lib/pipes";
import {
  addDeviceCommand,
  addProfileCommand,
  forgetUnmatched,
  useChange,
  useCommandCounts,
  useProfileChain,
} from "@/lib/queries";

import { LiveChart, type Series } from "./chart";
import { CommandDialog } from "./command-dialog";
import { Badge, Button, Card, CELL, Confirm, Empty, HEAD, PageHeader } from "./ui";

const CHARTS: {
  title: string;
  series: Series[];
  format: (value: number) => string;
  least: number;
}[] = [
  {
    title: "Sessions",
    series: [
      { name: "Active", value: (m) => m.sessions_active },
      { name: "Connections", value: (m) => m.connections_open },
    ],
    format: number,
    least: 4,
  },
  {
    title: "New connections per second",
    series: [
      { name: "Connections", value: (m) => m.connections_per_second },
      { name: "Failed logins", value: (m) => m.login_failures_per_second },
    ],
    format: number,
    least: 4,
  },
  {
    title: "Commands per second",
    series: [
      { name: "All", value: (m) => m.commands_per_second },
      { name: "Unmatched", value: (m) => m.unmatched_per_second },
    ],
    format: number,
    least: 4,
  },
  {
    title: "Response time",
    series: [
      { name: "Median", value: (m) => m.response_ms_p50 },
      { name: "99th percentile", value: (m) => m.response_ms_p99 },
    ],
    format: milliseconds,
    least: 1,
  },
];

function Charts() {
  const { history } = useLive();
  return (
    <div className="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
      {CHARTS.map((chart) => (
        <LiveChart key={chart.title} {...chart} history={history} />
      ))}
    </div>
  );
}

function DeviceCount() {
  const latest = useLive().history.at(-1);
  if (!latest) return null;
  const { devices, devices_enabled: enabled } = latest;
  const disabled = devices - enabled;
  return (
    <>
      {plural(devices, "device")}
      {disabled > 0 && `, ${number(disabled)} disabled`}
    </>
  );
}

type Fix = { row: CommandCount; target: "profile" | "device" };

/** Waits for the profile, because its pipes decide what the command is. */
function FixDialog({ fix, onClose }: { fix: Fix; onClose: () => void }) {
  const chain = useProfileChain(fix.row.profile);
  // Without the profile, the dialog still opens and explains what is wrong.
  if (chain.isPending) return null;
  return <LoadedFixDialog fix={fix} chain={chain.data ?? []} onClose={onClose} />;
}

function LoadedFixDialog({
  fix: { row, target },
  chain,
  onClose,
}: {
  fix: Fix;
  chain: ProfileDetail[];
  onClose: () => void;
}) {
  const { command, profile, last_device_id: id, last_hostname: hostname } = row;
  const change = useChange(async (added: Parameters<typeof addProfileCommand>[1]) => {
    if (target === "profile") await addProfileCommand(profile, added);
    else await addDeviceCommand(id, added);
    await forgetUnmatched({ profile, command });
  });
  return (
    <CommandDialog
      title={
        target === "profile"
          ? `Add a command to profile ${profile}`
          : `Add a command to device ${hostname}`
      }
      profile={profile}
      deviceId={id}
      initial={{ match: withoutPipe(command, chain), output: "" }}
      save={change.mutateAsync}
      onClose={onClose}
    />
  );
}

function Unmatched() {
  const counts = useCommandCounts("unmatched", 100);
  const [fix, setFix] = useState<Fix>();
  const [clearing, setClearing] = useState(false);
  const clear = useChange(() => forgetUnmatched());
  const rows = counts.data ?? [];
  return (
    <Card
      title="Unmatched commands"
      note="Clients got an error, because no mock output is defined."
      actions={
        rows.length > 0 && (
          <Button small onClick={() => setClearing(true)}>
            Clear list
          </Button>
        )
      }
    >
      {rows.length === 0 ? (
        <Empty>
          {counts.isError
            ? "The list cannot be loaded."
            : "None so far. Every command had mock output."}
        </Empty>
      ) : (
        <div className="max-h-[26rem] overflow-auto">
          <table className="w-full">
            <thead className="sticky top-0 bg-surface">
              <tr className="border-b border-line">
                <th className={`${HEAD} pl-4`}>Command</th>
                <th className={HEAD}>Profile</th>
                <th className={`${HEAD} text-right`}>Count</th>
                <th className={HEAD}>Last seen</th>
                <th className={HEAD}>Add mock output</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((row) => (
                <tr
                  key={`${row.profile}\n${row.command}`}
                  className="border-b border-line last:border-0"
                >
                  <td className={`${CELL} pl-4 font-mono text-[13px] break-all`}>
                    {row.command}
                  </td>
                  <td className={CELL}>{row.profile}</td>
                  <td className={`${CELL} text-right tabular-nums`}>
                    {number(row.count)}
                  </td>
                  <td className={`${CELL} whitespace-nowrap`}>
                    {ago(row.last_seen_ms, counts.dataUpdatedAt)} on{" "}
                    <Link
                      href={`/devices/detail/?id=${row.last_device_id}`}
                      className="text-accent hover:underline"
                    >
                      {row.last_hostname}
                    </Link>
                  </td>
                  <td className={`${CELL} whitespace-nowrap`}>
                    <Button small onClick={() => setFix({ row, target: "profile" })}>
                      To profile
                    </Button>{" "}
                    <Button small onClick={() => setFix({ row, target: "device" })}>
                      To device
                    </Button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      {fix && <FixDialog fix={fix} onClose={() => setFix(undefined)} />}
      {clearing && (
        <Confirm
          title="Clear unmatched commands?"
          action="Clear list"
          onConfirm={() => clear.mutateAsync(undefined)}
          onClose={() => setClearing(false)}
        >
          Commands appear again when a client sends them.
        </Confirm>
      )}
    </Card>
  );
}

function TopCommands() {
  const counts = useCommandCounts("top", 20);
  const rows = counts.data ?? [];
  const most = rows[0]?.count ?? 1;
  return (
    <Card title="Most-used commands" note="Since MockNet started">
      {rows.length === 0 ? (
        <Empty>No client has sent a command yet.</Empty>
      ) : (
        <ol className="max-h-[26rem] overflow-auto py-1">
          {rows.map((row) => (
            <li
              key={`${row.profile}\n${row.command}`}
              className="grid grid-cols-[minmax(0,1fr)_7rem_4.5rem] items-center gap-3 px-4 py-1.5"
            >
              <span className="min-w-0">
                <span className="block truncate font-mono text-[13px]" title={row.command}>
                  {row.command}
                </span>
                <span className="text-[13px] text-muted">{row.profile}</span>
              </span>
              <span
                className="h-2 rounded-r"
                style={{
                  background: "var(--series-1)",
                  width: `${Math.max(2, (100 * row.count) / most)}%`,
                }}
              />
              <span className="text-right tabular-nums">{number(row.count)}</span>
            </li>
          ))}
        </ol>
      )}
    </Card>
  );
}

const EVENTS = {
  logged_in: { tone: "good", text: "Login" },
  login_failed: { tone: "bad", text: "Failed" },
  logged_out: { tone: "neutral", text: "Logout" },
} as const;

function Sessions() {
  const { events, omitted } = useLive();
  return (
    <Card
      title="Session events"
      note={omitted > 0 ? `${number(omitted)} not shown` : undefined}
    >
      {events.length === 0 ? (
        <Empty>Logins and logouts appear here while this page is open.</Empty>
      ) : (
        <ul className="max-h-[26rem] overflow-auto py-1">
          {events.map((event) => (
            <li
              key={event.key}
              className="grid grid-cols-[4.5rem_4rem_minmax(0,1fr)] items-center gap-2 px-4 py-1"
            >
              <span className="text-[13px] text-muted tabular-nums">
                {clock(event.time_ms)}
              </span>
              <span>
                <Badge tone={EVENTS[event.kind].tone}>{EVENTS[event.kind].text}</Badge>
              </span>
              <span className="truncate" title={`from ${event.client}`}>
                {event.username} on{" "}
                <Link
                  href={`/devices/detail/?id=${event.device_id}`}
                  className="text-accent hover:underline"
                >
                  {event.hostname}
                </Link>
              </span>
            </li>
          ))}
        </ul>
      )}
    </Card>
  );
}

export function Dashboard() {
  return (
    <div className="mx-auto max-w-[1800px] space-y-4 p-5">
      <PageHeader title="Dashboard" note={<DeviceCount />} />
      <Charts />
      <Unmatched />
      <div className="grid gap-4 lg:grid-cols-2">
        <TopCommands />
        <Sessions />
      </div>
    </div>
  );
}
