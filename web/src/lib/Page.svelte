<script lang="ts">
  import Menu from '@lucide/svelte/icons/menu';
  import type { Snippet } from 'svelte';
  import { shared } from './state.svelte';

  let { title, sub = '', crumbs = [], bar, actions, children }: {
    title: string;
    sub?: string;
    /** Steps before the last one, with a link each. */
    crumbs?: { name: string; href: string }[];
    /** Sits in the top bar, after the breadcrumbs. */
    bar?: Snippet;
    /** Sits next to the title. */
    actions?: Snippet;
    children: Snippet;
  } = $props();
  let height = $state(0);
</script>

<svelte:head><title>{title} · hosty</title></svelte:head>
<header bind:offsetHeight={height} class="top-0 z-10 flex min-h-14 flex-wrap items-center gap-x-3 gap-y-2 border-b border-line bg-page px-4 py-2 sm:sticky sm:px-6">
  <button class="btn-icon -ml-2 lg:hidden" aria-label="Open menu" onclick={() => (shared.menu = true)}><Menu /></button>
  <nav aria-label="Breadcrumb" class="min-w-0">
    <ol class="flex min-w-0 items-center gap-2">
      {#each crumbs as c (c.name)}
        <li class="flex min-w-0 items-center gap-2 text-dim"><a href={c.href} class="truncate hover:text-ink">{c.name}</a><span aria-hidden="true">/</span></li>
      {/each}
      <li class="truncate font-medium" aria-current="page">{title}</li>
    </ol>
  </nav>
  {@render bar?.()}
</header>
<!-- Headers of sections stick below the bar above. -->
<main style:--top="{height}px" class="mx-auto flex w-full max-w-7xl flex-col gap-6 px-4 py-6 sm:px-6">
  <div class="flex flex-wrap items-end justify-between gap-3">
    <div class="min-w-0">
      <h1 class="wrap-anywhere">{title}</h1>
      {#if sub}<p class="mt-0.5 wrap-anywhere text-dim">{sub}</p>{/if}
    </div>
    {#if actions}<div class="flex flex-wrap gap-2">{@render actions()}</div>{/if}
  </div>
  {@render children()}
</main>
