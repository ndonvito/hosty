import { SvelteSet } from 'svelte/reactivity';
import type { Overview, User } from './api';

class Shared {
  path = $state(location.pathname);
  user = $state<User | null>(null);
  version = $state<string | null>(null);
  /** A newer version of hosty, for admins. */
  upgrade = $state<string | null>(null);
  /** All projects with what is in them, as last seen. */
  overview = $state.raw<Overview | null>(null);
  /** The app whose pages are open. */
  app = $state<{ name: string; project: string; compose?: boolean } | null>(null);
  /** Whether the menu is open on small screens. */
  menu = $state(false);
  /** Whether the sidebar shows only its icons. */
  narrow = $state(localStorage.getItem('sidebar') === 'narrow');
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
  /** Whether this person sees the whole server, not only some projects. */
  get whole() {
    return !!shared.user && !shared.user.projects;
  },
  /** Whether this person may delete a project, or what is in it. */
  remove(project: string) {
    return can.admin || (can.deploy && !!shared.user?.owns.includes(project));
  },
  get create() {
    return can.deploy && can.whole;
  },
};

/** Titles of the sections that are folded away, kept in this browser. */
export const closed = new SvelteSet<string>(JSON.parse(localStorage.getItem('folded') ?? '[]'));
export function setClosed(title: string, shut: boolean) {
  if (shut) closed.add(title);
  else closed.delete(title);
  localStorage.setItem('folded', JSON.stringify([...closed]));
}

export function setNarrow(on: boolean) {
  shared.narrow = on;
  localStorage.setItem('sidebar', on ? 'narrow' : 'wide');
}

export type Theme = 'light dark' | 'light' | 'dark';
export function theme(): Theme {
  const t = localStorage.getItem('theme');
  return t === 'light' || t === 'dark' ? t : 'light dark';
}
export function setTheme(t: Theme) {
  localStorage.setItem('theme', t);
  document.documentElement.style.colorScheme = t;
}

export function go(path: string) {
  shared.menu = false;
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
