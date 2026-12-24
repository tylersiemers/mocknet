"use client";

import { type PointerEvent, useEffect, useRef, useState } from "react";

import type { Metrics } from "@/lib/api/client";
import { clock } from "@/lib/format";

/** The charts always span this long, so that they line up. */
const SPAN = 300_000;
const HEIGHT = 132;
const TOP = 8;
const BOTTOM = 20;

export type Series = {
  name: string;
  value: (metrics: Metrics) => number | null | undefined;
};

const COLORS = ["var(--series-1)", "var(--series-2)"];

/** A round number at or above the largest value. */
export function ceiling(largest: number, least: number): number {
  const target = Math.max(largest, least);
  const power = 10 ** Math.floor(Math.log10(target));
  const step = [1, 1.5, 2, 2.5, 3, 4, 5, 6, 8, 10].find((step) => step * power >= target) ?? 10;
  return step * power;
}

function useWidth() {
  const element = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  useEffect(() => {
    if (!element.current) return;
    const observer = new ResizeObserver(([entry]) => {
      setWidth(entry.contentRect.width);
    });
    observer.observe(element.current);
    return () => observer.disconnect();
  }, []);
  return { element, width };
}

/** One path for each stretch without a gap. */
function line(points: ([number, number] | null)[]): string {
  let pen = "M";
  let path = "";
  for (const point of points) {
    if (!point) {
      pen = "M";
      continue;
    }
    path += `${pen}${point[0].toFixed(1)} ${point[1].toFixed(1)}`;
    // A lone point still shows, thanks to round line caps.
    if (pen === "M") path += "h0";
    pen = "L";
  }
  return path;
}

export function LiveChart({
  title,
  series,
  history,
  format,
  least,
}: {
  title: string;
  series: Series[];
  history: Metrics[];
  format: (value: number) => string;
  /** The smallest value for the top of the axis. */
  least: number;
}) {
  const { element, width } = useWidth();
  const [pointer, setPointer] = useState<number | null>(null);

  const latest = history.at(-1);
  const end = latest?.time_ms ?? 0;
  const shown = history.filter((metrics) => metrics.time_ms > end - SPAN);
  const values = shown.flatMap((metrics) =>
    series.map(({ value }) => value(metrics) ?? 0),
  );
  const top = ceiling(Math.max(0, ...values), least);
  const plot = HEIGHT - TOP - BOTTOM;
  const left = 52;
  const x = (time: number) =>
    left + ((time - end + SPAN) / SPAN) * (width - left - 6);
  const y = (value: number) => TOP + plot * (1 - value / top);

  const nearest =
    pointer === null
      ? undefined
      : shown.reduce<Metrics | undefined>((best, metrics) => {
          const distance = (m: Metrics) => Math.abs(x(m.time_ms) - pointer);
          return !best || distance(metrics) < distance(best) ? metrics : best;
        }, undefined);
  const figures = nearest ?? latest;
  const text = (value: number | null | undefined) =>
    value === null || value === undefined ? "–" : format(value);

  const move = (event: PointerEvent<SVGSVGElement>) => {
    setPointer(event.clientX - event.currentTarget.getBoundingClientRect().left);
  };

  return (
    <section className="min-w-0 rounded-lg border border-line bg-surface p-4">
      <div className="flex justify-between gap-2">
        <h2 className="font-semibold">{title}</h2>
        <span className="text-[13px] text-muted tabular-nums">
          {nearest ? clock(nearest.time_ms) : "Now"}
        </span>
      </div>
      <dl className="mt-1 flex flex-wrap gap-x-6">
        {series.map(({ name, value }, index) => (
          <div key={name} className="flex flex-col-reverse">
            <dt className="flex items-center gap-1.5 text-[13px] text-muted">
              <span
                className="h-0.5 w-3 rounded"
                style={{ background: COLORS[index] }}
              />
              {name}
            </dt>
            <dd className="text-xl font-semibold">
              {text(figures && value(figures))}
            </dd>
          </div>
        ))}
      </dl>
      <div ref={element} className="mt-2" style={{ height: HEIGHT }}>
        {width > 0 && (
          <svg
            width={width}
            height={HEIGHT}
            role="img"
            aria-label={`${title}, last five minutes`}
            onPointerMove={move}
            onPointerLeave={() => setPointer(null)}
          >
            {[0, 0.5, 1].map((share) => (
              <g key={share}>
                <line
                  x1={left}
                  x2={width}
                  y1={y(share * top)}
                  y2={y(share * top)}
                  stroke="var(--line)"
                />
                <text
                  x={left - 6}
                  y={y(share * top) + 4}
                  textAnchor="end"
                  fontSize={11}
                  fill="var(--muted)"
                >
                  {share === 0 ? "0" : format(share * top)}
                </text>
              </g>
            ))}
            <text x={left} y={HEIGHT - 4} fontSize={11} fill="var(--muted)">
              5 min ago
            </text>
            <text
              x={width}
              y={HEIGHT - 4}
              textAnchor="end"
              fontSize={11}
              fill="var(--muted)"
            >
              now
            </text>
            {/* The first series matters most, so it is drawn last. */}
            {series
              .map(({ name, value }, index) => (
                <path
                  key={name}
                  d={line(
                    shown.map((metrics) => {
                      const v = value(metrics);
                      return v === null || v === undefined
                        ? null
                        : [x(metrics.time_ms), y(v)];
                    }),
                  )}
                  fill="none"
                  stroke={COLORS[index]}
                  strokeWidth={2}
                  strokeLinecap="round"
                  strokeLinejoin="round"
                />
              ))
              .reverse()}
            {nearest && (
              <line
                x1={x(nearest.time_ms)}
                x2={x(nearest.time_ms)}
                y1={TOP}
                y2={TOP + plot}
                stroke="var(--muted)"
              />
            )}
            {nearest &&
              series.map(({ name, value }, index) => {
                const v = value(nearest);
                return v === null || v === undefined ? null : (
                  <circle
                    key={name}
                    cx={x(nearest.time_ms)}
                    cy={y(v)}
                    r={4}
                    fill={COLORS[index]}
                    stroke="var(--surface)"
                    strokeWidth={2}
                  />
                );
              })}
          </svg>
        )}
      </div>
    </section>
  );
}
