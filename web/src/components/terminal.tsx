"use client";

import { useEffect, useState } from "react";

import { message, type Preview } from "@/lib/api/client";

import { Badge, classes, Notice } from "./ui";

/** A value that follows another once that stops changing. */
export function useSettled<T>(value: T, delay = 250): T {
  const [settled, setSettled] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => setSettled(value), delay);
    return () => clearTimeout(timer);
  }, [value, delay]);
  return settled;
}

function Level({ preview, own }: { preview: Preview; own?: string }) {
  switch (preview.level) {
    case "device":
      return <Badge tone="accent">Custom command of this device</Badge>;
    case "profile":
      return preview.profile === own ? (
        <Badge tone="accent">This command</Badge>
      ) : (
        <Badge>From profile {preview.profile}</Badge>
      );
    case "built_in":
      return <Badge>Built-in</Badge>;
    case "unknown":
      return <Badge tone="warn">Unknown command</Badge>;
    case "empty":
      return null;
  }
}

/** What a client sees after typing one command. */
export function Terminal({
  command,
  preview,
  error,
  own,
  tall,
}: {
  command: string;
  preview?: Preview;
  error: unknown;
  /** The profile that holds only the command being edited. */
  own?: string;
  tall?: boolean;
}) {
  if (error) return <Notice>{message(error)}</Notice>;
  return (
    <div className="space-y-2">
      <pre
        data-testid="terminal"
        className={classes(
          "min-h-24 overflow-auto rounded-md border border-line bg-[#0c0d0f] p-3 font-mono text-[13px] leading-5 text-[#dcdfe4]",
          tall ? "max-h-[55vh]" : "max-h-72",
        )}
      >
        {preview && (
          <>
            <span className="text-[#8fb7e8]">{preview.prompt}</span>
            {command}
            {"\n"}
            {preview.output}
            {preview.exits && (
              <span className="text-[#9aa0a8]">(the session ends)</span>
            )}
          </>
        )}
      </pre>
      {preview && (
        <div className="flex flex-wrap items-center gap-2 text-[13px] text-muted">
          <Level preview={preview} own={own} />
          <span>Mode afterwards: {preview.mode}</span>
        </div>
      )}
    </div>
  );
}
