<script lang="ts" generics="T extends string | number">
  /** Any number of a list. A long list can be searched. */
  import type { ComponentProps } from 'svelte';
  import Picker from './Picker.svelte';

  let { value = $bindable(), options, ...rest }: Omit<ComponentProps<typeof Picker<T>>, 'chosen' | 'onpick' | 'multiple' | 'search'> & { value: T[] } = $props();
</script>

<Picker {...rest} {options} multiple search={options.length > 7} chosen={value} onpick={(v) => (value = value.includes(v) ? value.filter((x) => x !== v) : [...value, v])} />
