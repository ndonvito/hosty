<script lang="ts" generics="T extends string | number">
  /** One of a few short options, next to each other. */
  let { label, options, value = $bindable() }: { label: string; options: [T, string][]; value: T } = $props();
  const id = $props.id();
</script>

<fieldset class="inline-flex rounded-lg border border-edge bg-sunk p-0.5">
  <legend class="sr-only">{label}</legend>
  {#each options as [v, name] (v)}
    <label class="flex min-h-7 cursor-pointer items-center rounded-md px-2.5 text-[0.8125rem] whitespace-nowrap text-dim has-checked:bg-card has-checked:font-medium has-checked:text-ink has-checked:shadow-xs has-focus-visible:outline-2 has-focus-visible:outline-main pointer-coarse:min-h-9">
      <input class="sr-only" type="radio" name={id} value={v} bind:group={value} />{name}
    </label>
  {/each}
</fieldset>
