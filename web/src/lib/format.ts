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
/** Splits a size into a short number and its unit. */
export function size(bytes: number): [string, string] {
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  while (bytes >= 1000 && i < units.length - 1) {
    bytes /= 1024;
    i++;
  }
  return [i && bytes < 100 ? bytes.toFixed(1) : String(Math.round(bytes)), units[i]];
}
export function span(seconds: number): string {
  const d = Math.floor(seconds / 86400);
  const h = Math.floor((seconds % 86400) / 3600);
  return d ? `${d}d ${h}h` : h ? `${h}h ${Math.floor((seconds % 3600) / 60)}m` : `${Math.floor(seconds / 60)}m`;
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

const days = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];
/** Says a cron schedule in words when it is a simple one. */
export function every(schedule: string): string {
  const m = /^(\d+) (\S+) (\S+) \* (\S+)$/.exec(schedule.trim());
  const step = /^\*\/(\d+) \* \* \* \*$/.exec(schedule.trim());
  if (step) return `Every ${step[1]} minutes`;
  if (schedule.trim() === '* * * * *') return 'Every minute';
  if (!m) return schedule;
  const [, min, hour, day, week] = m;
  if (hour === '*' && day === '*' && week === '*') return min === '0' ? 'Every hour' : `Every hour at minute ${min}`;
  if (!/^\d+$/.test(hour)) return schedule;
  const at = `at ${hour.padStart(2, '0')}:${min.padStart(2, '0')} UTC`;
  if (day === '*' && week === '*') return `Every day ${at}`;
  if (day === '*' && /^[0-7]$/.test(week)) return `Every ${days[+week % 7]} ${at}`;
  if (week === '*' && /^\d+$/.test(day)) return `On day ${day} of every month ${at}`;
  return schedule;
}
/** The browser and system behind a User-Agent header, as far as it can be told. */
export function browser(agent: string): string {
  if (!agent) return 'Unknown browser';
  const first = (all: [RegExp, string][]) => all.find(([r]) => r.test(agent))?.[1];
  const name = first([[/Edg/, 'Edge'], [/OPR\//, 'Opera'], [/Firefox\/|FxiOS/, 'Firefox'], [/Chrome\/|CriOS/, 'Chrome'], [/Safari\//, 'Safari']]);
  const system = first([[/iPhone|iPad/, 'iOS'], [/Android/, 'Android'], [/Windows/, 'Windows'], [/Mac OS X/, 'macOS'], [/Linux/, 'Linux']]);
  // Programs name themselves at the start, such as curl/8.5.
  return name ? (system ? `${name} on ${system}` : name) : agent.split(/[\s/]/)[0].slice(0, 30);
}
export const count = (n: number, word: string) => `${n} ${word}${n === 1 ? '' : 's'}`;
