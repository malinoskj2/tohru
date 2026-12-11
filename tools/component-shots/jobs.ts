import { availableParallelism } from "node:os";

export type Plannable = { name: string; chain?: string; audio?: boolean; cost?: number };

export const AUDIO_CHAIN = "audio";

export function defaultJobs(cpus = availableParallelism()) {
  return Math.max(1, Math.min(4, Math.floor(cpus / 4)));
}

// Components that share a chain stay in one session, in their listed order: they build on each other's state.
// Every component that lists sound streams shares one session, the only one that plays them.
export function plan<T extends Plannable>(items: readonly T[], jobs: number): T[][] {
  const chainOf = (item: T) => item.chain ?? "\0" + item.name;
  const audible = new Set(items.filter((item) => item.audio).map(chainOf));
  const units = new Map<string, { cost: number; first: number; members: number[] }>();
  items.forEach((item, index) => {
    const chain = chainOf(item);
    const key = audible.has(chain) ? AUDIO_CHAIN : chain;
    const unit = units.get(key) ?? { cost: 0, first: index, members: [] };
    unit.cost += item.cost ?? 1;
    unit.members.push(index);
    units.set(key, unit);
  });
  const sessions = Array.from({ length: Math.max(1, Math.min(jobs, units.size)) }, () => ({ cost: 0, members: [] as number[] }));
  const ordered = [...units.values()].sort((a, b) => b.cost - a.cost || a.first - b.first);
  for (const unit of ordered) {
    const lightest = sessions.reduce((best, session) => session.cost < best.cost ? session : best);
    lightest.cost += unit.cost;
    lightest.members.push(...unit.members);
  }
  return sessions.filter((session) => session.members.length)
    .map((session) => session.members.sort((a, b) => a - b).map((index) => items[index]));
}
