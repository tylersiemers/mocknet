import {
  keepPreviousData,
  queryOptions,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";

import {
  api,
  ApiError,
  type Command,
  type DeviceFilter,
  type DeviceUpdate,
  type BulkDevices,
  done,
  type FaultPolicy,
  type NewDevice,
  type PageRequest,
  type PolicyDevices,
  type ProfileDetail,
  read,
  type UpdateMany,
} from "./api/client";
import { putCommand } from "./profile-yaml";

export const PAGE_SIZE = 100;

export type Order = Pick<PageRequest, "sort" | "descending">;

export function devicePage(filter: DeviceFilter, order: Order, page: number) {
  return queryOptions({
    queryKey: ["devices", "page", filter, order, page],
    queryFn: ({ signal }) => {
      const query = { ...filter, ...order, offset: page * PAGE_SIZE, limit: PAGE_SIZE };
      return read(api.GET("/api/v1/devices", { params: { query }, signal }));
    },
  });
}

export function deviceIds(filter: DeviceFilter) {
  return read(api.GET("/api/v1/devices/ids", { params: { query: filter } }));
}

const byId = (id: number) => ({ params: { path: { id } } });
const byName = (name: string) => ({ params: { path: { name } } });

export function useDevice(id: number) {
  return useQuery({
    queryKey: ["devices", "one", id],
    queryFn: () => read(api.GET("/api/v1/devices/{id}", byId(id))),
  });
}

export function useEffectiveCommands(id: number) {
  return useQuery({
    queryKey: ["devices", "one", id, "commands"],
    queryFn: () =>
      read(api.GET("/api/v1/devices/{id}/effective-commands", byId(id))),
  });
}

export function useDeviceActivity(id: number) {
  return useQuery({
    queryKey: ["activity", id],
    queryFn: () => read(api.GET("/api/v1/devices/{id}/activity", byId(id))),
    refetchInterval: 2000,
  });
}

export function useTags() {
  return useQuery({
    queryKey: ["devices", "tags"],
    queryFn: () => read(api.GET("/api/v1/tags")),
  });
}

export function useProfiles() {
  return useQuery({
    queryKey: ["profiles", "list"],
    queryFn: () => read(api.GET("/api/v1/profiles")),
  });
}

/** A profile, then each parent, nearest first. */
export function useProfileChain(name: string | null | undefined) {
  return useQuery({
    queryKey: ["profiles", "chain", name],
    enabled: Boolean(name),
    queryFn: async () => {
      const chain: ProfileDetail[] = [];
      let next = name;
      while (next) {
        const profile = await read(api.GET("/api/v1/profiles/{name}", byName(next)));
        chain.push(profile);
        next = profile.extends;
      }
      return chain;
    },
  });
}

/** What comes with this version of MockNet, and how the stored ones differ. */
export function useBuiltInProfiles() {
  return useQuery({
    queryKey: ["profiles", "built-in"],
    queryFn: () => read(api.GET("/api/v1/built-in-profiles")),
  });
}

export function restoreProfile(name: string) {
  return read(api.POST("/api/v1/built-in-profiles/{name}/restore", byName(name)));
}

export function fetchYaml(name: string): Promise<string> {
  const options = { ...byName(name), parseAs: "text" as const };
  return read(api.GET("/api/v1/profiles/{name}/yaml", options));
}

export function useProfileYaml(name: string) {
  return useQuery({
    queryKey: ["profiles", "yaml", name],
    queryFn: () => fetchYaml(name),
  });
}

const YAML = {
  headers: { "content-type": "application/yaml" },
  // The text is the body; it must not be wrapped in JSON quotes.
  bodySerializer: (body: unknown) => body as string,
};

export function saveProfile(name: string, yaml: string) {
  return read(
    api.PUT("/api/v1/profiles/{name}", { ...byName(name), ...YAML, body: yaml }),
  );
}

export function createProfile(yaml: string) {
  return read(api.POST("/api/v1/profiles", { ...YAML, body: yaml }));
}

export function deleteProfile(name: string) {
  return done(api.DELETE("/api/v1/profiles/{name}", byName(name)));
}

export async function addProfileCommand(name: string, command: Command) {
  return saveProfile(name, putCommand(await fetchYaml(name), command));
}

export function addDeviceCommand(id: number, command: Command) {
  return read(
    api.POST("/api/v1/devices/{id}/commands", { ...byId(id), body: command }),
  );
}

/** What a saved device would answer. */
export function useDevicePreview(
  id: number,
  request: { command: string; mode?: string } | undefined,
) {
  return useQuery({
    queryKey: ["devices", "one", id, "preview", request],
    enabled: request !== undefined,
    queryFn: () => {
      const body = request ?? { command: "" };
      return read(api.POST("/api/v1/devices/{id}/preview", { ...byId(id), body }));
    },
    placeholderData: keepPreviousData,
  });
}

export type Trial = {
  yaml: string;
  command: string;
  mode?: string;
  deviceId?: number;
};

/** What an unsaved profile would answer, or why it cannot be saved. */
export function useTrial(trial: Trial) {
  const { yaml, command, mode, deviceId } = trial;
  return useQuery({
    queryKey: ["profiles", "trial", trial],
    queryFn: ({ signal }) => {
      const body = { yaml, command, mode, device_id: deviceId };
      return read(api.POST("/api/v1/profiles/preview", { body, signal }));
    },
    placeholderData: keepPreviousData,
    gcTime: 10_000,
  });
}

export function useCommandCounts(kind: "top" | "unmatched", limit: number) {
  return useQuery({
    queryKey: ["counts", kind, limit],
    queryFn: () => {
      const options = { params: { query: { limit } } };
      return read(
        kind === "top"
          ? api.GET("/api/v1/commands/top", options)
          : api.GET("/api/v1/commands/unmatched", options),
      );
    },
    refetchInterval: 2000,
  });
}

/** Forgets one unmatched command, or all of them. */
export function forgetUnmatched(one?: { profile: string; command: string }) {
  return done(
    api.DELETE("/api/v1/commands/unmatched", { params: { query: one ?? {} } }),
  );
}

export const createDevice = (body: NewDevice) =>
  read(api.POST("/api/v1/devices", { body }));

export const createDevices = (body: BulkDevices) =>
  read(api.POST("/api/v1/devices/bulk", { body }));

export const updateDevice = (id: number, body: DeviceUpdate) =>
  read(api.PATCH("/api/v1/devices/{id}", { ...byId(id), body }));

export const updateDevices = (body: UpdateMany) =>
  read(api.PATCH("/api/v1/devices", { body }));

export const deleteDevices = (ids: number[]) =>
  read(api.POST("/api/v1/devices/delete", { body: { ids } }));

/** How clients tell devices apart. It cannot change while MockNet runs. */
export function useIpMode(): boolean {
  const addressing = useQuery({
    queryKey: ["addressing"],
    queryFn: () => read(api.GET("/api/v1/addressing")),
    staleTime: Infinity,
  });
  return addressing.data?.mode === "ip";
}

export function usePolicies() {
  return useQuery({
    queryKey: ["faults", "policies"],
    queryFn: () => read(api.GET("/api/v1/faults/policies")),
  });
}

export function useInjectedFaults() {
  return useQuery({
    queryKey: ["faults", "injected"],
    queryFn: () => read(api.GET("/api/v1/faults/injected")),
    refetchInterval: 2000,
  });
}

export const createPolicy = (body: FaultPolicy) =>
  read(api.POST("/api/v1/faults/policies", { body }));

export const replacePolicy = (body: FaultPolicy) =>
  read(api.PUT("/api/v1/faults/policies/{name}", { ...byName(body.name), body }));

export const deletePolicy = (name: string) =>
  done(api.DELETE("/api/v1/faults/policies/{name}", byName(name)));

export const changePolicyDevices = ({ name, body }: { name: string; body: PolicyDevices }) =>
  read(api.PATCH("/api/v1/faults/policies/{name}/devices", { ...byName(name), body }));

export const restartFaults = () => done(api.POST("/api/v1/faults/restart"));

/**
 * A change to devices, profiles or faults. Everything that shows them is read again,
 * because a profile also changes what its devices and children show.
 */
export function useChange<Input, Output>(
  mutationFn: (input: Input) => Promise<Output>,
) {
  const client = useQueryClient();
  return useMutation({
    mutationFn,
    onSuccess: () =>
      Promise.all(
        ["devices", "profiles", "faults", "counts"].map((key) =>
          client.invalidateQueries({ queryKey: [key] }),
        ),
      ),
  });
}

/** Mistakes stay mistakes; only a server that does not answer is asked again. */
export function shouldRetry(failures: number, error: Error): boolean {
  const refused = error instanceof ApiError && error.status < 500;
  return !refused && failures < 2;
}
