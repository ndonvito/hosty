<script lang="ts">
  import Eye from '@lucide/svelte/icons/eye';
  import KeyRound from '@lucide/svelte/icons/key-round';
  import ShieldX from '@lucide/svelte/icons/shield-x';
  import Terminal from '@lucide/svelte/icons/terminal';
  import { api, get } from '../lib/api';
  import Dialog from '../lib/Dialog.svelte';
  import { ago, browser, count } from '../lib/format';
  import Frame from '../lib/Frame.svelte';
  import Page from '../lib/Page.svelte';
  import { attempt, poll } from '../lib/state.svelte';
  import Stats from '../lib/Stats.svelte';
  import Status from '../lib/Status.svelte';

  interface Row { id: number; at: number; last: number; kind: string; level: 'info' | 'warn' | 'bad'; ip: string; user: string; detail: string; agent: string; count: number }
  interface Summary { visitors: number; failed: number; refused: number; ssh_failed: number; bad: number | null; top: { ip: string; count: number; last: number; kinds: string[] }[]; keep_days: number }

  /** What each kind means. */
  const names: Record<string, string> = {
    visit: 'Opened the panel',
    login: 'Signed in',
    login_new: 'Signed in from a new address',
    login_failed: 'Sign-in failed',
    code_failed: 'Wrong two-factor code',
    throttled: 'Tried too often',
    logout: 'Signed out',
    password_failed: 'Wrong password to confirm a change',
    setup: 'Set up this server',
    setup_failed: 'Wrong setup token',
    invite: 'Accepted an invitation',
    invite_failed: 'Unknown invitation',
    session_moved: 'Continued from another address',
    session_changed: 'Sign-in used by another browser',
    token_failed: 'Wrong access token',
    token_moved: 'Access token used from another address',
    account: 'Account',
    secrets: 'Looked at secrets',
    no_session: 'Asked for data without signing in',
    denied: 'Not allowed to do this',
    forged: 'Change requested by another website or program',
    hook_failed: 'Webhook with a wrong signature',
    hook_lost: 'Webhook sent to an address that does not exist here',
    probe: 'Looked for weak spots',
    blocked: 'Blocked',
    banned: 'Banned',
    ssh: 'SSH login',
    ssh_new: 'SSH login from a new address',
    ssh_failed: 'SSH login failed',
    ssh_keys: 'New access to the server',
  };
  const groups: [id: string, name: string][] = [
    ['', 'Everything'], ['warnings', 'Warnings'], ['bad', 'Signs of a break-in'], ['visits', 'Visits'], ['signins', 'Sign-ins'], ['account', 'Accounts and secrets'], ['refused', 'Refused'], ['ssh', 'SSH'],
  ];

  let group = $state('');
  let ip = $state('');
  let typed = $state('');
  let sum = $state<Summary>();
  let rows = $state<Row[]>();
  let more = $state(false);
  let busy = $state(false);
  let block: Dialog;
  let blocking = $state('');

  const page = (before?: number) => get<{ rows: Row[]; more: boolean }>(`/security/log?${new URLSearchParams({ group, ip, ...(before ? { before: String(before) } : {}) })}`);
  async function load() {
    const asked = group + ip;
    const [s, r] = await Promise.all([get<Summary>('/security/summary'), page()]);
    // Another filter was chosen in the meantime.
    if (asked !== group + ip) return;
    sum = s;
    // Older pages that are open stay open.
    const end = r.rows.at(-1)?.id ?? 0;
    const older = r.more ? (rows ?? []).filter((x) => x.id < end) : [];
    rows = [...r.rows, ...older];
    if (!older.length) more = r.more;
  }
  $effect(() => {
    void group;
    void ip;
    rows = undefined;
    return poll(() => attempt(load), 10000);
  });
  async function next() {
    const last = rows?.at(-1);
    if (!last) return;
    busy = true;
    await attempt(async () => {
      const r = await page(last.id);
      rows = [...(rows ?? []), ...r.rows];
      more = r.more;
    });
    busy = false;
  }
  function only(address: string) {
    ip = typed = address;
  }
  const time = (t: number) => new Date(t * 1000).toLocaleString();
</script>

<Page title="Security log" sub="Who opens this panel, who tries to get in, and signs of a break-in.">
  {#snippet actions()}<a class="btn" href="/settings/notifications">Get warnings as messages</a>{/snippet}
  {#if sum}
    {#if sum.bad}
      <div class="note flex flex-wrap items-center justify-between gap-3">
        <p>There was a sign of a break-in {ago(sum.bad)}. Check that it was you or somebody you know.</p>
        <button class="btn" onclick={() => { only(''); group = 'bad'; }}>Show</button>
      </div>
    {/if}
    <Stats stats={[
      { label: 'Visitors', icon: Eye, value: sum.visitors.toLocaleString(), note: 'addresses that opened the panel, in 24 hours' },
      { label: 'Failed sign-ins', icon: KeyRound, value: sum.failed.toLocaleString(), note: 'to the panel, in 24 hours' },
      { label: 'Refused', icon: ShieldX, value: sum.refused.toLocaleString(), note: 'requests to the panel, in 24 hours' },
      { label: 'Failed SSH logins', icon: Terminal, value: sum.ssh_failed.toLocaleString(), note: 'normal on the internet; use keys only' },
    ]} />
    {#if sum.top.length}
      <Frame title="Most refused addresses" sub="In the last 24 hours." flush>
        <ul class="rows">
          {#each sum.top as t (t.ip)}
            <li class="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5">
              <div class="min-w-0"><p class="font-mono text-sm wrap-anywhere">{t.ip}</p><p class="text-xs text-dim">{count(t.count, 'time')}, last {ago(t.last)}: {t.kinds.map((k) => names[k] ?? k).join(', ')}</p></div>
              <div class="flex gap-2"><button class="btn" onclick={() => only(t.ip)}>Show</button>{#if t.kinds.some((k) => k !== 'ssh_failed')}<button class="btn" onclick={() => { blocking = t.ip; block.open(); }}>Block</button>{/if}</div>
            </li>
          {/each}
        </ul>
      </Frame>
    {/if}
  {/if}
  <div class="flex flex-wrap items-end justify-between gap-4">
    <fieldset class="flex flex-wrap gap-2">
      <legend class="sr-only">Show</legend>
      {#each groups as [value, name] (value)}<label class="choice"><input type="radio" {value} bind:group /> {name}</label>{/each}
    </fieldset>
    <form class="flex items-end gap-2" onsubmit={(e) => { e.preventDefault(); ip = typed.trim(); }}>
      <div class="field"><label for="ip">Address</label><input class="input font-mono" id="ip" placeholder="203.0.113.7" autocomplete="off" autocapitalize="none" spellcheck="false" bind:value={typed} /></div>
      <button class="btn">Filter</button>
      {#if ip}<button type="button" class="btn" onclick={() => only('')}>Clear</button>{/if}
    </form>
  </div>
  <Frame title={ip ? `Entries from ${ip}` : 'Entries'} main flush>
    <ul class="rows">
      {#each rows ?? [] as r (r.id)}
        <li class="flex flex-wrap items-start justify-between gap-x-4 gap-y-1.5 px-4 py-2.5">
          <div class="min-w-0 flex-1 basis-72">
            <p class="flex flex-wrap items-center gap-x-2 gap-y-1">
              <span class="font-medium">{names[r.kind] ?? r.kind}</span>
              {#if r.level === 'bad'}<Status kind="bad" text="Check this" />{/if}
              {#if r.count > 1}<span class="text-xs text-dim tabular-nums">{r.count.toLocaleString()} times</span>{/if}
            </p>
            <p class="text-[0.8125rem] wrap-anywhere text-dim">{[r.user, r.detail].filter(Boolean).join(' · ')}</p>
          </div>
          <div class="text-xs text-dim sm:text-right">
            <p title={r.last > r.at ? `${time(r.at)} to ${time(r.last)}` : time(r.at)}>{ago(r.last)}</p>
            {#if r.ip}<p><button class="link font-mono wrap-anywhere" aria-label="Show only {r.ip}" onclick={() => only(r.ip)}>{r.ip}</button>{#if r.agent}<span title={r.agent}>{` · ${browser(r.agent)}`}</span>{/if}</p>{/if}
          </div>
        </li>
      {:else}<li class="px-4 py-3.5 text-dim">{rows ? 'Nothing here.' : 'Loading'}</li>{/each}
    </ul>
  </Frame>
  {#if more}<div><button class="btn" disabled={busy} onclick={next}>Show older entries</button></div>{/if}
  <p class="hint max-w-prose">The same thing from the same address within an hour is one entry. Entries are deleted after {sum?.keep_days ?? 90} days. Addresses are personal data: they stay on this server, and only admins see them.</p>
</Page>

<Dialog bind:this={block} bad title="Block {blocking}?" action="Block address" onsubmit={async () => { await api('POST', '/shield/blocks', { ip: blocking }); }}>
  <p>It can then open neither this panel nor any of your sites. SSH is not affected. You can undo this under Protection.</p>
</Dialog>
