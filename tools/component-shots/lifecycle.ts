import { spawn, type ChildProcess, type SpawnOptions } from "node:child_process";
import { closeSync, openSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";

// One invocation owns the session, all short commands, and any nested compositors.
const controller = new AbortController();
export const signal = controller.signal;
export const sleep = (ms: number): Promise<void> => delay(ms, undefined, { signal });
const scopes = new Set<Processes>();

function signalGroup(pid: number, sig: NodeJS.Signals | 0): boolean {
  try {
    return process.kill(-pid, sig);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ESRCH") return false;
    throw error;
  }
}

interface Member { child: ChildProcess; closed: Promise<void>; name: string }

export class Processes {
  private readonly children = new Set<Member>();
  private draining?: Promise<void>;
  private readonly logs: string;
  constructor(logs = "") {
    this.logs = logs;
    signal.throwIfAborted();
    scopes.add(this);
  }

  launch(name: string, argv: string[], options: SpawnOptions): ChildProcess {
    signal.throwIfAborted();
    if (this.draining) throw new Error("Process scope has closed");
    const child = spawn(argv[0], argv.slice(1), { ...options, detached: true });
    child.on("error", () => { /* spawn failures also emit close */ });
    const closed = new Promise<void>((resolve) => { child.once("close", () => resolve()); });
    const member = { child, closed, name };
    this.children.add(member);
    void closed.then(() => {
      if (!child.pid || !signalGroup(child.pid, 0)) this.children.delete(member);
    });
    return child;
  }

  start(name: string, argv: string[], env: NodeJS.ProcessEnv): ChildProcess {
    signal.throwIfAborted();
    const log = openSync(join(this.logs, `${name}.log`), "a");
    try {
      return this.launch(name, argv, { env, stdio: ["ignore", log, log] });
    } finally {
      closeSync(log);
    }
  }

  alive(name: string): boolean {
    return Array.from(this.children).some((member) =>
      member.name === name && member.child.exitCode === null && member.child.signalCode === null);
  }

  private async terminate(targets: Member[]) {
    const ids = targets.flatMap(({ child }) => child.pid ? [child.pid] : []);
    for (const pid of ids) signalGroup(pid, "SIGTERM");
    if (ids.some(pid => signalGroup(pid, 0))) await delay(1200);
    for (const pid of ids) signalGroup(pid, "SIGKILL");
    for (const target of targets) await target.closed;
    for (const target of targets) this.children.delete(target);
  }

  stop(name?: string): Promise<void> {
    if (this.draining) return this.draining;
    const targets = Array.from(this.children).reverse();
    if (name !== undefined) return this.terminate(targets.filter(member => member.name === name));
    this.draining = this.terminate(targets).finally(() => scopes.delete(this));
    return this.draining;
  }
}

const commands = new Processes();

export function run(argv: string[], env: NodeJS.ProcessEnv, timeout?: number, raw?: false): Promise<{ code: number; stdout: string; stderr: string }>;
export function run(argv: string[], env: NodeJS.ProcessEnv, timeout: number | undefined, raw: true): Promise<{ code: number; stdout: Buffer; stderr: string }>;
export async function run(argv: string[], env: NodeJS.ProcessEnv, timeout = 20_000, raw = false): Promise<{ code: number; stdout: string | Buffer; stderr: string }> {
  const child = commands.launch(argv[0], argv, { env, stdio: ["ignore", "pipe", "pipe"] });
  const terminate = () => { if (child.pid) signalGroup(child.pid, "SIGKILL"); };
  const timer = setTimeout(terminate, timeout);
  try {
    const collect = async (pipe: NodeJS.ReadableStream | null) => {
      if (!pipe) throw new Error("Command output pipe is unavailable");
      const chunks: Buffer[] = [];
      let size = 0;
      for await (const buffer of pipe) {
        size += buffer.length;
        if (size > 16 << 20) { terminate(); throw new Error("Command output exceeded 16 MiB"); }
        chunks.push(buffer);
      }
      return Buffer.concat(chunks);
    };
    const [code, stdout, stderr] = await Promise.all([
      new Promise<number>(resolve => { child.once("close", code => resolve(code ?? 1)); }),
      collect(child.stdout), collect(child.stderr),
    ]);
    signal.throwIfAborted();
    return { code, stdout: raw ? stdout : stdout.toString(), stderr: stderr.toString() };
  } finally {
    clearTimeout(timer);
  }
}

// D-Bus requests can stay pending after their private bus is stopped.
export async function interruptible<T>(work: Promise<T>): Promise<T> {
  signal.throwIfAborted();
  let abort!: () => void;
  try {
    return await Promise.race([work, new Promise<never>((_, reject) => {
      abort = () => reject(signal.reason);
      signal.addEventListener("abort", abort, { once: true });
    })]);
  } finally {
    signal.removeEventListener("abort", abort);
  }
}

export async function withSignals(work: () => Promise<void>): Promise<void> {
  let cleanup: Promise<unknown> | undefined;
  const cancel = () => {
    if (signal.aborted) return;
    controller.abort();
    cleanup = Promise.all(Array.from(scopes, scope => scope.stop()));
  };
  process.on("SIGINT", cancel);
  process.on("SIGTERM", cancel);
  try {
    await work();
  } catch (error) {
    if (!signal.aborted) throw error;
  } finally {
    await commands.stop();
    await cleanup;
    if (signal.aborted) process.exitCode = 130;
    process.off("SIGINT", cancel);
    process.off("SIGTERM", cancel);
  }
}

// Clients that daemonize into their own process group (the Settings window) escape the group kills,
// so a scope's runtime directory names whatever is left of it.
export async function reapStrays(runtimePrefix: string): Promise<void> {
  const strays = (): number[] => readdirSync("/proc").flatMap((entry) => {
    const pid = Number(entry);
    if (!pid || pid === process.pid) return [];
    try {
      const runtime = readFileSync(`/proc/${pid}/environ`, "latin1").split("\0").find((v) => v.startsWith("XDG_RUNTIME_DIR="));
      return runtime?.slice("XDG_RUNTIME_DIR=".length).startsWith(runtimePrefix) ? [pid] : [];
    } catch {
      return [];
    }
  });
  const kill = (pid: number, sig: NodeJS.Signals) => { try { process.kill(pid, sig); } catch {} };
  const first = strays();
  if (!first.length) return;
  for (const pid of first) kill(pid, "SIGTERM");
  await delay(1200);
  for (const pid of strays()) kill(pid, "SIGKILL");
}
