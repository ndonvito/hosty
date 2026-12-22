import { get, type Usage } from './api';
import { poll } from './state.svelte';

/** Follows what a container uses. Call it while a component starts. */
export function usage(path: () => string) {
  const s = $state<{ now: Usage | null; cpu: number | undefined }>({ now: null, cpu: undefined });
  $effect(() => {
    const p = path();
    let last: { at: number; usec: number } | undefined;
    const load = () =>
      get<Usage | null>(p).then((u) => {
        s.now = u;
        const at = performance.now();
        const usec = u?.cpu_usec ?? undefined;
        // A restarted container counts from zero again.
        s.cpu = usec !== undefined && last && usec >= last.usec ? (usec - last.usec) / (at - last.at) / 10 : undefined;
        last = usec === undefined ? undefined : { at, usec };
      }, () => {});
    // CPU use is the difference between two readings, so take the second one soon.
    const soon = setTimeout(load, 1000);
    const stop = poll(load, 5000);
    return () => { clearTimeout(soon); stop(); };
  });
  return s;
}
