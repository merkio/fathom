<script setup lang="ts">
// A draggable edge between two panels, also moved with the arrow keys.
const props = defineProps<{
  /** `vertical`: a line between columns. */
  orientation: "vertical" | "horizontal";
  /** The size in pixels of the panel it resizes. */
  value: number;
  min: number;
  max: number;
  /** The panel is after the splitter, so dragging towards it makes it smaller. */
  reverse?: boolean;
  label: string;
}>();
const emit = defineEmits<{ change: [size: number] }>();

const clamp = (n: number) => Math.round(Math.min(props.max, Math.max(props.min, n)));
const sign = () => (props.reverse ? -1 : 1);

function drag(event: PointerEvent): void {
  const horizontal = props.orientation === "horizontal";
  const start = horizontal ? event.clientY : event.clientX;
  const from = props.value;
  const move = (e: PointerEvent) =>
    emit("change", clamp(from + sign() * ((horizontal ? e.clientY : e.clientX) - start)));
  const stop = () => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", stop);
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", stop);
  event.preventDefault();
}

function key(event: KeyboardEvent): void {
  const [less, more] =
    props.orientation === "horizontal" ? ["ArrowUp", "ArrowDown"] : ["ArrowLeft", "ArrowRight"];
  if (event.key !== less && event.key !== more) return;
  event.preventDefault();
  emit("change", clamp(props.value + sign() * (event.key === more ? 16 : -16)));
}
</script>

<template>
  <div
    class="splitter"
    :class="orientation"
    role="separator"
    tabindex="0"
    :aria-orientation="orientation"
    :aria-label="label"
    :aria-valuenow="value"
    :aria-valuemin="min"
    :aria-valuemax="max"
    @pointerdown="drag"
    @keydown="key"
  />
</template>

<style scoped>
.splitter {
  flex: none;
  background: var(--border);
  position: relative;
  z-index: 2;
  touch-action: none;
}

.splitter::after {
  content: "";
  position: absolute;
  inset: -3px;
}

.splitter.vertical {
  width: 1px;
  cursor: col-resize;
}

.splitter.horizontal {
  height: 1px;
  cursor: row-resize;
}

.splitter:hover,
.splitter:focus-visible {
  background: var(--accent);
  outline: 1px solid var(--accent);
}
</style>
