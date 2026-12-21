import type { Deployment } from './api';

const rel = new Intl.RelativeTimeFormat('en', { numeric: 'auto' });
export function ago(unix: number, now = Date.now()): string {
  const s = Math.min(0, unix - now / 1000);
  if (s > -45) return 'just now';
  if (s > -3600) return rel.format(Math.round(s / 60), 'minute');
  if (s > -86400) return rel.format(Math.round(s / 3600), 'hour');
  if (s > -86400 * 30) return rel.format(Math.round(s / 86400), 'day');
  return new Date(unix * 1000).toLocaleDateString();
}
export function took(d: Deployment): string {
  if (!d.started_at || !d.finished_at) return '';
  const s = d.finished_at - d.started_at;
  return s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${s % 60}s`;
}
export const repoName = (url: string) => {
  try {
    return new URL(url).pathname.replace(/^\/|\.git$|\/$/g, '');
  } catch {
    return url;
  }
};

/** Parses .env text. Quoted values may span lines. */
export function parseEnv(text: string): Record<string, string> {
  const out: Record<string, string> = {};
  const re = /^[ \t]*(?:export[ \t]+)?([^\s=#]+)[ \t]*=[ \t]*(?:"((?:\\[\s\S]|[^"\\])*)"|'([^']*)'|([^\r\n]*))[^\r\n]*$/gm;
  for (const m of text.matchAll(re)) {
    out[m[1]] =
      m[2] !== undefined
        ? m[2].replace(/\\([\s\S])/g, (_, c) => (c === 'n' ? '\n' : c === 'r' ? '\r' : c === 't' ? '\t' : c))
        : (m[3] ?? m[4].replace(/\s+#.*$/, '').trim());
  }
  return out;
}
export function formatEnv(env: Record<string, string>): string {
  return Object.entries(env)
    .map(([k, v]) => {
      const plain = v === v.trim() && !/[\r\n"'\\#]/.test(v);
      return `${k}=${plain ? v : `"${v.replace(/[\\"]/g, '\\$&').replace(/\r/g, '\\r').replace(/\n/g, '\\n')}"`}`;
    })
    .join('\n');
}
