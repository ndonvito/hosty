<script module lang="ts">
  export interface Template {
    id: string; name: string; text: string; about: string; website: string; repo: string; /** How many. */ images: number;
    image: string; database: string; note: string; memory_mb: number; disk_mb: number; fits: 'yes' | 'tight' | 'no' | 'unknown'; why: string;
  }
</script>

<script lang="ts">
  import { flushSync } from 'svelte';
  import Download from '@lucide/svelte/icons/download';
  import Globe from '@lucide/svelte/icons/globe';
  import X from '@lucide/svelte/icons/x';
  import { get } from './api';
  import Brand from './Brand.svelte';
  import { engines } from './deployment';
  import Fit, { needs } from './Fit.svelte';
  import { ago } from './format';
  import Gallery from './Gallery.svelte';

  /** All about a template: a dialog, and on phones a sheet at the bottom. */
  let { oninstall }: { oninstall: (t: Template) => void } = $props();
  const id = $props.id();
  let el: HTMLDialogElement;
  let t = $state<Template>();
  let news = $state<{ version: string | null; at: string | null }>();
  let failed = $state(false);
  export function open(x: Template) {
    t = x;
    news = undefined;
    failed = false;
    // The close button has to be there to get the focus.
    flushSync();
    el.showModal();
    get<NonNullable<typeof news>>(`/templates/${x.id}`).then((n) => t === x && (news = n), () => t === x && (failed = true));
  }
  const update = $derived.by(() => {
    if (failed || (news && !news.at)) return 'Not known at the moment';
    if (!news?.at) return 'Loading';
    const when = ago(Date.parse(news.at) / 1000);
    return news.version ? `${news.version.replace(/^.*@/, '')}, ${when}` : `Code changed ${when}`;
  });
</script>

<dialog bind:this={el} aria-labelledby={id} {...{ closedby: 'any' }} onclose={() => (t = undefined)}
  class="card mx-auto mt-auto mb-0 max-h-[92dvh] w-full max-w-none flex-col overflow-hidden rounded-b-none p-0 text-ink open:flex sm:my-auto sm:max-h-[min(50rem,calc(100dvh-3rem))] sm:w-[min(42rem,calc(100vw-2rem))] sm:rounded-b-xl">
  {#if t}
    <header class="flex flex-none items-start gap-3 border-b border-line px-5 py-4">
      <div class="min-w-0 flex-1">
        <div class="flex flex-wrap items-center gap-x-3 gap-y-1"><h1 {id} class="text-lg">{t.name}</h1><Fit {t} /></div>
        <p class="mt-0.5 text-[0.8125rem] text-dim">{t.text}</p>
      </div>
      <!-- svelte-ignore a11y_autofocus -->
      <button type="button" class="btn-icon -mt-1 -mr-2" aria-label="Close" autofocus onclick={() => el.close()}><X /></button>
    </header>
    <div class="flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto overscroll-contain px-5 py-5">
      {#key t.id}<Gallery name={t.name} srcs={Array.from({ length: t.images }, (_, i) => `/api/templates/${t!.id}/images/${i}`)} />{/key}
      <p class="leading-relaxed">{t.about}</p>
      {#if t.why}<p class="note {t.fits === 'no' ? 'text-bad' : 'text-warn'}">{t.why}</p>{/if}
      <dl class="grid grid-cols-[auto_1fr] gap-x-6 gap-y-2.5 [&>dt]:text-dim">
        <dt>Latest update</dt><dd aria-live="polite">{update}</dd>
        <dt>Needs</dt><dd>{needs(t)}</dd>
        {#if t.database}<dt>Database</dt><dd>{engines[t.database]}, installed with it</dd>{/if}
        <dt>Image</dt><dd class="font-mono text-[0.8125rem] wrap-anywhere">{t.image}</dd>
        <dt>Developed at</dt><dd class="min-w-0"><a class="link inline-flex max-w-full items-center gap-1.5 [&>svg]:size-3.5 [&>svg]:flex-none" href="https://github.com/{t.repo}" target="_blank" rel="noreferrer"><Brand name="github" /><span class="wrap-anywhere">{t.repo}</span></a></dd>
      </dl>
      {#if t.note}<div><h2>After the installation</h2><p class="mt-1 text-dim">{t.note}</p></div>{/if}
    </div>
    <footer class="flex flex-none items-center justify-end gap-2 border-t border-line px-5 py-4 pb-[max(1rem,env(safe-area-inset-bottom))]">
      <a class="btn" href={t.website} target="_blank" rel="noreferrer"><Globe /> Website</a>
      <button type="button" class="btn btn-main" onclick={() => { const x = t!; el.close(); oninstall(x); }}><Download /> Install</button>
    </footer>
  {/if}
</dialog>
