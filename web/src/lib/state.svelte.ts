import type { User } from './api';

class Shared {
  path = $state(location.pathname);
  user = $state<User | null>(null);
  version = $state('');
  toast = $state<{ text: string; bad: boolean } | null>(null);
}
export const shared = new Shared();
export const can = {
  get deploy() {
    return shared.user?.role === 'admin' || shared.user?.role === 'deployer';
  },
  get admin() {
    return shared.user?.role === 'admin';
  },
};

export function go(path: string) {
  if (path !== location.pathname) history.pushState(null, '', path);
  shared.path = path;
  scrollTo(0, 0);
}
addEventListener('popstate', () => (shared.path = location.pathname));

/** Lets ordinary links work without reloading the page. */
export function links(e: MouseEvent) {
  const a = (e.target as Element).closest?.('a');
  if (!a || e.defaultPrevented || e.button || e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return;
  if (a.origin !== location.origin || a.target || a.pathname.startsWith('/api/')) return;
  e.preventDefault();
  go(a.pathname);
}

let timer: ReturnType<typeof setTimeout>;
export function say(text: string, bad = false) {
  shared.toast = { text, bad };
  clearTimeout(timer);
  timer = setTimeout(() => (shared.toast = null), bad ? 9000 : 4000);
}

/** Runs an action and reports a failure. Returns whether it worked. */
export async function attempt(f: () => Promise<unknown>, done?: string): Promise<boolean> {
  try {
    await f();
    if (done) say(done);
    return true;
  } catch (e) {
    say(e instanceof Error ? e.message : String(e), true);
    return false;
  }
}

/** Calls `f` now and then regularly, but only while the page is visible. */
export function poll(f: () => void, ms: number): () => void {
  f();
  const t = setInterval(() => document.visibilityState === 'visible' && f(), ms);
  return () => clearInterval(t);
}
