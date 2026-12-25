<script setup lang="ts">
import { computed, watchEffect } from "vue";
import { useLayout } from "@/stores/layout";
import { useServer } from "@/stores/server";
import { useSession } from "@/stores/session";
import TokenPage from "@/views/TokenPage.vue";
import Workbench from "@/views/Workbench.vue";

const layout = useLayout();
const server = useServer();
const session = useSession();

watchEffect(() => {
  const theme = layout.prefs.theme;
  if (theme === "System") delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = theme.toLowerCase();
});

const reason = computed(() => (server.link.kind === "waiting" ? server.link.reason : null));
const reload = () => window.location.reload();
</script>

<template>
  <TokenPage v-if="session.phase === 'token'" />
  <main v-else-if="session.phase === 'outdated'" class="center">
    <h1>Fathom</h1>
    <p role="alert">{{ session.message }}</p>
    <button type="button" class="btn primary" @click="reload">Reload</button>
  </main>
  <Workbench v-else-if="server.welcome" />
  <main v-else class="center" role="status">
    <h1>Fathom</h1>
    <p v-if="reason">{{ reason }} Trying again...</p>
    <p v-else class="row"><span class="spinner" />Connecting...</p>
  </main>
</template>

<style scoped>
.center {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 12px;
  height: 100%;
}
</style>
