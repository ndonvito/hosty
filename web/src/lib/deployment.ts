import type { AppSummary, Deployment } from './api';

type Pill = { kind: 'good' | 'warn' | 'bad' | 'dim'; text: string };
const steps: Record<string, string> = {
  wait: 'Waiting for another build', clone: 'Downloading code', pull: 'Downloading image', build: 'Building', start: 'Starting', check: 'Waiting for the app to answer',
};
const reasons: Record<string, string> = { manual: 'Started by hand', push: 'Push', rollback: 'Rollback', settings: 'New settings', 'first deploy': 'First deploy' };
export const reason = (x: Deployment) => reasons[x.reason] ?? x.reason;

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
