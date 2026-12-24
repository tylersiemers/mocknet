"use client";

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import Link from "next/link";
import { usePathname } from "next/navigation";
import { type ReactNode, useState } from "react";

import { useLiveStatus } from "@/lib/live";
import { shouldRetry } from "@/lib/queries";

import { classes } from "./ui";

const PAGES = [
  { href: "/", label: "Dashboard" },
  { href: "/devices/", label: "Devices" },
  { href: "/profiles/", label: "Profiles" },
  { href: "/faults/", label: "Faults" },
];

function Status() {
  const status = useLiveStatus();
  const look = {
    connecting: { dot: "bg-line-strong", text: "Connecting" },
    open: { dot: "bg-good", text: "Live" },
    lost: { dot: "bg-bad", text: "No connection to MockNet" },
  }[status];
  return (
    <span role="status" className="ml-auto flex items-center gap-2 text-[13px] text-muted">
      <span className={classes("size-2 rounded-full", look.dot)} />
      {look.text}
    </span>
  );
}

export function Shell({ children }: { children: ReactNode }) {
  const [client] = useState(
    () =>
      new QueryClient({
        defaultOptions: { queries: { retry: shouldRetry, staleTime: 2000 } },
      }),
  );
  const path = usePathname();
  return (
    <QueryClientProvider client={client}>
      <div className="flex h-dvh flex-col">
        <header className="flex shrink-0 items-center gap-6 border-b border-line bg-surface px-5">
          <span className="font-mono font-semibold">
            <span className="text-accent">&gt;_</span> MockNet
          </span>
          <nav className="flex gap-1">
            {PAGES.map(({ href, label }) => {
              const active = href === "/" ? path === "/" : path.startsWith(href);
              return (
                <Link
                  key={href}
                  href={href}
                  aria-current={active ? "page" : undefined}
                  className={classes(
                    "border-b-2 px-3 py-3 font-medium",
                    active
                      ? "border-accent"
                      : "border-transparent text-muted hover:text-ink",
                  )}
                >
                  {label}
                </Link>
              );
            })}
          </nav>
          <Status />
        </header>
        <main className="min-h-0 flex-1 overflow-y-auto">{children}</main>
      </div>
    </QueryClientProvider>
  );
}
