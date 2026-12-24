import createClient from "openapi-fetch";

import type { components, paths } from "./schema";

type Schemas = components["schemas"];
export type Addressing = Schemas["Addressing"];
export type BulkDevices = Schemas["BulkDevices"];
export type Command = Schemas["CommandSource"];
export type CommandCount = Schemas["CommandCount"];
export type Credentials = Schemas["Credentials"];
export type DeviceActivity = Schemas["DeviceActivity"];
export type DeviceDetail = Schemas["DeviceDetail"];
export type DeviceSummary = Schemas["DeviceSummary"];
export type DeviceUpdate = Schemas["DeviceUpdate"];
export type EffectiveCommand = Schemas["EffectiveCommand"];
export type FaultCounts = Schemas["FaultCounts"];
export type FaultPolicy = Schemas["FaultPolicy"];
export type Faults = Schemas["Faults"];
export type Metrics = Schemas["Metrics"];
export type NewDevice = Schemas["NewDevice"];
export type Pattern = Schemas["PatternSource"];
export type PolicyDetail = Schemas["PolicyDetail"];
export type PolicyDevices = Schemas["PolicyDevices"];
export type Preview = Schemas["Preview"];
export type ProfileDetail = Schemas["ProfileDetail"];
export type ProfileSource = Schemas["ProfileSource"];
export type ProfileSummary = Schemas["ProfileSummary"];
export type SessionEvent = Schemas["SessionEvent"];
export type Update = Schemas["Update"];
export type UpdateMany = Schemas["UpdateMany"];

export type DeviceFilter = NonNullable<
  paths["/api/v1/devices/ids"]["get"]["parameters"]["query"]
>;
export type PageRequest = NonNullable<
  paths["/api/v1/devices"]["get"]["parameters"]["query"]
>;

export const api = createClient<paths>();

export class ApiError extends Error {
  constructor(
    message: string,
    readonly status: number,
  ) {
    super(message);
  }
}

type Answer<T> = { data?: T; error?: unknown; response: Response };

function check(answer: Answer<unknown>) {
  if (answer.response.ok) return;
  const { error, response } = answer;
  const known =
    typeof error === "object" && error !== null && "error" in error;
  const message = known
    ? String(error.error)
    : `MockNet answered with status ${response.status}`;
  throw new ApiError(message, response.status);
}

/** The body of an answer, or an error with the server's explanation. */
export async function read<T>(answer: Promise<Answer<T>>): Promise<T> {
  const result = await answer;
  check(result);
  return result.data as T;
}

/** For answers without a body. */
export async function done(answer: Promise<Answer<unknown>>): Promise<void> {
  check(await answer);
}

export function message(error: unknown): string {
  if (error instanceof ApiError) return error.message;
  if (error instanceof TypeError) return "MockNet cannot be reached. Is it running?";
  return error instanceof Error ? error.message : String(error);
}
