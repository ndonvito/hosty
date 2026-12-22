/** Reading lines of logs: how serious they are, and how to lay them out. */

export type Level = 'error' | 'warn' | 'info' | 'debug' | '';

// eslint-disable-next-line no-control-regex
export const clean = (s: string) => s.replace(/\x1b\[[0-9;?]*[A-Za-z]/g, '');

/** The JSON object a line holds, with what stands before it. */
function object(text: string): { before: string; value: Record<string, unknown> } | null {
  const at = text.indexOf('{');
  if (at < 0 || !text.trimEnd().endsWith('}')) return null;
  try {
    return { before: text.slice(0, at), value: JSON.parse(text.slice(at)) };
  } catch {
    return null;
  }
}

function named(v: unknown): Level {
  // Pino and Bunyan count: 30 is info, 40 a warning, 50 an error.
  if (typeof v === 'number') return v >= 50 ? 'error' : v >= 40 ? 'warn' : v >= 30 ? 'info' : 'debug';
  const s = String(v).toLowerCase();
  if (/^(err|error|fatal|crit|critical|panic|emerg|alert)$/.test(s)) return 'error';
  if (/^warn(ing)?$/.test(s)) return 'warn';
  if (/^(info|notice|log)$/.test(s)) return 'info';
  return /^(debug|trace|verbose)$/.test(s) ? 'debug' : '';
}

// Only words that are written as a level, so that "0 errors" stays as it is.
const signs: [Level, RegExp][] = [
  ['error', /\b(ERROR|ERR|FATAL|CRITICAL|PANIC|EMERG)\b|\b(error|fatal|panic)(?=\s*[:\]!])|\[(error|crit|emerg|alert)\]|level=(error|fatal)|\b[A-Z]\w*(Error|Exception)\b|\b(Uncaught|Unhandled|Traceback)\b|\b[Ff]ailed to\b|^npm (ERR|error)/],
  ['warn', /\b(WARN|WARNING)\b|\b([Ww]arn|[Ww]arning)(?=\s*[:\]!])|\[warn\]|level=warn|^npm warn/],
  ['info', /\b(INFO|NOTICE|LOG)\b|\b([Ii]nfo|[Nn]otice)(?=\s*[:\]])|\[(info|notice)\]|level=info/],
  ['debug', /\b(DEBUG|TRACE)\b|\bdebug(?=\s*[:\]])|\[debug\]|level=(debug|trace)/],
];

export function level(text: string): Level {
  const o = object(text);
  if (o) {
    const l = named(o.value.level ?? o.value.severity ?? o.value.lvl);
    if (l) return l;
  }
  return signs.find(([, r]) => r.test(text))?.[0] ?? '';
}

/** A line with a JSON object, spread over several lines. Others stay as they are. */
export function pretty(text: string): string {
  const o = object(text);
  return o ? o.before + JSON.stringify(o.value, null, 2) : text;
}
