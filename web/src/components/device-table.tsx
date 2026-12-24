"use client";

import { keepPreviousData, useQueries, useQuery } from "@tanstack/react-query";
import {
  createColumnHelper,
  rowSortingFeature,
  type SortingState,
  tableFeatures,
  useTable,
} from "@tanstack/react-table";
import { useVirtualizer } from "@tanstack/react-virtual";
import Link from "next/link";
import { useEffect, useRef } from "react";

import { type DeviceFilter, type DeviceSummary, message } from "@/lib/api/client";
import { plural } from "@/lib/format";
import { devicePage, type Order, PAGE_SIZE } from "@/lib/queries";

import { Badge, classes, Empty, Notice } from "./ui";

const ROW_HEIGHT = 38;
const NONE: DeviceSummary[] = [];

const features = tableFeatures({ rowSortingFeature });
const column = createColumnHelper<typeof features, DeviceSummary>();
const columns = column.columns([
  column.accessor("id", { header: "ID" }),
  column.accessor("hostname", {
    header: "Hostname",
    cell: ({ row, getValue }) => (
      <Link
        href={`/devices/detail/?id=${row.original.id}`}
        prefetch={false}
        className="font-mono text-[13px] text-accent hover:underline"
      >
        {getValue()}
      </Link>
    ),
  }),
  column.accessor("port", {
    header: "Address",
    cell: ({ row: { original } }) => (
      <span className="font-mono text-[13px]">
        {original.address}:{original.port}
      </span>
    ),
  }),
  column.accessor("profile", { header: "Profile" }),
  column.accessor("tags", {
    header: "Tags",
    enableSorting: false,
    cell: ({ getValue }) => (
      <span className="flex gap-1">
        {getValue().map((tag) => (
          <Badge key={tag}>{tag}</Badge>
        ))}
      </span>
    ),
  }),
  column.accessor("custom_commands", {
    header: "Custom",
    enableSorting: false,
    cell: ({ getValue }) => getValue() || "",
  }),
  column.accessor("enabled", {
    header: "State",
    enableSorting: false,
    cell: ({ row, getValue }) => (
      <span className="flex gap-1">
        {getValue() ? <Badge tone="good">Enabled</Badge> : <Badge tone="warn">Disabled</Badge>}
        {row.original.has_faults && <Badge tone="warn">Faults</Badge>}
      </span>
    ),
  }),
]);

const WIDTHS: Record<string, string> = {
  id: "5rem",
  hostname: "24%",
  port: "11rem",
  profile: "9rem",
  tags: "auto",
  custom_commands: "6rem",
  enabled: "9rem",
};

/**
 * All devices that match, of which only the visible ones are loaded and
 * rendered. The server filters and sorts.
 */
export function DeviceTable({
  filter,
  order,
  onOrder,
  selected,
  onSelect,
  onSelectAll,
}: {
  filter: DeviceFilter;
  order: Order;
  onOrder: (order: Order) => void;
  selected: ReadonlySet<number>;
  onSelect: (id: number, on: boolean) => void;
  onSelectAll: (on: boolean) => void;
}) {
  const scroller = useRef<HTMLDivElement>(null);

  // The first page also says how many rows there are. Until a new filter
  // answers, the old rows stay, so that the table does not flicker.
  const first = useQuery({
    ...devicePage(filter, order, 0),
    placeholderData: keepPreviousData,
  });
  const total = first.data?.total ?? 0;
  // The React compiler, which this hook would need care with, is not in use.
  // eslint-disable-next-line react-hooks/incompatible-library
  const virtualizer = useVirtualizer({
    count: total,
    getScrollElement: () => scroller.current,
    estimateSize: () => ROW_HEIGHT,
    overscan: 12,
  });
  const visible = virtualizer.getVirtualItems();
  const from = visible[0]?.index ?? 0;
  const to = visible.at(-1)?.index ?? -1;

  const pages: number[] = [];
  for (let page = Math.floor(from / PAGE_SIZE); page * PAGE_SIZE <= to; page++) {
    if (page > 0) pages.push(page);
  }
  const others = useQueries({
    queries: pages.map((page) => devicePage(filter, order, page)),
  });
  const items = new Map<number, DeviceSummary[]>([[0, first.data?.items ?? NONE]]);
  pages.forEach((page, i) => items.set(page, others[i].data?.items ?? NONE));
  const at = (index: number) =>
    items.get(Math.floor(index / PAGE_SIZE))?.[index % PAGE_SIZE];

  const data = visible
    .map(({ index }) => at(index))
    .filter((device) => device !== undefined);
  const sorting: SortingState = [
    { id: order.sort ?? "id", desc: order.descending ?? false },
  ];
  const table = useTable({
    features,
    columns,
    data,
    getRowId: (device) => String(device.id),
    manualSorting: true,
    enableSortingRemoval: false,
    enableMultiSort: false,
    sortDescFirst: false,
    state: { sorting },
    onSortingChange: (update) => {
      const [next] = typeof update === "function" ? update(sorting) : update;
      if (next) onOrder({ sort: next.id as Order["sort"], descending: next.desc });
    },
  });
  const rows = new Map(table.getRowModel().rows.map((row) => [row.id, row]));

  // A new question starts at the top of its answer.
  const question = JSON.stringify([filter, order]);
  useEffect(() => {
    scroller.current?.scrollTo({ top: 0 });
  }, [question]);

  const everything = total > 0 && selected.size === total;
  const error = first.error ?? others.find((query) => query.error)?.error;
  const above = visible[0]?.start ?? 0;
  const below = virtualizer.getTotalSize() - (visible.at(-1)?.end ?? 0);

  return (
    <div className="flex min-h-0 flex-1 flex-col rounded-lg border border-line bg-surface">
      {error && (
        <div className="p-3">
          <Notice>{message(error)}</Notice>
        </div>
      )}
      <div ref={scroller} data-testid="devices" className="min-h-0 flex-1 overflow-auto">
        <table aria-rowcount={total + 1} className="w-full min-w-[62rem] table-fixed">
          <colgroup>
            <col style={{ width: "2.75rem" }} />
            {table.getAllLeafColumns().map(({ id }) => (
              <col key={id} style={{ width: WIDTHS[id] }} />
            ))}
          </colgroup>
          <thead className="sticky top-0 z-10 bg-surface shadow-[inset_0_-1px_0_var(--line)]">
            {table.getHeaderGroups().map((group) => (
              <tr key={group.id} aria-rowindex={1}>
                <th className="px-3 py-2 text-left">
                  <input
                    type="checkbox"
                    aria-label={`Select all ${total}`}
                    className="size-4 align-middle accent-(--accent)"
                    disabled={total === 0}
                    checked={everything}
                    ref={(box) => {
                      if (box) box.indeterminate = selected.size > 0 && !everything;
                    }}
                    onChange={(event) => onSelectAll(event.target.checked)}
                  />
                </th>
                {group.headers.map((header) => {
                  const sorted = header.column.getIsSorted();
                  const direction = sorted === "desc" ? "descending" : "ascending";
                  return (
                    <th
                      key={header.id}
                      aria-sort={sorted ? direction : undefined}
                      className="px-3 py-2 text-left text-[13px] font-medium text-muted"
                    >
                      {header.column.getCanSort() ? (
                        <button
                          type="button"
                          className="hover:text-ink"
                          onClick={header.column.getToggleSortingHandler()}
                        >
                          <table.FlexRender header={header} />
                          <span aria-hidden className="ml-1 inline-block w-3">
                            {sorted && (sorted === "desc" ? "↓" : "↑")}
                          </span>
                        </button>
                      ) : (
                        <table.FlexRender header={header} />
                      )}
                    </th>
                  );
                })}
              </tr>
            ))}
          </thead>
          <tbody>
            {above > 0 && (
              <tr aria-hidden>
                <td colSpan={columns.length + 1} style={{ height: above }} />
              </tr>
            )}
            {visible.map(({ index }) => {
              const device = at(index);
              const row = device && rows.get(String(device.id));
              const on = device ? selected.has(device.id) : false;
              return (
                <tr
                  key={index}
                  aria-rowindex={index + 2}
                  style={{ height: ROW_HEIGHT }}
                  className={classes(
                    "border-b border-line",
                    on ? "bg-accent-soft" : "hover:bg-sunken",
                  )}
                >
                  {device && row ? (
                    <>
                      <td className="px-3">
                        <input
                          type="checkbox"
                          aria-label={`Select ${device.hostname}`}
                          className="size-4 align-middle accent-(--accent)"
                          checked={on}
                          onChange={(event) => onSelect(device.id, event.target.checked)}
                        />
                      </td>
                      {row.getAllCells().map((cell) => (
                        <td key={cell.id} className="overflow-hidden px-3 text-ellipsis whitespace-nowrap">
                          <table.FlexRender cell={cell} />
                        </td>
                      ))}
                    </>
                  ) : (
                    <td colSpan={columns.length + 1} className="px-3">
                      <span className="block h-3 w-1/2 rounded bg-sunken" />
                    </td>
                  )}
                </tr>
              );
            })}
            {below > 0 && (
              <tr aria-hidden>
                <td colSpan={columns.length + 1} style={{ height: below }} />
              </tr>
            )}
          </tbody>
        </table>
        {first.isPending && <Empty>Loading…</Empty>}
        {first.data?.total === 0 && <Empty>No device matches.</Empty>}
      </div>
      <footer className="border-t border-line px-3 py-1.5 text-[13px] text-muted">
        {plural(total, "device")}
      </footer>
    </div>
  );
}
