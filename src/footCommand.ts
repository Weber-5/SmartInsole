import { errorMessage } from './native'
import type { footStatus, FootAction } from './binding'
import { serialAction } from './serial'
import { useBleCommand } from './ble'

export function useFootCommand() {
  const { send, operate, pending, problem } = useBleCommand()
  async function configure(foot: ReturnType<typeof footStatus>, action: FootAction) {
    const { epoch, link, check, side } = foot
    if (!epoch || !check || pending.value || !check.receipt) return
    const request = { side: side.short, ticket: check.ticket, action }
    if (link?.subscription) {
      await operate(epoch, { type: 'configure', subscription: link.subscription, request })
      return
    }
    pending.value = true
    problem.value = ''
    try {
      await serialAction({ type: 'configure', epoch, request })
    } catch (e) {
      problem.value = errorMessage(e)
    } finally {
      pending.value = false
    }
  }
  return { send, pending, problem, configure }
}
