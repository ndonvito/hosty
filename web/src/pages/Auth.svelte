<script lang="ts">
  import { api } from '../lib/api';
  let { setup, ondone }: { setup: boolean; ondone: () => Promise<void> } = $props();
  let token = $state('');
  let email = $state('');
  let password = $state('');
  let code = $state('');
  let needCode = $state(false);
  let error = $state('');
  let busy = $state(false);

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    error = '';
    try {
      if (setup) await api('POST', '/setup', { token, email, password });
      else {
        const r = await api<{ code_needed?: boolean }>('POST', '/login', { email, password, code });
        if (r.code_needed) {
          needCode = true;
          return;
        }
      }
      await ondone();
    } catch (e) {
      error = (e as Error).message;
    } finally {
      busy = false;
    }
  }
</script>

<main class="mx-auto w-full max-w-sm px-4 pt-[14vh] pb-12">
  <p class="mb-8 text-lg font-bold tracking-tight">hosty</p>
  <h1>{setup ? 'Set up your server' : 'Sign in'}</h1>
  <form onsubmit={submit} class="mt-6 flex flex-col gap-5">
    {#if setup}
      <div class="field">
        <label for="token">Setup token</label>
        <input class="input font-mono" id="token" required autocomplete="off" spellcheck="false" autocapitalize="none" aria-describedby="token-hint" bind:value={token} />
        <p id="token-hint" class="hint">The installer printed it. To see it again, run <code class="font-mono">sudo cat /var/lib/hosty/setup-token</code></p>
      </div>
    {/if}
    {#if needCode}
      <div class="field">
        <label for="code">Code from your authenticator app</label>
        <!-- svelte-ignore a11y_autofocus -->
        <input class="input font-mono" id="code" required autofocus inputmode="numeric" autocomplete="one-time-code" pattern="\d{'{6}'}" maxlength="6" bind:value={code} />
      </div>
    {:else}
      <div class="field">
        <label for="email">Email</label>
        <input class="input" id="email" type="email" required autocomplete="username" bind:value={email} />
      </div>
      <div class="field">
        <label for="password">Password</label>
        <input class="input" id="password" type="password" required minlength={setup ? 10 : undefined} autocomplete={setup ? 'new-password' : 'current-password'} bind:value={password} />
        {#if setup}<p class="hint">At least 10 characters.</p>{/if}
      </div>
    {/if}
    <p role="alert" class="text-bad empty:hidden">{error}</p>
    <button class="btn btn-main" disabled={busy}>{setup ? 'Create account' : 'Sign in'}</button>
  </form>
</main>
