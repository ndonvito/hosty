<script lang="ts" generics="T extends string | number | null">
  /** One of a list. For long lists use Combobox. */
  import type { ComponentProps } from 'svelte';
  import Picker from './Picker.svelte';

  let { value = $bindable(), onchange, ...rest }: Omit<ComponentProps<typeof Picker<T>>, 'chosen' | 'onpick' | 'multiple'> & {
    value: T;
    onchange?: (value: T) => void;
  } = $props();
</script>

<Picker {...rest} chosen={[value]} onpick={(v) => { if (v === value) return; value = v; onchange?.(v); }} />
