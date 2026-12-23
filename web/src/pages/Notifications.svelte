<script lang="ts">
  import Channels from '../lib/Channels.svelte';
  import Page from '../lib/Page.svelte';

  /** A kind of channel to add right away. */
  let { add = '' }: { add?: string } = $props();
</script>

<Page title="Notifications" sub="Hosty writes to Discord, Slack, Telegram, email or your own webhook when something happens. Each channel hears about all projects, or only about some."><Channels {add} /></Page>
