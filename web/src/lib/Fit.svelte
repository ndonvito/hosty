<script module lang="ts">
  import { size } from './format';
  import type { Template } from './TemplateInfo.svelte';
  const mb = (n: number) => size(n * 1048576).join(' ');
  export const needs = (t: Template) => `About ${mb(t.memory_mb)} of memory and ${mb(t.disk_mb)} of disk space`;
</script>

<script lang="ts">
  import Status from './Status.svelte';
  import Tip from './Tip.svelte';

  /** Whether a template suits this server. What it needs is in the tooltip. */
  let { t }: { t: Template } = $props();
  const looks = { yes: ['good', 'Fits this server'], tight: ['dim', 'Memory is tight'], no: ['bad', 'Too big'], unknown: ['dim', 'Size'] } as const;
</script>

<Tip text="{needs(t)}. {t.why}"><Status kind={looks[t.fits][0]} text={looks[t.fits][1]} /></Tip>
