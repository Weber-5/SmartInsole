<script setup lang="ts">
import { HardDrive } from '@lucide/vue'
import SideStatus from '../components/SideStatus.vue'
import { sides, type Snapshot } from '../native'
defineProps<{ snapshot: Snapshot; diagnosing: boolean }>()
</script>

<template>
  <div class="monitor">
    <section aria-labelledby="pressure-title" class="pressure">
      <h2 id="pressure-title">足底压力</h2>
      <div class="insoles">
        <figure v-for="side in sides" :key="side.id" :class="side.id">
          <svg viewBox="0 0 192 450" aria-hidden="true">
            <defs>
              <path
                :id="'sole-' + side.id"
                d="M112 6C156 6 181 40 185 100C190 159 152 191 152 248C152 288 169 321 165 372C162 416 138 444 104 444C63 444 43 410 41 365C38 302 38 275 20 221C2 168 2 142 13 102C28 48 62 6 112 6Z"
              />
              <pattern :id="'mesh-' + side.id" width="8" height="8" patternUnits="userSpaceOnUse">
                <circle cx="4" cy="4" r="0.9" fill="currentColor" opacity=".18" />
              </pattern>
            </defs>
            <use :href="'#sole-' + side.id" fill="currentColor" fill-opacity=".055"
              stroke="currentColor" stroke-opacity=".42" stroke-width="1.5" />
            <use :href="'#sole-' + side.id" :fill="'url(#mesh-' + side.id + ')'" />
          </svg>
          <figcaption>{{ side.label }}</figcaption>
        </figure>
      </div>
      <p class="waiting">
        {{ diagnosing ? '等待鞋垫数据' : snapshot.connectedSides.length ? '等待有效信号' : '等待连接鞋垫' }}
      </p>
    </section>
    <div class="signals">
      <section aria-labelledby="load-title" class="load">
        <h2 id="load-title">左右负荷</h2>
        <div class="ratio">
          <div v-for="side in sides" :key="side.id">
            <strong :class="side.id" aria-label="不可用">—</strong>{{ side.label }}
          </div>
        </div>
        <p class="hint">需双脚有效信号和负载标定</p>
      </section>
      <section aria-labelledby="chart-title" class="chart">
        <div class="row">
          <h2 id="chart-title">压力曲线</h2>
          <div class="inline legend">
            <span class="left">左脚</span><span class="right">右脚</span>
          </div>
        </div>
        <div class="grid">
          <i v-for="n in 5" :key="n" aria-hidden="true"></i>
          <span class="hint">等待压力信号</span>
        </div>
      </section>
      <section aria-labelledby="acquisition-title" class="status">
        <div class="row">
          <h2 id="acquisition-title">采集状态</h2>
          <span class="hint">{{ diagnosing ? '等待实时数据' : '暂无信号' }}</span>
        </div>
        <SideStatus :snapshot="snapshot" :diagnosing="diagnosing" />
        <div class="storage inline hint" role="status" aria-label="保存状态">
          <HardDrive aria-hidden="true" />{{ snapshot.saving ? '保存中' : '无待保存数据' }}
        </div>
      </section>
    </div>
  </div>
</template>

<style scoped>
.monitor {
  flex: 1;
  min-height: 0;
  display: grid;
  grid-template-columns: 55% 45%;
  grid-template-rows: minmax(0, 1fr);
  padding-block: var(--gap);
}
.pressure, .signals { display: flex; flex-direction: column; min-height: 0; }
.pressure { border-right: 1px solid var(--line); padding-right: var(--gap); }
.pressure h2 { font-size: clamp(21px, 2vw, 28px); }
.insoles {
  flex: 1;
  min-height: 264px;
  display: flex;
  justify-content: center;
  gap: 7%;
  margin: clamp(16px, 3vh, 36px) 0;
}
figure {
  margin: 0;
  min-height: 0;
  width: 41%;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 12px;
}
figure svg { flex: 1; width: 100%; height: 0; min-height: 220px; }
figure.right svg { transform: scaleX(-1); }
figcaption { font-weight: 600; }
.waiting { color: var(--muted); text-align: center; padding-bottom: 4px; }
.signals { padding-left: var(--gap); }
.ratio { display: flex; justify-content: space-around; margin: 1.8vh 0; text-align: center; }
.ratio div { color: var(--muted); font-size: .95em; }
.ratio strong { display: block; font-size: clamp(30px, 3.2vw, 46px); line-height: 1; margin-bottom: 6px; }
.load p { text-align: center; }
.load p::before {
  content: '';
  display: block;
  height: 9px;
  border-radius: 6px;
  background: var(--soft);
  margin-bottom: 10px;
}
.signals section + section { border-top: 1px solid var(--line); margin-top: 2.4vh; padding-top: 2.4vh; }
.chart { display: flex; flex-direction: column; flex: 1; }
.legend { font-size: .85em; gap: 16px; }
.legend span::before { content: ''; display: inline-block; width: 19px; border-top: 3px solid; vertical-align: middle; margin-right: 6px; }
.legend .right::before { border-top-style: dashed; }
.grid {
  position: relative;
  display: flex;
  flex-direction: column;
  justify-content: space-between;
  flex: 1;
  min-height: 68px;
  margin-top: 2.6vh;
  border-left: 1px solid var(--line);
  border-bottom: 1px solid var(--line);
}
.grid .hint {
  position: absolute;
  left: 50%;
  top: 50%;
  transform: translate(-50%, -50%);
  background: var(--paper);
  padding: 2px 10px;
}
i { border-top: 1px dashed var(--line); }
.status .row { margin-bottom: 4px; }
.storage { width: 100%; border-top: 1px solid var(--line); padding-top: 1.8vh; }
@media (max-height: 640px) {
  .ratio { margin: 6px 0; }
  .load p::before { display: none; }
}
</style>
