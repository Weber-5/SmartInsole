<script setup lang="ts">
import { sides, type Snapshot } from '../native'
import type { Link } from '../ble'
import { footStatus } from '../binding'
import type { SerialStatus } from '../serial'
const props = defineProps<{
  snapshot: Snapshot; detailed?: boolean; diagnosing?: boolean; links?: Link[]
  serial?: SerialStatus | null | undefined
}>()
function diagnostic(side: typeof sides[number]) {
  const foot = footStatus(side, props.serial, props.links)
  if (foot.link?.recording) return '留样中'
  const hz = foot.reading?.frequencyHz
  return (hz == null ? '' : hz.toFixed(1) + ' Hz · ') + foot.status
}
</script>

<template>
  <div v-for="side in sides" :key="side.id" class="row side-row">
    <div class="inline">
      <span class="side-badge" :class="side.id">{{ side.short }}</span>
      <span>{{ side.label }}{{ detailed ? '鞋垫' : '' }}</span>
    </div>
    <span v-if="snapshot.connectedSides.includes(side.id)" class="inline">
      <span class="dot connected"></span>已连接
    </span>
    <span v-else class="inline muted"><span class="dot"></span>{{ diagnostic(side) }}</span>
  </div>
</template>

<style scoped>
.side-row { padding-block: clamp(10px, 1.6vh, 16px); }
.side-row + .side-row { border-top: 1px solid var(--line); }
</style>
