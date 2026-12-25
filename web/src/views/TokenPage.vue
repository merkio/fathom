<script setup lang="ts">
import { ref } from "vue";
import { useSession } from "@/stores/session";

const session = useSession();
const token = ref("");

function submit(): void {
  if (token.value.trim()) session.enter(token.value.trim());
}
</script>

<template>
  <main class="page">
    <form class="card" @submit.prevent="submit">
      <h1>Fathom</h1>
      <p class="muted">
        This server needs its access token. It is in the address the server printed when it started
        (<code>#token=...</code>), or in <code>FATHOM_SERVER_TOKEN</code>.
      </p>
      <p v-if="session.message" class="danger" role="alert">{{ session.message }}</p>
      <div class="field">
        <label for="token">Access token</label>
        <input id="token" v-model="token" type="password" autofocus autocomplete="current-password" />
      </div>
      <button type="submit" class="btn primary">Connect</button>
    </form>
  </main>
</template>

<style scoped>
.page {
  display: grid;
  place-items: center;
  height: 100%;
  background: var(--surface);
}

.card {
  display: flex;
  flex-direction: column;
  gap: 12px;
  width: min(420px, calc(100vw - 32px));
  background: var(--bg);
  border: 1px solid var(--border);
  border-radius: 12px;
  padding: 24px;
}
</style>
