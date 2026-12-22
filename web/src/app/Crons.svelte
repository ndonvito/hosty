<script lang="ts">
  import { api, get } from '../lib/api';
  import Dialog from '../lib/Dialog.svelte';
  import { ago, every } from '../lib/format';
  import Frame from '../lib/Frame.svelte';
  import Schedule from '../lib/Schedule.svelte';
  import { attempt, can, poll } from '../lib/state.svelte';
  import Status from '../lib/Status.svelte';

  let { id }: { id: string } = $props();
  interface Cron { id: string; schedule: string; command: string; enabled: boolean; running: boolean; last_run: number; last_code: number | null; last_output: string; next: number | null }
  let jobs = $state<Cron[]>();
  const load = () => get<Cron[]>(`/apps/${id}/crons`).then((r) => (jobs = r), () => {});
  $effect(() => poll(load, 4000));
  let form: Dialog;
  let drop: Dialog;
  let chosen = $state<Cron>();
  let command = $state('');
  let schedule = $state('');
  let opened = $state('');
  function edit(j?: Cron) {
    chosen = j;
    command = j?.command ?? '';
    schedule = j?.schedule ?? '0 * * * *';
    form.open();
  }
  const act = (f: () => Promise<unknown>, done?: string) => attempt(async () => { await f(); await load(); }, done);
</script>

<Frame title="Jobs" flush>
  {#snippet actions()}{#if can.deploy}<button class="btn" onclick={() => edit()}>Add job</button>{/if}{/snippet}
  {#if jobs}
    <ul class="rows">
      {#each jobs as j (j.id)}
        <li class="px-4 py-3.5">
          <div class="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
            <div class="min-w-0">
              <p class="font-mono text-[0.8125rem] font-medium wrap-anywhere">{j.command}</p>
              <p class="text-[0.8125rem] text-dim">{every(j.schedule)}{j.enabled ? '' : ', paused'} · {j.last_run ? `last run ${ago(j.last_run)}` : 'never ran'}</p>
            </div>
            <div class="flex flex-wrap items-center gap-2">
              {#if j.running}<Status kind="warn" text="Running" />{:else if j.last_code === 0}<Status kind="good" text="Worked" />{:else if j.last_code !== null}<Status kind="bad" text={j.last_code < 0 ? 'Failed' : `Exit code ${j.last_code}`} />{/if}
              {#if j.last_code !== null}<button class="btn" aria-expanded={opened === j.id} onclick={() => (opened = opened === j.id ? '' : j.id)}>Output</button>{/if}
              {#if can.deploy}
                <button class="btn" disabled={j.running} onclick={() => act(() => api('POST', `/apps/${id}/crons/${j.id}`), 'Started')}>Run now</button>
                <button class="btn" onclick={() => act(() => api('PATCH', `/apps/${id}/crons/${j.id}`, { ...j, enabled: !j.enabled }))}>{j.enabled ? 'Pause' : 'Resume'}</button>
                <button class="btn" onclick={() => edit(j)}>Edit</button>
                <button class="btn" onclick={() => { chosen = j; drop.open(); }}>Remove</button>
              {/if}
            </div>
          </div>
          {#if opened === j.id}
            <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
            <pre class="mt-3 max-h-72 overflow-auto rounded-md border border-line bg-sunk p-3 font-mono text-[0.8125rem] wrap-anywhere whitespace-pre-wrap" tabindex="0">{j.last_output || 'It printed nothing.'}</pre>
          {/if}
        </li>
      {:else}<li class="px-4 py-3.5 text-dim">No jobs. Add one to run a command inside the app at fixed times.</li>{/each}
    </ul>
  {/if}
</Frame>

<Dialog bind:this={form} title={chosen ? 'Edit job' : 'Add job'} action="Save" onsubmit={async () => {
  await (chosen ? api('PATCH', `/apps/${id}/crons/${chosen.id}`, { schedule, command, enabled: chosen.enabled }) : api('POST', `/apps/${id}/crons`, { schedule, command }));
  await load();
}}>
  <div class="field"><label for="cmd">Command</label><input class="input font-mono" id="cmd" required placeholder="npm run cleanup" autocomplete="off" autocapitalize="none" spellcheck="false" bind:value={command} /><p class="hint">Runs in a shell inside the app's container.</p></div>
  <Schedule bind:value={schedule} />
</Dialog>
<Dialog bind:this={drop} bad title="Remove this job?" action="Remove job" onsubmit={async () => { await api('DELETE', `/apps/${id}/crons/${chosen?.id}`); await load(); }}>
  <p class="font-mono text-[0.8125rem] wrap-anywhere">{chosen?.command}</p>
</Dialog>
