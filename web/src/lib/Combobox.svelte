<script lang="ts" generics="T extends string | number | null">
  /** One of a long list, found by typing. */
  import type { ComponentProps } from 'svelte';
  import Select from './Select.svelte';

  let { value = $bindable(), ...rest }: Omit<ComponentProps<typeof Select<T>>, 'search'> = $props();
</script>

<Select {...rest} search bind:value />
