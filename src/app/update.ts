import { api, errorMessage } from '../lib/ipc'
import { set, toast } from './store'

/** Checks, and downloads if there is something newer. Quiet when it was not asked for. */
export async function startUpdate(automatic: boolean) {
  try {
    const update = await api.updateCheck(automatic)
    if (!update) return
    set({ update })
    if (update.state === 'restart') toast(`Simple Files ${update.version} is installed. Restart to use it.`)
  } catch (e) {
    if (!automatic) toast(errorMessage(e))
  }
}
