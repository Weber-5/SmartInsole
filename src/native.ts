import { invoke } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { z } from 'zod'

import { defaults, experiment } from './preferences'

export const sides = [
  { id: 'left', short: 'L', label: '左脚' },
  { id: 'right', short: 'R', label: '右脚' },
] as const

const settings = z.strictObject({
  appearance: z.enum(['system', 'light', 'dark']), experiment: experiment.default(defaults), directory: z.string().nullable().default(null),
})
export type Settings = z.infer<typeof settings>
export type Appearance = Settings['appearance']

const snapshot = z.object({
  schema: z.literal(1),
  instance: z.uuid(),
  pid: z.int().positive(),
  version: z.string().min(1),
  connectedSides: z.array(z.enum(['left', 'right'])),
  trialId: z.uuid().nullable(),
  saving: z.boolean(),
  settings,
  settingsUnreadable: z.boolean(),
  basicGraphics: z.boolean(),
})
export type Snapshot = z.infer<typeof snapshot>

export async function getSnapshot() {
  return snapshot.parse(await invoke<unknown>('get_snapshot'))
}

export async function saveSettings(value: Settings, directoryToken: string | null) {
  const result = await invoke<unknown>('save_settings', {
    requestId: crypto.randomUUID(),
    settings: value, directoryToken,
  })
  return settings.parse(result)
}

export function errorMessage(error: unknown): string {
  const detail = z.object({ message: z.string(), code: z.string() }).safeParse(error)
  return detail.success ? detail.data.message : '工作台暂时无法响应，请重试或重新启动 Smartsole。'
}

export function closeWindow() {
  return getCurrentWindow().close()
}
