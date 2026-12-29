<script lang="ts">
  import { icons, type IconName } from "./icons";

  interface Props { name: IconName; size?: number }
  let { name, size = 15 }: Props = $props();
</script>

<svg aria-hidden="true" width={size} height={size} viewBox="0 0 24 24" fill={name === "stop" ? "currentColor" : "none"} stroke="currentColor" stroke-width={name === "more" ? 2.6 : 1.8} stroke-linecap="round" stroke-linejoin="round">
  <path d={icons[name]} />
</svg>

<style>
  svg { flex: none; }
</style>
