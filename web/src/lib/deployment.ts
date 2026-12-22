import type { AppSummary, Database, Deployment } from './api';

type Pill = { kind: 'good' | 'warn' | 'bad' | 'dim'; text: string };
const steps: Record<string, string> = {
  wait: 'Waiting for another build', clone: 'Downloading code', pull: 'Downloading image', build: 'Building', start: 'Starting', check: 'Waiting for the app to answer',
};
const reasons: Record<string, string> = { manual: 'Started by hand', push: 'Push', rollback: 'Rollback', settings: 'New settings', 'first deploy': 'First deploy', 'pull request': 'Pull request', 'container was missing': 'The container was missing' };
export const reason = (x: Pick<Deployment, 'reason'>) => reasons[x.reason] ?? x.reason;

export function deployment(x: Deployment): Pill {
  switch (x.status) {
    case 'live': return { kind: 'good', text: 'Live' };
    case 'running': return { kind: 'warn', text: steps[x.step] ?? 'Deploying' };
    case 'queued': return { kind: 'warn', text: 'Queued' };
    case 'failed': return { kind: 'bad', text: 'Failed' };
    case 'canceled': return { kind: 'dim', text: 'Canceled' };
    default: return { kind: 'dim', text: 'Replaced' };
  }
}
export function health(a: Pick<AppSummary, 'up' | 'desired' | 'deployed'>, last?: Deployment['status']): Pill {
  if (last === 'running' || last === 'queued') return { kind: 'warn', text: 'Deploying' };
  if (a.desired === 'stopped' && a.deployed) return { kind: 'dim', text: 'Stopped' };
  if (a.up) return { kind: 'good', text: 'Running' };
  if (last === 'failed') return { kind: 'bad', text: 'Deploy failed' };
  return a.deployed ? { kind: 'bad', text: 'Down' } : { kind: 'dim', text: 'Not deployed' };
}

export const engines: Record<string, string> = { postgres: 'PostgreSQL', mysql: 'MySQL', mariadb: 'MariaDB', mongodb: 'MongoDB', redis: 'Redis' };
export function databaseHealth(d: Pick<Database, 'state' | 'desired'>, up = true): Pill {
  if (d.state === 'creating') return { kind: 'warn', text: 'Starting' };
  if (d.state === 'failed') return { kind: 'bad', text: 'Failed' };
  if (d.desired === 'stopped') return { kind: 'dim', text: 'Stopped' };
  return up ? { kind: 'good', text: 'Running' } : { kind: 'bad', text: 'Down' };
}
