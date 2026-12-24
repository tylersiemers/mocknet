import type { ProfileDetail, ProfileSource } from "./api/client";

/** A setting of the nearest profile that has it. */
export function inherited<Key extends keyof ProfileSource>(
  chain: ProfileDetail[],
  key: Key,
): { value: NonNullable<ProfileSource[Key]>; from: string } | undefined {
  for (const { name, source } of chain) {
    const value = source[key];
    if (value !== undefined && value !== null) return { value, from: name };
  }
  return undefined;
}

/**
 * The command in front of an output pipe such as `| include up`. MockNet
 * applies pipes itself, so mock output is only needed for what comes before.
 */
export function withoutPipe(line: string, chain: ProfileDetail[]): string {
  const [command, pipe] = line.split("|").map((part) => part.trim());
  const typed = pipe?.split(" ")[0];
  const keywords = Object.keys(inherited(chain, "pipes")?.value ?? {});
  const known = typed && keywords.some((keyword) => keyword.startsWith(typed));
  return command && known ? command : line;
}
