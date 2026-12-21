<script lang="ts">
  import { say } from './state.svelte';
  let { value, label = 'Copy' }: { value: string; label?: string } = $props();
  async function copy() {
    try {
      await navigator.clipboard.writeText(value);
      say('Copied');
    } catch {
      say('Your browser did not allow copying. Select the text instead.', true);
    }
  }
</script>

<button type="button" class="btn min-h-8 px-2.5 text-sm" onclick={copy}>{label}</button>
