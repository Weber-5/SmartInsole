import { errorMessage } from './native'
import type { footStatus, VerifyAction } from './binding'
import { serialAction } from './serial'
import { useBleCommand } from './ble'

export function useFootCommand(readonly = () => false) {
  const { send, operate, pending, problem } = useBleCommand()
  async function verify(foot: ReturnType<typeof footStatus>, action: VerifyAction) {
    const { epoch, link, check, side } = foot
    if (!epoch || !check || pending.value || readonly() || foot.sampling) return
    const request = { side: side.short, ticket: check.ticket, action }
    if (link?.subscription) {
      await operate(epoch, { type: 'verify', subscription: link.subscription, request })
      return
    }
    pending.value = true
    problem.value = ''
    try {
      await serialAction({ type: 'verify', epoch, request })
    } catch (e) {
      problem.value = errorMessage(e)
    } finally {
      pending.value = false
    }
  }
  return { send, pending, problem, verify }
}
