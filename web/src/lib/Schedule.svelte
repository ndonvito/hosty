<script lang="ts">
  /** A schedule in cron form, for people who do not know cron. */
  let { value = $bindable() }: { value: string } = $props();
  const id = $props.id();
  const usual: [string, string][] = [['0 * * * *', 'Every hour'], ['0 3 * * *', 'Every day at 03:00'], ['0 3 * * 1', 'Every Monday at 03:00'], ['0 3 1 * *', 'On the first of every month at 03:00']];
  let own = $state(false);
  const custom = $derived(own || !usual.some((u) => u[0] === value));
</script>

<div class="field">
  <label for="{id}-s">When</label>
  <select class="input" id="{id}-s" value={custom ? '' : value} onchange={(e) => { own = !e.currentTarget.value; if (!own) value = e.currentTarget.value; }}>
    {#each usual as [v, name] (v)}<option value={v}>{name}</option>{/each}
    <option value="">Something else</option>
  </select>
  {#if custom}
    <input class="input font-mono" aria-label="Cron schedule" required placeholder="*/15 * * * *" spellcheck="false" autocomplete="off" bind:value />
    <p class="hint">Minute, hour, day, month and weekday, as in cron. For example */15 * * * * runs every 15 minutes.</p>
  {/if}
  <p class="hint">Times are in UTC.</p>
</div>
