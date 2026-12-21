<script lang="ts">
  let { kind, text }: { kind: 'good' | 'warn' | 'bad' | 'dim'; text: string } = $props();
  const color = {
    good: 'border-good/30 bg-good/10 text-good',
    warn: 'border-warn/30 bg-warn/10 text-warn',
    bad: 'border-bad/30 bg-bad/10 text-bad',
    dim: 'border-edge bg-sunk text-dim',
  };
</script>

<span class="inline-flex items-center gap-1.5 rounded-full border px-2 py-px text-xs font-medium whitespace-nowrap {color[kind]}">
  <span class="size-1.5 flex-none rounded-full bg-current {kind === 'warn' ? 'motion-safe:animate-pulse' : ''}"></span>
  {text}
</span>
