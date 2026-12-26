<script setup lang="ts">
import { ref } from 'vue'
import { Check, X } from '@lucide/vue'
import { calibrating, drawing273, type Foot } from '../binding'
import { useFootCommand } from '../footCommand'
import sole from '../assets/sole273.json'
import SoleDiagram from './SoleDiagram.vue'

const props = defineProps<{ feet: Foot[]; blocked: boolean }>()
const dialog = ref<HTMLDialogElement>()
const { verify, pending, problem } = useFootCommand(() => props.blocked)

function locked(f: Foot) {
  return props.blocked || pending.value || !f.check?.verified || !f.reading?.latest ||
    f.reading.interrupted || f.sampling || calibrating(f.check.calibration)
}

function open() {
  problem.value = ''
  dialog.value?.showModal()
}
defineExpose({ open })
</script>

<template>
  <dialog ref="dialog" aria-labelledby="layout-title" @cancel="pending && $event.preventDefault()">
    <header class="row">
      <h2 id="layout-title">核对鞋垫点位</h2>
      <button class="icon-button" aria-label="关闭点位核对" :disabled="pending" @click="dialog?.close()"><X /></button>
    </header>
    <p>参考图 · 长 {{ sole.lengthMm }} mm，最宽 {{ sole.widthMm }} mm，感应点直径 {{ sole.diameterMm }} mm</p>
    <p class="hint">六点核验后默认按原图纸预览。足尖朝上，从鞋尖 P6 到鞋跟 P1，逐脚核对。仅在尺寸、方向和位置都相符时确认。</p>
    <div class="pair">
      <section v-for="f in feet" :key="f.side.id" :aria-label="f.side.label + '参考布局'">
        <h3 :class="f.side.id">{{ f.side.label }} {{ f.side.short }}</h3>
        <div class="drawing">
          <SoleDiagram :side="f.side.short" :points="sole.pointsMm[f.side.short]" :class="f.side.id" />
        </div>
        <p v-if="f.check?.layout === drawing273" class="warning">图纸暂用 · 实物未核对</p>
        <p v-else-if="f.check?.layout" class="inline"><Check />实物已核对</p>
        <p v-else class="hint">{{ f.check?.verified ? '未核对 · 仅通道' : '请先完成本脚六点核验' }}</p>
        <button class="secondary" :disabled="locked(f)"
          @click="verify(f, { type: 'setLayout', layout: f.check?.layout === sole.id ? null : 'sole273-v1' })">
          {{ f.check?.layout === sole.id ? '撤销' + f.side.label + '点位' : '确认' + f.side.label + '与图一致' }}
        </button>
        <button v-if="f.check?.verified && f.check.layout !== sole.id" class="link" :disabled="locked(f)"
          @click="verify(f, { type: 'setLayout', layout: f.check.layout ? null : drawing273 })">
          {{ f.check.layout ? '仅显示通道' : '恢复图纸预览' }}
        </button>
      </section>
    </div>
    <p v-if="problem" role="alert" class="warning">{{ problem }}</p>
    <p class="hint">图纸只提供参考位置。断流、重连或设备移位后不沿用实物确认。</p>
  </dialog>
</template>

<style scoped>
dialog { width: min(580px, 94vw); max-height: 95vh; padding: 1.2rem 1.5rem; }
p { margin-top: .55rem; line-height: 1.55; }
.pair { display: grid; grid-template-columns: 1fr 1fr; gap: 1rem; margin: .9rem 0; }
section { display: flex; flex-direction: column; align-items: center; padding: .85rem .4rem; border-radius: 14px; background: var(--sidebar); }
.drawing { height: clamp(160px, 36vh, 300px); margin-top: .6rem; }
section p { font-size: .88rem; }
section .warning { padding-top: 0; }
section button { margin-top: .5rem; }
section button.link { font-size: .88rem; min-height: 2rem; margin-top: .2rem; }
@media (max-height: 640px) {
  .pair { margin: .4rem 0; }
  .drawing { height: 30vh; }
  section { padding: .45rem .3rem; }
}
</style>
