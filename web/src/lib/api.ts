export type Role = 'viewer' | 'deployer' | 'admin';
export interface User { id: string; email: string; role: Role; totp: boolean }
export interface State { setup_needed: boolean; user: User | null; version: string }
export interface Project { id: string; name: string }
export interface Deployment {
  id: string; app_id: string; status: 'queued' | 'running' | 'live' | 'superseded' | 'failed' | 'canceled';
  step: string; reason: string; commit_sha: string; commit_msg: string; error: string; hint: string;
  can_rollback: 0 | 1; created_at: number; started_at: number | null; finished_at: number | null;
}
export interface AppSummary {
  id: string; project_id: string; name: string; source_kind: 'git' | 'image'; repo_url: string; branch: string;
  image: string; desired: 'running' | 'stopped'; deployed: boolean; host: string | null; https: boolean;
  latest: Deployment | null; up: boolean;
}
export interface Overview { projects: Project[]; apps: AppSummary[] }
export interface App {
  id: string; name: string; slug: string; source_kind: 'git' | 'image'; repo_url: string; source_id: string | null;
  branch: string; image: string; build_type: string; root_dir: string; dockerfile: string; static_dir: string;
  build_cmd: string; start_cmd: string; port: number | null; health_path: string; health_timeout: number;
  auto_deploy: boolean; watch_paths: string; cpu_limit: number | null; mem_limit_mb: number | null;
  shield: string; strategy: string; desired: 'running' | 'stopped'; container_id: string | null;
  live_port: number | null; live_deployment: string | null;
}
export interface Domain { id: string; host: string; https: boolean; redirect_to: string; cert: boolean; cert_error: string; cert_until: number }
export interface Volume { id: string; docker_name: string; mount_path: string }
export interface Detail { app: App; up: boolean; volumes: Volume[]; domains: Domain[]; deployments: Deployment[]; project: string; created_at: number }
/** Pairs are (used, total). CPU is a running total of clock ticks. */
export interface Metrics { cores: number; cpu: [number, number] | null; memory: [number, number] | null; disk: [number, number] | null; uptime: number | null }
/** Network is (received, sent). */
export interface Usage { cpu_usec: number | null; memory: number | null; network: [number, number] | null }
export interface GitSource { id: string; kind: 'github_app' | 'token'; name: string; host: string }
export interface Repo { name: string; url: string; private: boolean; default_branch: string }
export interface Dns { ok: boolean; cloudflare: boolean; found: string[]; expected: string }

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

/** Follows a log. Calls `end` once when the server says it is complete. */
export function follow(path: string, line: (text: string) => void, end: () => void): () => void {
  const es = new EventSource('/api' + path);
  es.onmessage = (e) => line(e.data);
  es.addEventListener('end', () => {
    es.close();
    end();
  });
  return () => es.close();
}
