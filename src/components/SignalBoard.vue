<script setup lang="ts">
import { computed, ref } from 'vue'
import { preferences } from '../preferences'
import { formatReading, localTime } from '../preview'
import { response } from '../signals'
import type { SignalFoot } from '../monitor'
import SoleDiagram from './SoleDiagram.vue'
import SignalChart from './SignalChart.vue'

const props = defineProps<{ feet: SignalFoot[]; offline?: boolean }>()
const heat = ref(false)
const panels = computed(() => props.feet.map((foot) => ({
  ...foot, delta: foot.values ? response(foot.values.fsrV, foot.baseline) : undefined,
})))
const spatial = computed(() => panels.value.some((f) => f.points && f.values))
const volts = computed(() => preferences.value.millivolts ? 'mV' : 'V')
const pressure = (v?: number) => v === undefined ? '—' : preferences.value.millivolts
  ? formatReading(v * 1000, 3) : formatReading(v)
const canHeat = computed(() => panels.value.some((f) => f.points && f.delta))
const heating = computed(() => canHeat.value && heat.value)
</script>

<template>
  <div class="signals">
    <section class="pressure" aria-label="足底压力">
      <div class="row head">
        <h3>足底压力</h3>
        <div class="segments" role="group" aria-label="压力显示方式">
          <button :disabled="!spatial" :aria-pressed="spatial && !heating" @click="heat = false">传感点</button>
          <button :disabled="!canHeat" :aria-pressed="heating" @click="heat = true">热力图</button>
        </div>
      </div>
      <div class="pair">
        <section v-for="f in panels" :key="f.side.id" :aria-label="f.side.label + '读数'">
          <div class="side">
            <strong :class="f.side.id">{{ f.side.label }} {{ f.side.short }}</strong>
            <span class="hint">{{ f.status }}</span>
          </div>
          <template v-if="f.points && f.values && (!heating || f.delta)">
            <p class="basis" :class="f.provisional ? 'warning' : 'hint'">
              {{ f.provisional ? '图纸暂用 · 实物未核对' : '实物已核对' }}
            </p>
            <div class="diagram">
              <SoleDiagram :side="f.side.short" :class="f.side.id" :points="f.points" :delta="heating ? f.delta : undefined" />
            </div>
          </template>
          <p v-else class="hint reason">
            {{ !f.values ? '暂无有效帧' : !f.points ? '点位未核对 · 仅通道' : '未启用归零 · 仅原值' }}
          </p>
          <table :aria-label="f.side.label + '通道电压'">
            <thead><tr><th>通道</th><th>原值 {{ volts }}</th><th v-if="f.delta">压降 {{ volts }}</th></tr></thead>
            <tbody><tr v-for="n in 6" :key="n">
              <th :class="f.side.id">P{{ n }}</th>
              <td>{{ pressure(f.values?.fsrV[n - 1]) }}</td>
              <td v-if="f.delta">{{ pressure(f.delta[n - 1]) }}</td>
            </tr></tbody>
          </table>
        </section>
      </div>
      <div v-if="heating" class="scale">
        <span>0</span><i></i><span>3.3 V</span>
      </div>
      <p class="hint note" v-if="heating">相对压降 · 同一色标，轮廓内插值仅用于显示，超过 3.3 V 按上限着色。</p>
      <p class="hint note" v-else-if="spatial">足尖朝上 · 273 mm 布局。热力图需本脚归零并启用校准参考。</p>
      <p class="hint note" v-else>{{ offline ? '当前页没有可定位的有效观测。' : '可在「核对点位」恢复图纸预览。热力图还需本脚归零。' }}</p>
    </section>
    <div class="details">
      <SignalChart :feet="feet" :offline="!!offline" />
      <section aria-label="左右负荷">
        <div class="row"><h3>左右负荷</h3><span class="hint">不可用</span></div>
        <p class="hint">缺少负载标定和双脚时间配对依据。</p>
      </section>
      <section aria-label="分脚接收状态">
        <h3>{{ offline ? '试次来源与本页末帧' : '接收状态' }}</h3>
        <div v-for="f in feet" :key="f.side.id" class="stats">
          <div class="row">
            <strong :class="f.side.id">{{ f.side.label }} {{ f.side.short }} · {{ f.source || '—' }}</strong>
            <span>{{ f.frequencyHz == null ? '—' : formatReading(f.frequencyHz, 1) + ' Hz' }}</span>
            <span>{{ f.count ?? '—' }} 帧</span>
          </div>
          <p class="hint">{{ offline ? '本页最后有效' : '最近有效' }} {{ f.lastRxMs ? localTime(f.lastRxMs) : '—' }}
            <template v-if="f.values"> · 电池 {{ formatReading(f.values.batteryV, 2) }} V</template></p>
          <p v-if="f.warning" class="warning">{{ f.warning }}</p>
        </div>
        <details v-if="feet.some((f) => f.values)" class="axes">
          <summary>六轴原值</summary>
          <template v-for="f in feet" :key="f.side.id">
            <div v-if="f.values" class="hint">
              <strong :class="f.side.id">{{ f.side.label }} {{ f.side.short }} · X / Y / Z</strong>
              <p>加速度 (g)　{{ f.values.accelerationG.map((v) => formatReading(v)).join(' / ') }}</p>
              <p>角速度 (°/s)　{{ f.values.gyroDps.map((v) => formatReading(v)).join(' / ') }}</p>
            </div>
          </template>
        </details>
      </section>
      <p v-if="!offline" class="hint">双脚并发录制待实机核对。各脚独立接收，曲线按主机时间显示。</p>
    </div>
  </div>
</template>

<style scoped>
.signals { display: grid; grid-template-columns: minmax(0, 1.08fr) minmax(0, 1fr); gap: var(--gap); margin-block: 1rem; font-variant-numeric: tabular-nums; }
.pressure { border-right: 1px solid var(--line); padding-right: var(--gap); }
.pair { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: .85rem; margin-top: .75rem; }
.side { display: flex; align-items: center; justify-content: center; flex-wrap: wrap; gap: .25rem .55rem; font-size: .96rem; }
.basis { text-align: center; padding-top: .2rem; font-size: .8rem; line-height: 1.5; }
.head, .stats .row { flex-wrap: wrap; }
.segments button { font-size: .9rem; min-width: 4.5rem; padding: .3rem .6rem; }
.reason { text-align: center; padding: 1rem .2rem; border-radius: 10px; background: var(--sidebar); margin-top: .7rem; }
.diagram { height: clamp(200px, 34vh, 420px); margin-top: .55rem; }
table { width: 100%; margin-top: .7rem; text-align: right; font-size: .83rem; border-collapse: collapse; }
th:first-child { text-align: left; }
td, th { padding: .36rem .15rem; border-bottom: 1px solid var(--line); }
thead th { color: var(--muted); font-size: .93em; font-weight: 500; }
.note { font-size: .82rem; margin-top: .7rem; }
.scale { display: flex; align-items: center; gap: .65rem; margin-top: .85rem; font-size: .85rem; }
.scale i { flex: 1; height: .6rem; border-radius: 6px; background: linear-gradient(to right,#e8f4fc,#5bc1e8,#2ac49a,#ffd74f,#f57d31,#b92341); }
.details section + section { border-top: 1px solid var(--line); margin-top: 1rem; padding-top: .8rem; }
.details p { margin-top: .4rem; }
.stats { margin-block: .6rem; font-size: .92rem; overflow-wrap: anywhere; }
.stats p { font-size: .88em; padding: 0; margin-top: .15rem; }
.stats .row { display: grid; grid-template-columns: 1fr auto auto; gap: .9rem; }
.axes { font-size: .9rem; }
.axes div { margin-top: .6rem; }
.axes p { margin-top: .12rem; }
@media (max-width: 1090px) {
  .signals { gap: 1rem; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); }
  .pressure { padding-right: 1rem; }
  .pair { gap: .6rem; }
  table { font-size: .76rem; }
  td, th { padding: .35rem .08rem; }
}
@media (max-width: 940px) {
  .signals { grid-template-columns: 1fr; }
  .pressure { border-right: 0; padding: 0; }
  table { font-size: .92rem; }
}
</style>
