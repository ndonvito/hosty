<script lang="ts">
  let { kind, text }: { kind: 'good' | 'warn' | 'bad' | 'dim'; text: string } = $props();
  const color = { good: 'text-good', warn: 'text-warn', bad: 'text-bad', dim: 'text-dim' };
</script>

<span class="inline-flex items-center gap-1.5 font-medium whitespace-nowrap {color[kind]}">
  <svg viewBox="0 0 10 10" class="size-2.5 flex-none" aria-hidden="true">
    {#if kind === 'good'}<circle cx="5" cy="5" r="4.5" fill="currentColor" />
    {:else if kind === 'bad'}<path d="M1 1l8 8M9 1l-8 8" stroke="currentColor" stroke-width="2.2" />
    {:else if kind === 'warn'}<path d="M5 .5a4.5 4.5 0 010 9z" fill="currentColor" /><circle cx="5" cy="5" r="4" fill="none" stroke="currentColor" />
    {:else}<circle cx="5" cy="5" r="4" fill="none" stroke="currentColor" />{/if}
  </svg>
  {text}
</span>
