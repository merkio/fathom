<script setup lang="ts">
// A modal dialog: focus stays inside, Esc closes, and focus returns to where it was.
import Dialog from "primevue/dialog";
import { onBeforeUnmount, useId } from "vue";

// An absent boolean prop is `false` in Vue, hence the default.
const props = withDefaults(defineProps<{ title: string; width?: string; closable?: boolean }>(), {
  width: "440px",
  closable: true,
});
const emit = defineEmits<{ close: [] }>();
const titleId = useId();

// The component exists only while its dialog is open.
const before = document.activeElement as HTMLElement | null;
onBeforeUnmount(() => {
  setTimeout(() => {
    if (document.activeElement === document.body && before?.isConnected) before.focus();
  });
});

function visible(value: boolean): void {
  if (!value && props.closable) emit("close");
}
</script>

<template>
  <Dialog
    :visible="true"
    modal
    :draggable="false"
    :closable="closable"
    :close-on-escape="closable"
    :style="{ width }"
    :pt="{ mask: { class: 'app-mask' } }"
    :aria-labelledby="titleId"
    @update:visible="visible"
  >
    <template #header>
      <div>
        <h1 :id="titleId">{{ title }}</h1>
        <slot name="subtitle" />
      </div>
    </template>
    <template #closebutton="{ closeCallback }">
      <button type="button" class="btn quiet icon" aria-label="Close" @click="closeCallback">
        &#x2715;
      </button>
    </template>
    <slot />
    <template v-if="$slots.footer" #footer>
      <slot name="footer" />
    </template>
  </Dialog>
</template>
