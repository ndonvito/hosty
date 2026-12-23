<script lang="ts">
  import Archive from '@lucide/svelte/icons/archive';
  import Bell from '@lucide/svelte/icons/bell';
  import Check from '@lucide/svelte/icons/check';
  import Globe from '@lucide/svelte/icons/globe';
  import ShieldCheck from '@lucide/svelte/icons/shield-check';
  import { api, get } from './api';
  import Frame from './Frame.svelte';
  import { attempt } from './state.svelte';

  /** What is worth doing after the installation. Gone when all is done, or hidden. */
  type Key = 'security' | 'address' | 'messages' | 'backups';
  let c = $state<Record<Key | 'hidden', boolean>>();
  get<typeof c>('/checklist').then((r) => (c = r), () => {});
  const steps = [
    { key: 'security', icon: ShieldCheck, name: 'Secure the server', about: 'Firewall, security updates, and SSH only with a key.', href: '/settings/security', action: 'Open' },
    { key: 'messages', icon: Bell, name: 'Get messages by email', about: 'Outages, failed deployments and new versions. Discord, Slack and Telegram work too.', href: '/settings/notifications/email', action: 'Set up' },
    { key: 'address', icon: Globe, name: 'Give this panel a domain', about: 'It then opens without the warning about the certificate.', href: '/settings', action: 'Set up' },
    { key: 'backups', icon: Archive, name: 'Plan backups', about: 'Of hosty itself, and of your databases once you have some.', href: '/backups', action: 'Set up' },
  ] as const;
  const done = $derived(steps.filter((s) => c?.[s.key]).length);
</script>

{#if c && !c.hidden && done < steps.length}
  <Frame title="Finish setting up" sub="{done} of {steps.length} done. Everything here is optional." main flush>
    {#snippet actions()}<button class="btn" onclick={() => attempt(async () => { await api('DELETE', '/checklist'); if (c) c.hidden = true; }, 'Hidden. You find all of it in the menu.')}>Hide</button>{/snippet}
    <ul class="rows">
      {#each steps as s (s.key)}
        <li class="flex items-center gap-3 px-4 py-3.5">
          <span class="tile {c[s.key] ? 'text-good' : ''}">{#if c[s.key]}<Check />{:else}<s.icon />{/if}</span>
          <div class="min-w-0 flex-1"><p class="font-medium {c[s.key] ? 'text-dim' : ''}">{s.name}{#if c[s.key]}<span class="sr-only">, done</span>{/if}</p><p class="text-[0.8125rem] text-dim">{s.about}</p></div>
          {#if !c[s.key]}<a class="btn flex-none" href={s.href} aria-label="{s.action}: {s.name}">{s.action}</a>{/if}
        </li>
      {/each}
    </ul>
  </Frame>
{/if}
