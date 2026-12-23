<script lang="ts">
  import MultiSelect from '../lib/MultiSelect.svelte';
  import { api, get, type Overview, type Project, type Role } from '../lib/api';
  import Copy from '../lib/Copy.svelte';
  import Dialog from '../lib/Dialog.svelte';
  import Frame from '../lib/Frame.svelte';
  import Page from '../lib/Page.svelte';
  import { attempt, shared } from '../lib/state.svelte';

  interface Member { id: string; email: string; role: Role; totp: boolean; created_at: number; projects: string[] | null; owns: string[] }
  let team = $state<{ users: Member[]; invites: { email: string; role: Role; expires_at: number }[] }>();
  let projects = $state<Project[]>([]);
  const load = () => attempt(async () => { [team, { projects }] = await Promise.all([get<NonNullable<typeof team>>('/team'), get<Overview>('/overview')]); });
  load();
  const roles: [Role, string, string][] = [
    ['viewer', 'Viewer', 'Sees apps, logs and analytics. Changes nothing.'],
    ['deployer', 'Deployer', 'Also deploys and changes apps, variables and domains.'],
    ['admin', 'Admin', 'Everything, including the server itself.'],
  ];
  const role = (r: Role) => roles.find((x) => x[0] === r)?.[1] ?? r;
  const access = (m: Member) => (m.projects ? projects.filter((p) => m.projects?.includes(p.id)).map((p) => p.name).join(', ') || 'No project' : 'All projects');

  let form: Dialog;
  let drop: Dialog;
  let editing = $state<Member>();
  let email = $state('');
  let chosen = $state<Role>('viewer');
  let limited = $state(false);
  let only = $state<string[]>([]);
  let owns = $state<string[]>([]);
  /** Projects this person can see, and so could own. */
  const seen = $derived(projects.filter((p) => !limited || only.includes(p.id)));
  const owned = (m: Member) => projects.filter((p) => m.owns.includes(p.id)).map((p) => p.name).join(', ');
  let link = $state('');
  let sent = $state('');
  function edit(m?: Member) {
    editing = m;
    email = m?.email ?? '';
    chosen = m?.role ?? 'viewer';
    limited = !!m?.projects;
    only = [...(m?.projects ?? [])];
    owns = [...(m?.owns ?? [])];
    form.open();
  }
  async function save() {
    const body = { role: chosen, projects: chosen !== 'admin' && limited ? only : null, owns: chosen === 'deployer' ? owns.filter((o) => seen.some((p) => p.id === o)) : [] };
    if (editing) await api('PATCH', `/team/${editing.id}`, body);
    else {
      link = location.origin + (await api<{ path: string }>('POST', '/team/invites', { email, ...body })).path;
      sent = email;
    }
    await load();
  }
</script>

<Page title="Team" sub="Give clients or colleagues their own access.">
  {#snippet actions()}<button class="btn btn-main" onclick={() => edit()}>Invite someone</button>{/snippet}
  {#if link}
    <div class="note">
      <p class="font-medium">Send this link to {sent}</p>
      <p class="mt-2 flex flex-wrap items-center gap-3"><span class="font-mono text-[0.8125rem] wrap-anywhere">{link}</span><Copy value={link} /></p>
      <p class="hint mt-2">It works once, for 7 days, and is shown only now. Hosty does not send it by itself.</p>
    </div>
  {/if}
  {#if team}
    <Frame title="People" main flush>
      <ul class="rows">
        {#each team.users as m (m.id)}
          <li class="flex flex-wrap items-center justify-between gap-3 px-4 py-3.5">
            <div class="min-w-0"><p class="font-medium wrap-anywhere">{m.email}{m.id === shared.user?.id ? ' (you)' : ''}</p><p class="text-[0.8125rem] text-dim">{role(m.role)} · {access(m)}{owned(m) ? ` · owns ${owned(m)}` : ''}{m.totp ? ' · two-factor login' : ''}</p></div>
            {#if m.id !== shared.user?.id}<div class="flex gap-2"><button class="btn" onclick={() => edit(m)}>Change</button><button class="btn" onclick={() => { editing = m; drop.open(); }}>Remove</button></div>{/if}
          </li>
        {/each}
      </ul>
    </Frame>
    {#if team.invites.length}
      <Frame title="Open invitations" flush>
        <ul class="rows">
          {#each team.invites as i (i.email)}
            <li class="flex flex-wrap items-center justify-between gap-3 px-4 py-3.5">
              <div class="min-w-0"><p class="font-medium wrap-anywhere">{i.email}</p><p class="text-[0.8125rem] text-dim">{role(i.role)} · valid until {new Date(i.expires_at * 1000).toLocaleDateString()}</p></div>
              <button class="btn" onclick={() => attempt(async () => { await api('DELETE', `/team/invites/${encodeURIComponent(i.email)}`); if (sent === i.email) link = ''; await load(); })}>Withdraw</button>
            </li>
          {/each}
        </ul>
      </Frame>
    {/if}
  {/if}
</Page>

<Dialog bind:this={form} title={editing ? `Access of ${editing.email}` : 'Invite someone'} action={editing ? 'Save' : 'Create invitation'} onsubmit={save}>
  {#if !editing}<div class="field"><label for="ie">Email</label><input class="input" id="ie" type="email" required autocomplete="off" bind:value={email} /></div>{/if}
  <fieldset class="flex flex-col gap-2"><legend class="mb-1.5 font-medium">Role</legend>
    {#each roles as [v, name, text] (v)}<label class="choice"><input type="radio" value={v} bind:group={chosen} /><span>{name}<span class="hint">{text}</span></span></label>{/each}
  </fieldset>
  {#if chosen !== 'admin' && projects.length}
    <fieldset class="flex flex-col gap-2"><legend class="mb-1.5 font-medium">Projects</legend>
      <label class="flex items-center gap-2.5"><input type="radio" value={false} bind:group={limited} /> All projects</label>
      <label class="flex items-center gap-2.5"><input type="radio" value={true} bind:group={limited} /> Only these</label>
      {#if limited}<MultiSelect label="Projects" required placeholder="Choose projects" options={projects.map((p) => ({ value: p.id, label: p.name }))} bind:value={only} />{/if}
    </fieldset>
  {/if}
  {#if chosen === 'deployer' && seen.length}
    <div class="field"><label for="own">Owner of</label><MultiSelect id="own" placeholder="No project" options={seen.map((p) => ({ value: p.id, label: p.name }))} bind:value={owns} /><p class="hint">Owners may also delete the project and what is in it. Otherwise only admins can.</p></div>
  {/if}
</Dialog>
<Dialog bind:this={drop} bad title="Remove {editing?.email}?" action="Remove" onsubmit={async () => { await api('DELETE', `/team/${editing?.id}`); await load(); }}>
  <p>They are signed out at once and can no longer sign in. Their apps keep running.</p>
</Dialog>
