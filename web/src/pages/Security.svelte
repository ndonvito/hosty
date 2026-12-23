<script lang="ts">
  import { api, get, type Security } from '../lib/api';
  import Copy from '../lib/Copy.svelte';
  import Dialog from '../lib/Dialog.svelte';
  import Frame from '../lib/Frame.svelte';
  import Page from '../lib/Page.svelte';
  import { attempt, poll, say } from '../lib/state.svelte';
  import Status from '../lib/Status.svelte';

  type Step = 'firewall' | 'updates' | 'fail2ban';
  let s = $state<Security>();
  let error = $state('');
  let running = $state('');
  let ip = $state('');
  let now = $state(Date.now());
  async function load() {
    // The answer of a running step is newer.
    if (running) return;
    try {
      const r = await get<Security>('/security');
      if (!running) s = r;
      error = '';
    } catch (e) {
      error = (e as Error).message;
    }
  }
  $effect(() => poll(load, 15000));
  get<{ public_ip: string }>('/server').then((r) => (ip = r.public_ip), () => {});
  const trial = $derived(s?.ssh.state === 'trial');
  $effect(() => {
    if (!trial) return;
    const t = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(t);
  });
  const left = $derived(Math.max(0, Math.round((s?.ssh.until ?? 0) - now / 1000)));
  // Time is up: passwords are on again.
  $effect(() => { if (trial && s?.ssh.until && left === 0) load(); });

  async function set(step: string, action: string) {
    running = step;
    try {
      s = await api<Security>('POST', `/security/${step}/${action}`);
    } finally {
      running = '';
    }
  }
  const steps: { id: Step; name: string; about: string; off: string }[] = [
    { id: 'firewall', name: 'Firewall', about: 'Closes every port that hosty and SSH do not need. Ports that you publish from an app or a database stay open.', off: 'Every program on this server that listens on a public address can then be reached from the internet.' },
    { id: 'updates', name: 'Automatic security updates', about: 'Ubuntu and Debian install their security fixes by themselves, once a day.', off: 'You then have to install security fixes by hand.' },
    { id: 'fail2ban', name: 'fail2ban', about: 'Blocks addresses that keep guessing passwords, for SSH and this panel. Optional: with SSH by key only it adds little, and it uses 20 to 40 MB of memory.', off: 'Addresses that guess passwords are no longer blocked.' },
  ];
  const on = (id: Step) => !!s?.[id].on;
  let ask: Dialog;
  let chosen = $state(steps[0]);
  let keys: Dialog;
  let passwords: Dialog;
  const ready = $derived(s?.ssh.admins.filter((a) => a.key).map((a) => a.name) ?? []);
  const without = $derived(s?.ssh.admins.filter((a) => !a.key).map((a) => a.name) ?? []);
  const user = $derived(s?.ssh.admins[0]?.name ?? 'root');
  const port = $derived(s?.firewall.ssh_ports[0] ?? 22);
  const login = $derived(`ssh ${port === 22 ? '' : `-p ${port} `}${ready[0] ?? user}@${ip}`);
  const command = $derived(`ssh ${port === 22 ? '' : `-p ${port} `}${user}@${ip} "mkdir -p -m 700 ~/.ssh && cat >> ~/.ssh/authorized_keys && chmod 600 ~/.ssh/authorized_keys"`);
</script>

{#snippet line(text: string)}<div class="mt-1.5 flex flex-wrap items-center gap-3"><code class="min-w-0 rounded-md bg-sunk px-2 py-1 font-mono text-[0.8125rem] wrap-anywhere">{text}</code><Copy value={text} /></div>{/snippet}

<Page title="Security" sub="Protects the server itself. Every step can be undone here.">
  {#if error}<p class="note text-bad" role="alert">{error}</p>{/if}
  <Frame title="Protection of the server" main flush>
    <ul class="rows">
      {#each steps as x (x.id)}
        {const other = $derived(x.id === 'firewall' ? s?.firewall.other : '')}
        <li class="flex flex-wrap items-center justify-between gap-x-4 gap-y-3 px-4 py-3.5">
          <div class="min-w-0 flex-1 basis-64">
            <p class="flex flex-wrap items-center gap-x-2.5 gap-y-1"><span class="font-medium">{x.name}</span>
              {#if running === x.id}<Status kind="warn" text="Working" />{:else if other && !on(x.id)}<Status kind="good" text="Managed by {other}" />{:else if s}<Status kind={on(x.id) ? 'good' : 'dim'} text={on(x.id) ? 'On' : 'Off'} />{/if}</p>
            <p class="mt-0.5 max-w-prose text-[0.8125rem] text-dim">{x.about}</p>
          </div>
          {#if s && !(other && !on(x.id))}<button class="btn flex-none" disabled={!!running} aria-label="Turn {on(x.id) ? 'off' : 'on'} {x.name}" onclick={() => { chosen = x; ask.open(); }}>Turn {on(x.id) ? 'off' : 'on'}</button>{/if}
        </li>
      {/each}
      <li class="flex flex-col gap-3 px-4 py-3.5">
        <div class="flex flex-wrap items-center justify-between gap-x-4 gap-y-3">
          <div class="min-w-0 flex-1 basis-64">
            <p class="flex flex-wrap items-center gap-x-2.5 gap-y-1"><span class="font-medium">SSH only with a key</span>
              {#if running === 'ssh'}<Status kind="warn" text="Working" />{:else if s}<Status kind={trial ? 'warn' : s.ssh.state === 'keys' ? 'good' : 'dim'} text={trial ? 'Waiting for you' : s.ssh.state === 'keys' ? 'On' : 'Off'} />{/if}</p>
            <p class="mt-0.5 max-w-prose text-[0.8125rem] text-dim">Turns off passwords for SSH, so nobody can guess one. Passwords come back after 10 minutes, unless you confirm that you can still log in.</p>
          </div>
          {#if s?.ssh.state === 'passwords' && ready.length}<button class="btn flex-none" disabled={!!running} onclick={() => keys.open()}>Turn passwords off</button>
          {:else if s?.ssh.state === 'keys' && s.ssh.ours}<button class="btn flex-none" disabled={!!running} onclick={() => passwords.open()}>Allow passwords</button>{/if}
        </div>
        {#if trial}
          <div class="note" role="status">
            <p class="font-medium">Can you still log in? Open a new terminal and try:</p>
            {@render line(login)}
            <p class="mt-2.5 text-dim">{s?.ssh.seen ? 'Somebody has logged in with a key since the change.' : 'Nobody has logged in with a key since the change.'} Passwords come back in <span class="tabular-nums">{Math.floor(left / 60)}:{String(left % 60).padStart(2, '0')}</span>.</p>
            <div class="mt-3 flex flex-wrap gap-2">
              <button class="btn btn-main" disabled={!!running} onclick={() => attempt(() => set('ssh', 'keep'), 'SSH only takes keys now')}>It works, keep it</button>
              <button class="btn" disabled={!!running} onclick={() => attempt(() => set('ssh', 'off'), 'Passwords work again')}>Allow passwords again</button>
            </div>
          </div>
        {:else if s?.ssh.state === 'passwords' && !ready.length}
          <div class="note">
            <p class="font-medium">First give this server your key.</p>
            <ol class="mt-2 ml-5 list-decimal space-y-3">
              <li>On your own computer, make a key if you have none yet. Press Enter at every question.{@render line('ssh-keygen -t ed25519')}</li>
              <li>Send it to the server. In PowerShell, start the line with <code class="font-mono">Get-Content</code> instead of <code class="font-mono">cat</code>.{@render line(`cat ~/.ssh/id_ed25519.pub | ${command}`)}</li>
            </ol>
            <button class="btn mt-3" onclick={() => attempt(load)}>Check again</button>
          </div>
        {/if}
      </li>
    </ul>
  </Frame>
</Page>

<Dialog bind:this={ask} bad={on(chosen.id)} title="Turn {on(chosen.id) ? 'off' : 'on'} {chosen.id === 'updates' ? 'automatic updates' : chosen.id === 'firewall' ? 'the firewall' : chosen.name}?" action="Turn {on(chosen.id) ? 'off' : 'on'}"
  onsubmit={async () => { const [x, to] = [chosen, on(chosen.id) ? 'off' : 'on']; await set(x.id, to); say(`${x.name}: ${to}`); }}>
  {#if on(chosen.id)}<p>{chosen.off}</p>
  {:else if chosen.id === 'firewall'}
    <p>These ports stay open: {s?.firewall.ssh_ports.join(', ')} for SSH, 80 and 443 for your sites, and 8443 for this panel.</p>
    {#if s?.firewall.closes.length}
      <div class="note"><p class="font-medium">These programs can then no longer be reached from outside:</p>
        <ul class="mt-1.5 ml-5 list-disc">{#each s.firewall.closes as c, i (i)}<li>{c.name}, port {c.port} ({c.kind.toUpperCase()})</li>{/each}</ul>
        <p class="mt-1.5">If you need one, allow it afterwards on the server, for example with <code class="font-mono">sudo ufw allow {s.firewall.closes[0].port}/{s.firewall.closes[0].kind}</code>.</p></div>
    {/if}
  {:else}<p>This can take a minute, because the server may have to download it first.</p>{/if}
</Dialog>
<Dialog bind:this={keys} title="Turn off SSH passwords?" action="Turn passwords off" onsubmit={() => set('ssh', 'on')}>
  <p>{ready.length === 1 ? 'This user has a key' : 'These users have a key'}: <strong>{ready.join(', ')}</strong>. Make sure it is yours.</p>
  {#if without.length}<p class="note">{without.join(', ')} {without.length === 1 ? 'has' : 'have'} no key and can then no longer log in with SSH.</p>{/if}
  <p>Nothing is final yet: passwords come back after 10 minutes unless you confirm on this page that you can still log in. Terminals that are open stay open.</p>
</Dialog>
<Dialog bind:this={passwords} bad title="Allow SSH passwords again?" action="Allow passwords" onsubmit={() => set('ssh', 'off')}>
  <p>Everybody on the internet can then try to guess the passwords of this server.</p>
</Dialog>
