import { isTauri } from './in-tauri'
import { createSecondBrainClient } from '../lib/second-brain-client'

/** No browser/dev-server/remote fallback for protected Second Brain IPC. */
export function nativeSecondBrainClient(boundary: () => string) {
  return createSecondBrainClient({
    async invoke(command, args) {
      if (!isTauri()) throw new Error('Native Second Brain is unavailable in this environment')
      const { invoke } = await import('@tauri-apps/api/core')
      return invoke(command, args)
    },
    async listenInvalidated(handler) {
      if (!isTauri()) throw new Error('Native Second Brain is unavailable in this environment')
      const { listen } = await import('@tauri-apps/api/event')
      return listen<unknown>('second-brain://invalidated', event => handler(event.payload))
    },
  }, boundary)
}
