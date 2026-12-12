import { CLOUD_BASE } from './config'
import { cloudContentAllowed, cloudContentConsented } from '../../lib/cloud-content-gate'
import { supabaseCloud } from './supabase'
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { useMemoryStore } from '../../stores/memoryStore'
import { PHASE8B_MANUAL_FIRST } from '../../lib/phase8b-build'
import { decodeSyncMemory, localSyncPayload, ordinarySyncMemoryEligible } from '../../lib/memory-sync-plan'

import { MemorySyncError, runMemorySyncProtocol, type MemorySyncSession } from './memory-sync-protocol'
export { MemorySyncError, type MemorySyncSession, type SyncedMemoryRecord } from './memory-sync-protocol'

export const collectionSyncSupported = (): boolean => !PHASE8B_MANUAL_FIRST
export const legacyCloudCopySupported = (): boolean => {
  const auth = useCloudAuthStore.getState()
  return collectionSyncSupported() && auth.status === 'signed-in' && !auth.offline &&
    !!auth.user?.id && useMemoryStore.getState().activeMemoryOwner === auth.user.id
}

/** No background activity or opt-in: callers explicitly own one bounded run. */
export async function withMemorySyncSession<T>(_ownerId: string, _work: (session: MemorySyncSession) => Promise<T>, signal?: AbortSignal): Promise<T> {
  // The current protocol synchronizes a whole collection, including legacy
  // endpoints. It cannot bind every record to a consented scope and destination.
  if (signal?.aborted) throw new MemorySyncError('cancelled', 'Memory synchronization cancelled. Some changes may already be saved.')
  throw new MemorySyncError('consent', 'Scoped cloud memory synchronization is unavailable.')
}

/** Foreground ordinary-LU sync. Raw callbacks never receive an unrestricted
 * transport: every write must match a current, verified, global legacy row.
 * Account replies remain untrusted inputs and cannot attest local provenance. */
export async function withLegacyMemorySyncSession<T>(ownerId: string, work: (session: MemorySyncSession) => Promise<T>, signal?: AbortSignal, allowSensitive = false): Promise<T> {
  return withBoundedLegacySession(ownerId, work, signal, allowSensitive, false)
}

/** Foreground maintenance of a server copy. This grants no local import or
 * upload authority. Finalization requires exact reads in this bounded session. */
export async function withLegacyCloudCopySession<T>(ownerId: string, work: (session: MemorySyncSession) => Promise<T>, signal?: AbortSignal): Promise<T> {
  return withBoundedLegacySession(ownerId, work, signal, false, true)
}

// Snapshot JSON data without invoking caller getters or serialization hooks.
function snapshot(value: unknown): string {
  const visit = (item: unknown): void => {
    if (item === null || typeof item === 'string' || typeof item === 'boolean' || (typeof item === 'number' && Number.isFinite(item))) return
    if (typeof item !== 'object' || (!Array.isArray(item) && Object.getPrototypeOf(item) !== Object.prototype)) throw new Error('Invalid snapshot')
    for (const key of Reflect.ownKeys(item)) {
      if (Array.isArray(item) && key === 'length') continue
      const descriptor = Object.getOwnPropertyDescriptor(item, key)!
      if (typeof key !== 'string' || key === 'toJSON' || !descriptor.enumerable || !('value' in descriptor)) throw new Error('Invalid snapshot')
      visit(descriptor.value)
    }
  }
  visit(value)
  const text = JSON.stringify(value)
  if (new TextEncoder().encode(text).length > 2_000_000) throw new Error('Invalid snapshot')
  return text
}

async function withBoundedLegacySession<T>(ownerId: string, work: (session: MemorySyncSession) => Promise<T>, signal: AbortSignal | undefined, allowSensitive: boolean, maintenance: boolean): Promise<T> {
  const controller = new AbortController()
  const denied = () => {
    const error = new MemorySyncError('consent', 'This memory is not available for ordinary account synchronization.')
    controller.abort(error)
    return error
  }
  if (!collectionSyncSupported()) throw denied()
  if (signal?.aborted) throw new MemorySyncError('cancelled', 'Memory synchronization cancelled. Some changes may already be saved.')
  const revision = useMemoryStore.getState().memoryCollectionRevision
  const entries = useMemoryStore.getState().entries
  const cancel = () => controller.abort(new MemorySyncError('cancelled', 'Memory synchronization cancelled. Some changes may already be saved.'))
  const check = () => {
    if (controller.signal.aborted) throw controller.signal.reason
    const auth = useCloudAuthStore.getState(), memory = useMemoryStore.getState()
    if (auth.status !== 'signed-in' || auth.offline || auth.user?.id !== ownerId || memory.activeMemoryOwner !== ownerId || memory.memoryCollectionRevision !== revision || (maintenance && memory.entries !== entries)) {
      controller.abort(new MemorySyncError('account', 'Memory synchronization stopped because the account changed'))
      throw controller.signal.reason
    }
  }
  const changed = () => { try { check() } catch { /* check latched the revocation */ } }
  const off = [useCloudAuthStore.subscribe(changed), useMemoryStore.subscribe(changed)]
  signal?.addEventListener('abort', cancel, {once:true})
  if (signal?.aborted) cancel()
  try {
    check()
    const consent = await new Promise<boolean>((resolve, reject) => {
      const stop = () => reject(controller.signal.reason)
      controller.signal.addEventListener('abort', stop, {once:true})
      void cloudContentAllowed().then(resolve, reject).finally(() => controller.signal.removeEventListener('abort', stop))
      if (controller.signal.aborted) stop()
    })
    if (!consent) throw denied()
    check()
    return await runMemorySyncProtocol({store:useCloudAuthStore,sdk:supabaseCloud,send:fetch,base:CLOUD_BASE}, ownerId, async native => {
      const globalIds = new Set<string>()
      let previousSnapshot: string | undefined
      let currentRows: Awaited<ReturnType<MemorySyncSession['pull']>> | undefined
      const assertCurrent = () => {
        check(); native.assertCurrent()
        if (!cloudContentConsented()) { controller.abort(denied()); throw controller.signal.reason }
      }
      const result = await work({
        assertCurrent,
        async pullLegacy() {
          assertCurrent()
          if (!maintenance) throw denied()
          const previous = await native.pullLegacy()
          assertCurrent()
          try { previousSnapshot = snapshot(previous); return JSON.parse(previousSnapshot) as unknown[] }
          catch { throw new MemorySyncError('invalid', 'Invalid previous cloud memories') }
        },
        async finalizeLegacy(memories, revisions) {
          assertCurrent()
          if (!maintenance || previousSnapshot === undefined || !currentRows) throw denied()
          let supplied: string
          try { supplied = snapshot(memories) } catch { throw denied() }
          if (supplied !== previousSnapshot) throw denied()
          const ids = new Set<string>()
          const rows = new Map(currentRows.map(row => [row.memory_id, row]))
          for (const raw of JSON.parse(previousSnapshot) as unknown[]) {
            let memory: ReturnType<typeof decodeSyncMemory>
            try { memory = decodeSyncMemory(raw) } catch { throw denied() }
            if (memory.scope !== undefined || memory.sensitive || ids.has(memory.id)) throw denied()
            ids.add(memory.id)
            const local = useMemoryStore.getState().entries.find(entry => entry.id === memory.id)
            const row = rows.get(memory.id)
            if ((local && !ordinarySyncMemoryEligible(local)) || !row || revisions[memory.id] !== row.revision) throw denied()
          }
          if (Object.keys(revisions).length !== ids.size) throw denied()
          const exactRevisions = Object.fromEntries([...ids].map(id => [id, rows.get(id)!.revision]))
          assertCurrent()
          // Only the independent server snapshot is echoed. Never serialize
          // the caller's object or any local memory content.
          const exactPrevious = JSON.parse(previousSnapshot) as unknown[]
          previousSnapshot = undefined
          await native.finalizeLegacy(exactPrevious, exactRevisions)
          assertCurrent()
        },
        async pull() {
          assertCurrent()
          const rows = await native.pull()
          assertCurrent()
          currentRows = rows.filter(row => {
            if (row.deleted) return true
            try {
              const memory = decodeSyncMemory(row.payload)
              if (memory.scope !== undefined || (maintenance && memory.sensitive)) return false
              globalIds.add(row.memory_id)
              return true
            } catch { return false }
          })
          return maintenance ? currentRows.map(row => ({...row})) : currentRows
        },
        async write(id, expectedRevision, payload) {
          assertCurrent()
          if (maintenance) throw denied()
          const memory = useMemoryStore.getState()
          const current = memory.entries.find(entry => entry.id === id)
          let safePayload: ReturnType<typeof localSyncPayload> | null = null
          if (payload !== null) {
            if (!current || !ordinarySyncMemoryEligible(current) || (current.sensitive && !allowSensitive)) throw denied()
            let expected: string, supplied: string
            try { safePayload = localSyncPayload(current); expected = JSON.stringify(safePayload); supplied = JSON.stringify(decodeSyncMemory(payload)) }
            catch { throw denied() }
            if (expected !== supplied) throw denied()
          } else {
            const pending = memory.memorySyncPending[ownerId]?.[id]
            const known = memory.memorySyncBaselines[ownerId]?.[id] ?? pending
            const uncertainFirstWrite = expectedRevision === 0 && pending?.revision === 0 && typeof pending.hash === 'string' && /^[a-f0-9]{64}$/.test(pending.hash)
            if ((!globalIds.has(id) && !uncertainFirstWrite) || !known || !Number.isSafeInteger(known.revision) ||
                (current && !ordinarySyncMemoryEligible(current))) throw denied()
          }
          // Send the reconstructed local value, never an untrusted object's
          // getters/toJSON or a caller reference after validation.
          const saved = await native.write(id,expectedRevision,safePayload === null ? null : {...safePayload})
          assertCurrent()
          if (safePayload !== null) {
            let matches = false
            try { matches = JSON.stringify(decodeSyncMemory(saved.payload)) === JSON.stringify(safePayload) } catch { /* fail closed */ }
            if (!matches) throw new MemorySyncError('invalid','Invalid memory synchronization response')
          }
          return saved
        },
      })
      assertCurrent()
      return result
    }, controller.signal)
  } catch (error) {
    if (controller.signal.aborted && controller.signal.reason instanceof MemorySyncError) throw controller.signal.reason
    throw error
  } finally {
    controller.abort()
    off.forEach(remove => remove())
    signal?.removeEventListener('abort',cancel)
  }
}
