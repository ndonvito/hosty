<script lang="ts">
  import { api } from '../lib/api';
  import { go } from '../lib/state.svelte';
  let { ondone }: { ondone: () => Promise<void> } = $props();
  const token = location.hash.slice(1);
  let who = $state<{ email: string; role: string }>();
  let password = $state('');
  let error = $state('');
  let busy = $state(false);
  api<{ email: string; role: string }>('POST', '/invite', { token }).then((r) => (who = r), (e) => (error = e.message));
  async function submit(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    error = '';
    try {
      await api('POST', '/invite/accept', { token, password });
      go('/');
      await ondone();
    } catch (e) {
      error = (e as Error).message;
    }
    busy = false;
  }
</script>

<svelte:head><title>Join · hosty</title></svelte:head>
<main class="mx-auto w-full max-w-sm px-4 pt-[12vh] pb-12">
  <p class="mb-5 flex items-center justify-center gap-2.5 text-lg font-semibold"><img src="/icon.svg" alt="" class="size-8" /> hosty</p>
  <div class="rounded-2xl border border-line bg-frame p-1"><div class="card p-6">
    <h1 class="text-xl">Join this server</h1>
    {#if who}
      <form onsubmit={submit} class="mt-5 flex flex-col gap-5">
        <div class="field"><label for="email">Email</label><input class="input" id="email" type="email" readonly autocomplete="username" value={who.email} /></div>
        <div class="field"><label for="password">Choose a password</label><input class="input" id="password" type="password" required minlength="10" autocomplete="new-password" bind:value={password} /><p class="hint">At least 10 characters.</p></div>
        <p role="alert" class="text-bad empty:hidden">{error}</p>
        <button class="btn btn-main" disabled={busy}>Create account</button>
      </form>
    {:else}
      <p role="alert" class="mt-4 {error ? 'text-bad' : 'text-dim'}">{error || 'Checking the invitation'}</p>
      {#if error}<p class="mt-4"><a class="link" href="/">Sign in instead</a></p>{/if}
    {/if}
  </div></div>
</main>
