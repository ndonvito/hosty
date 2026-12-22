<script lang="ts">
  import { api, get, type Metrics } from '../lib/api';
  import Consumers from '../lib/Consumers.svelte';
  import { size } from '../lib/format';
  import Frame from '../lib/Frame.svelte';
  import History from '../lib/History.svelte';
  import Page from '../lib/Page.svelte';
  import { attempt, can } from '../lib/state.svelte';

  let m = $state<Metrics>();
  get<Metrics>('/metrics').then((r) => (m = r), () => {});
  let busy = $state(false);
  let freed = $state('');
</script>

<Page title="Monitoring" sub="The whole server, one value a minute, kept for a week.">
  <History path="/history" disk memory={m?.memory?.[1]} note={m ? `${m.cores} ${m.cores === 1 ? 'core' : 'cores'}, so CPU can reach ${m.cores * 100} %` : ''} />
  <Consumers />
  {#if can.admin}
    <Frame title="Disk cleanup" sub="Hosty does this every night by itself.">
      <div class="flex flex-wrap items-center gap-3">
        <button class="btn" disabled={busy} onclick={async () => { busy = true; await attempt(async () => (freed = size((await api<{ freed: number }>('POST', '/clean')).freed).join(' '))); busy = false; }}>{busy ? 'Cleaning up' : 'Clean up now'}</button>
        <p class="text-dim" role="status">{freed ? `${freed} freed.` : 'Removes images and build files that no app needs. Volumes and the versions you can roll back to stay.'}</p>
      </div>
    </Frame>
  {/if}
</Page>
