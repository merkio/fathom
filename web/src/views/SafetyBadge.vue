<script setup lang="ts">
import type { StatementKind } from "@protocol";
import { BADGES } from "@/stores/ai";

defineProps<{ kind: StatementKind }>();
</script>

<template>
  <span class="badge" :class="kind.toLowerCase()">{{ BADGES[kind] }}</span>
</template>

<style scoped>
.badge {
  display: inline-block;
  font-size: 10.5px;
  font-weight: 700;
  border-radius: 4px;
  padding: 1px 6px;
  border: 1px solid currentColor;
  color: var(--text-muted);
}

.read {
  color: var(--success);
}

.write {
  color: var(--warning);
}

.ddl,
.admin {
  color: var(--danger);
}
</style>
