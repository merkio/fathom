<script setup lang="ts">
// A modal dialog on the native `<dialog>`: the rest of the page is inert, Esc closes, and focus
// returns to where it was. Focus is placed once, when it opens (on the `autofocus` element):
// a library that moves it again later would send what is being typed into another field.
//
// Esc first takes back what `back` says is on top inside the dialog (a question, a form), as the
// presenter's `close_dialog` does; the close button always closes.
import { onBeforeUnmount, onMounted, ref, useId } from "vue";
import Icon from "./Icon.vue";

// An absent boolean prop is `false` in Vue, hence the default.
const props = withDefaults(
  defineProps<{ title: string; width?: string; closable?: boolean; back?: () => boolean }>(),
  { width: "440px", closable: true, back: undefined },
);
const emit = defineEmits<{ close: [] }>();
const titleId = useId();
const dialog = ref<HTMLDialogElement | null>(null);

// The component exists only while its dialog is open.
const before = document.activeElement as HTMLElement | null;
let leaving = false;

onMounted(() => dialog.value?.showModal());
onBeforeUnmount(() => {
  leaving = true;
  dialog.value?.close();
  if (document.activeElement === document.body && before?.isConnected) before.focus();
});

function request(): void {
  if (props.closable) emit("close");
}

function escape(): void {
  if (!props.back?.()) request();
}

/** A browser may close a dialog over our heads (Esc twice). */
function closed(): void {
  if (leaving) return;
  if (props.closable) emit("close");
  else dialog.value?.showModal();
}
</script>

<template>
  <dialog
    ref="dialog"
    class="app-dialog"
    :style="{ width }"
    :aria-labelledby="titleId"
    @cancel.prevent="escape"
    @close="closed"
  >
    <header>
      <div>
        <h1 :id="titleId">{{ title }}</h1>
        <slot name="subtitle" />
      </div>
      <button v-if="closable" type="button" class="btn quiet icon" aria-label="Close" @click="request">
        <Icon name="close" :size="12" />
      </button>
    </header>
    <div class="content">
      <slot />
    </div>
    <footer v-if="$slots.footer">
      <slot name="footer" />
    </footer>
  </dialog>
</template>

<style scoped>
.app-dialog[open] {
  display: flex;
  flex-direction: column;
  max-height: calc(100vh - 48px);
  max-width: calc(100vw - 32px);
  padding: 0;
  color: var(--text);
  background: var(--bg);
  border: 1px solid var(--border);
  border-radius: 12px;
  box-shadow: var(--shadow);
}

.app-dialog::backdrop {
  background: rgb(10 12 16 / 45%);
}

header {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
  padding: 18px 20px 8px;
}

.content {
  padding: 0 20px 4px;
  overflow: auto;
}

footer {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
  padding: 12px 20px 18px;
}
</style>
