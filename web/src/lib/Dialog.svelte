<script lang="ts">
  import type { Snippet } from 'svelte';
  import { attempt } from './state.svelte';

  let { title, action, bad = false, onsubmit, children }: {
    title: string;
    action: string;
    bad?: boolean;
    onsubmit: () => Promise<unknown>;
    children?: Snippet;
  } = $props();
  const id = $props.id();
  let el: HTMLDialogElement | undefined;
  let busy = $state(false);
  export const open = () => el?.showModal();

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    // The action may have moved to another page, which removes this dialog.
    if (await attempt(onsubmit)) el?.close();
    busy = false;
  }
</script>

<dialog bind:this={el} aria-labelledby={id} class="card m-auto w-[min(30rem,calc(100vw-2rem))] p-6 text-ink">
  <form onsubmit={submit} class="flex flex-col gap-4">
    <h1 {id} class="text-lg">{title}</h1>
    {@render children?.()}
    <div class="flex justify-end gap-2 pt-1">
      <!-- svelte-ignore a11y_autofocus -->
      <button type="button" class="btn" autofocus={bad} onclick={() => el?.close()}>Cancel</button>
      <button class="btn {bad ? 'btn-bad' : 'btn-main'}" disabled={busy}>{action}</button>
    </div>
  </form>
</dialog>
