export type Role = 'viewer' | 'deployer' | 'admin';
export interface User { id: string; email: string; role: Role; totp: boolean; projects: string[] | null; /** Projects they may delete. */ owns: string[] }
export interface State { setup_needed: boolean; user: User | null; version: string | null; upgrade: string | null }
export interface Project { id: string; name: string }
export interface Deployment {
  id: string; app_id: string; status: 'queued' | 'running' | 'live' | 'superseded' | 'failed' | 'canceled';
  step: string; reason: string; commit_sha: string; commit_msg: string; error: string; hint: string;
  can_rollback: 0 | 1; created_at: number; started_at: number | null; finished_at: number | null;
}
export interface AppSummary {
  id: string; project_id: string; name: string; source_kind: 'git' | 'image' | 'compose'; repo_url: string; branch: string;
  image: string; desired: 'running' | 'stopped'; deployed: boolean; host: string | null; https: boolean;
  latest: Deployment | null; up: boolean; parent_id: string | null; volumes: number; domains: number;
}
export interface Overview { projects: Project[]; apps: AppSummary[]; databases: Database[] }
export interface App {
  id: string; name: string; slug: string; project_id: string; source_kind: 'git' | 'image' | 'compose'; repo_url: string; source_id: string | null;
  branch: string; image: string; build_type: string; root_dir: string; dockerfile: string; static_dir: string;
  build_cmd: string; start_cmd: string; port: number | null; health_path: string; health_timeout: number;
  auto_deploy: boolean; watch_paths: string; cpu_limit: number | null; mem_limit_mb: number | null; disk_warn_mb: number | null; disk_used: number | null;
  shield: string; strategy: string; desired: 'running' | 'stopped'; container_id: string | null;
  live_port: number | null; live_deployment: string | null;
  compose: string; service: string; previews: boolean; offline_copy: boolean; parent_id: string | null; pr: number | null;
}
export interface Domain { id: string; host: string; https: boolean; redirect_to: string; cert: boolean; cert_error: string; cert_until: number; dns_by_hosty: boolean }
export interface Volume { id: string; docker_name: string; mount_path: string }
export interface Detail { app: App; up: boolean; volumes: Volume[]; domains: Domain[]; deployments: Deployment[]; project: string; created_at: number; previews: { id: string; name: string; pr: number }[] }
/** Pairs are (used, total). CPU is a running total of clock ticks. */
export interface Metrics { cores: number; cpu: [number, number] | null; memory: [number, number] | null; disk: [number, number] | null; uptime: number | null }
/** Network is (received, sent). */
export interface Usage { cpu_usec: number | null; memory: number | null; network: [number, number] | null }
/** One thing that runs on the server. CPU is a running total. */
export interface Consumer { kind: 'app' | 'database' | 'container' | 'service' | 'build'; id: string; name: string; project: string; cpu_usec: number; memory: number }
export interface Consumers { at: number; cores: number; cpu_usec: number | null; memory: [number, number] | null; items: Consumer[] }
export interface GitSource { id: string; kind: 'github_app' | 'token'; name: string; host: string }
/** The server itself. `trial`: SSH passwords are off, but come back at `until` unless somebody confirms. */
export interface Security {
  firewall: { on: boolean; other: string; closes: { port: number; kind: string; name: string }[]; ssh_ports: number[] };
  updates: { on: boolean }; fail2ban: { on: boolean };
  ssh: { state: 'passwords' | 'trial' | 'keys'; until: number | null; seen: boolean; ours: boolean; admins: { name: string; key: boolean }[] };
}
export interface Channel { id: string; kind: string; name: string; events: string[]; projects: string[] | null }
export interface Repo { name: string; url: string; private: boolean; default_branch: string }
export interface Dns { ok: boolean; cloudflare: boolean; found: string[]; expected: string; ssl_mode?: string | null; proxied?: boolean | null }

export interface Database {
  id: string; project_id: string; name: string; slug: string; engine: string; version: string; docker_volume: string; container_id: string | null;
  desired: 'running' | 'stopped'; state: 'creating' | 'ready' | 'failed'; error: string; mem_limit_mb: number | null; cpu_limit: number | null; disk_warn_mb: number | null; disk_used: number | null; public_port: number | null; created_at: number;
}
export interface Backup {
  id: string; kind: 'database' | 'volume' | 'server'; target: string; name: string; engine: string; place: string; plan: string; size: number;
  status: 'running' | 'done' | 'failed'; note: string; error: string; created_at: number; finished_at: number | null;
}
export interface Plan { id: string; kind: string; target: string; place: string; schedule: string; keep: number; last_run: number; next: number | null }
export interface Backups { backups: Backup[]; plans: Plan[]; places: { id: string; name: string }[]; restore: { state: string; error: string; at: number } | null }
/** (time, CPU percent of one core, memory in bytes, disk in bytes) */
export type Sample = [number, number, number, number];
export interface Named { name: string; count: number; ms?: number }
export interface Slot { at: number; visitors: number; views: number; requests: number; bots: number; bytes: number; s2: number; s3: number; s4: number; s5: number }
export interface Report {
  step: number; total: Omit<Slot, 'at'>; before: { visitors: number; views: number }; timeline: Slot[]; lists: Record<string, Named[]>;
  deploys: { at: number; message: string; reason: string }[]; latency: { p50: number | null; p95: number | null; p99: number | null };
}

export class ApiError extends Error {
  constructor(public status: number, message: string) {
    super(message);
  }
}

let onSignedOut = () => {};
export const whenSignedOut = (f: () => void) => (onSignedOut = f);

export async function api<T = unknown>(method: string, path: string, body?: unknown): Promise<T> {
  let r: Response;
  try {
    r = await fetch('/api' + path, {
      method,
      headers: { 'x-hosty': '1', ...(body === undefined ? {} : { 'content-type': 'application/json' }) },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  } catch {
    throw new ApiError(0, 'The server cannot be reached. Check your connection and try again.');
  }
  const data = await r.json().catch(() => null);
  if (!r.ok) {
    if (r.status === 401 && path !== '/login') onSignedOut();
    throw new ApiError(r.status, data?.error ?? `The server answered with an error (${r.status}).`);
  }
  return data as T;
}
export const get = <T>(path: string) => api<T>('GET', path);

/** Follows a log. Calls `start` when it begins, and `end` once when the server says it is complete. */
export function follow(path: string, start: () => void, line: (text: string) => void, end: () => void): () => void {
  const es = new EventSource('/api' + path);
  // The browser connects again by itself, and then the log comes from its beginning.
  es.onopen = start;
  es.onmessage = (e) => line(e.data);
  es.addEventListener('end', () => {
    es.close();
    end();
  });
  return () => es.close();
}
