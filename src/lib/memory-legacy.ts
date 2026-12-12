import { useMemoryStore, ordinaryUntrustedMemoryBatch, type MemoryImportResult } from '../stores/memoryStore'
import { useCloudAuthStore } from '../stores/cloudAuthStore'
import { withLegacyCloudCopySession, MemorySyncError, type SyncedMemoryRecord } from '../api/cloud/memory-sync'
import { decodeSyncMemory } from './memory-sync-plan'
import { flushMemoryPersist } from './memory-persistence'
import { isRecord } from '../types/json-guards'
import { cloudContentConsented } from './cloud-content-gate'
import { supabaseCloud } from '../api/cloud/supabase'

/**
 * Der Altpfad fuer alte Cloud-Erinnerungen im Desktop (R5-30, Entscheid des Inhabers
 * vom 12.09.2026).
 *
 * Vor dem heutigen Protokoll lag die Kontosammlung als EIN Blob in der Wolke.
 * Das Web kann diesen Blob ansehen und danach entfernen; der Desktop konnte es
 * nicht, also blieb die alte Kopie dort liegen, wo der Kunde sie nie zu
 * Gesicht bekam, und eine aeltere Fassung der App konnte weiter aus ihr lesen.
 *
 * Zwei Schritte, und der zweite geht nur ueber den ersten:
 *
 *  1. ANSEHEN (`reviewPreviousMemories`). Holt die alte Kopie und stellt sie
 *     neben die heutigen Fassungen. Nichts wird geschrieben. Der Befund lebt
 *     nur im Fenster; er wird nirgends gespeichert, damit eine alte Kopie
 *     nicht durch die Hintertuer wieder eine zweite Ablage wird.
 *  2. ENTFERNEN (`finalizePreviousMemories`). Schickt genau den angesehenen
 *     Befund zurueck. Der Server vergleicht ihn mit dem, was da ist, und
 *     riegelt in einem Zug ab. Ohne gesetztes Haekchen passiert nichts.
 *
 * Der Waechter dazwischen ist dieselbe Regel wie im Synchronisierungslauf: das
 * Konto, die Sammlung und die Fassung der Sammlung muessen dieselben sein wie
 * beim Ansehen. Wer zwischendrin etwas aendert, muss noch einmal hinsehen.
 */
export interface LegacyMemoryReview {
  owner: string
  collectionRevision: number
  entries: ReturnType<typeof useMemoryStore.getState>['entries']
  /** Die alte Kopie, roh und ungeprueft. */
  previous: unknown[]
  /** Die heutige Fassung jedes Eintrags aus der alten Kopie, Loeschungen mit. */
  current: SyncedMemoryRecord[]
}

// Reviews are foreground receipts, never persisted authority. Any intervening
// account/collection/edit transition invalidates them even if it is reversed.
let reviewEpoch = 0
useCloudAuthStore.subscribe((state, before) => {
  if (state.status !== before.status || state.user?.id !== before.user?.id || state.offline !== before.offline) reviewEpoch++
})
useMemoryStore.subscribe((state, before) => {
  if (state.activeMemoryOwner !== before.activeMemoryOwner || state.memoryCollectionRevision !== before.memoryCollectionRevision || state.entries !== before.entries) reviewEpoch++
})
const issuedReviews = new WeakMap<LegacyMemoryReview, { epoch: number; previous: string; current: string; revisions: string }>()

function guard(review: Pick<LegacyMemoryReview, 'owner' | 'collectionRevision' | 'entries'>) {
  const state = useMemoryStore.getState()
  const auth = useCloudAuthStore.getState()
  if (auth.status !== 'signed-in' || auth.offline || auth.user?.id !== review.owner || state.activeMemoryOwner !== review.owner ||
    state.memoryCollectionRevision !== review.collectionRevision || state.entries !== review.entries) {
    throw new MemorySyncError('conflict', 'Memories changed. Review the previous cloud copy again.')
  }
}

export async function reviewPreviousMemories(owner: string, signal?: AbortSignal): Promise<LegacyMemoryReview> {
  const state = useMemoryStore.getState()
  const captured = { owner, collectionRevision: state.memoryCollectionRevision, entries: state.entries }
  guard(captured)
  return withLegacyCloudCopySession(owner, async session => {
    const current = () => { session.assertCurrent(); guard(captured) }
    await flushMemoryPersist(current)
    const previous = await session.pullLegacy()
    current()
    const ids = previous.map(item => {
      if (!isRecord(item) || typeof item.id !== 'string' || !item.id || item.id.length > 128 || item.id.trim() !== item.id) {
        throw new MemorySyncError('invalid', 'Previous cloud memories have invalid IDs. Export and review them before finalization.')
      }
      return item.id
    })
    if (new Set(ids).size !== ids.length) {
      throw new MemorySyncError('invalid', 'Previous cloud memories have duplicate IDs. Export and review them before finalization.')
    }
    const rows = new Map((await session.pull()).map(row => [row.memory_id, row]))
    current()
    const reviewed = ids.map(id => {
      const row = rows.get(id)
      // Jeder Eintrag der alten Kopie muss heute existieren, auch als
      // Loeschung. Sonst entfernt das Abriegeln etwas, das nirgends sonst
      // steht, und der Kunde merkt es an dem Tag, an dem er es sucht.
      if (!row) throw new MemorySyncError('invalid', 'Import and synchronize every previous memory before finalizing.')
      return { ...row, payload: row.deleted ? null : { ...decodeSyncMemory(row.payload) } }
    })
    const review = { ...captured, previous, current: reviewed }
    issuedReviews.set(review, { epoch: reviewEpoch, previous: JSON.stringify(previous), current: JSON.stringify(reviewed),
      revisions: JSON.stringify(Object.fromEntries(reviewed.map(row => [row.memory_id, row.revision]))) })
    return review
  }, signal)
}

export async function finalizePreviousMemories(review: LegacyMemoryReview, confirmed: boolean, signal?: AbortSignal): Promise<void> {
  if (!confirmed) throw new MemorySyncError('invalid', 'Confirm the reviewed legacy removal before continuing.')
  guard(review)
  const receipt = issuedReviews.get(review)
  const current = () => {
    guard(review)
    if (!receipt || receipt.epoch !== reviewEpoch || JSON.stringify(review.previous) !== receipt.previous || JSON.stringify(review.current) !== receipt.current ||
      JSON.stringify(Object.fromEntries(review.current.map(row => [row.memory_id, row.revision]))) !== receipt.revisions) {
      throw new MemorySyncError('conflict', 'Memories changed. Review the previous cloud copy again.')
    }
  }
  current()
  await withLegacyCloudCopySession(review.owner, async session => {
    session.assertCurrent(); current()
    // Re-read within the bounded session. The API permits only an exact
    // snapshot with every current revision; the server applies the final CAS.
    const previous = await session.pullLegacy()
    const rows = new Map((await session.pull()).map(row => [row.memory_id, row]))
    session.assertCurrent(); current()
    if (JSON.stringify(previous) !== receipt!.previous || review.current.some(row => rows.get(row.memory_id)?.revision !== row.revision)) {
      throw new MemorySyncError('conflict', 'Memories changed. Review the previous cloud copy again.')
    }
    await session.finalizeLegacy(JSON.parse(receipt!.previous) as unknown[], JSON.parse(receipt!.revisions) as Record<string, number>)
    session.assertCurrent(); current()
  }, signal)
  issuedReviews.delete(review)
}

export interface PreviousMemoriesImport {
  /** How many memories the previous cloud copy holds. 0: there is none. */
  found: number
  /** What the import did with them. Null when there was nothing to import. */
  result: MemoryImportResult | null
}

/** A separate foreground review: importing data never grants scoped authority. */
export type LegacyMemoryImportReview = Pick<LegacyMemoryReview, 'owner' | 'collectionRevision' | 'entries' | 'previous'>
type ImportReceipt = { epoch: number; snapshot: string; owner: string; collectionRevision: number;
  entries: LegacyMemoryImportReview['entries']; revoked: boolean; dispose(): void }
const issuedImportReviews = new WeakMap<LegacyMemoryImportReview, ImportReceipt>()
let activeImportReview: LegacyMemoryImportReview | undefined

/** Release a preview on cancellation, replacement or settings unmount. */
export function discardPreviousMemoriesImport(review: LegacyMemoryImportReview): void {
  const receipt = issuedImportReviews.get(review)
  issuedImportReviews.delete(review)
  if (activeImportReview === review) activeImportReview = undefined
  if (receipt) { receipt.revoked = true; receipt.dispose() }
}

export async function reviewPreviousMemoriesForImport(owner: string, signal?: AbortSignal): Promise<LegacyMemoryImportReview> {
  const state = useMemoryStore.getState()
  const captured = { owner, collectionRevision: state.memoryCollectionRevision, entries: state.entries }
  const epoch = reviewEpoch
  guard(captured)
  if (activeImportReview) discardPreviousMemoriesImport(activeImportReview)
  let review: LegacyMemoryImportReview | undefined
  try {
    const result = await withLegacyCloudCopySession(owner, async session => {
      session.assertCurrent(); guard(captured)
      const previous = await session.pullLegacy()
      session.assertCurrent(); guard(captured)
      if (epoch !== reviewEpoch || !ordinaryUntrustedMemoryBatch(previous)) {
        throw new MemorySyncError('invalid', 'Previous cloud memories are not an ordinary untrusted import.')
      }
      const snapshot = JSON.stringify(previous)
      review = { ...captured, previous: JSON.parse(snapshot) as unknown[] }
      // Retain SDK revocation until this issued review is consumed/discarded.
      // Account A -> B -> A cannot resurrect a foreground receipt.
      const receipt: ImportReceipt = { ...captured, epoch, snapshot, revoked: false, dispose: () => {} }
      const subscription = supabaseCloud().auth.onAuthStateChange((_event, account) => {
        if (account?.user.id !== owner) receipt.revoked = true
      }).data.subscription
      const cancel = () => discardPreviousMemoriesImport(review!)
      receipt.dispose = () => { subscription.unsubscribe(); signal?.removeEventListener('abort', cancel) }
      issuedImportReviews.set(review, receipt)
      activeImportReview = review
      signal?.addEventListener('abort', cancel, { once: true })
      if (signal?.aborted) { cancel(); throw new MemorySyncError('cancelled', 'Memory import cancelled.') }
      return review
    }, signal)
    guard(captured)
    if (epoch !== reviewEpoch || issuedImportReviews.get(result)?.revoked !== false) throw new MemorySyncError('conflict', 'Memories changed. Review the previous cloud copy again.')
    return result
  } catch (error) {
    if (review) discardPreviousMemoriesImport(review)
    throw error
  }
}

/** Import only an explicitly confirmed, SDK-issued, exact ordinary server copy.
 * The original copy stays untouched. This path never tries scoped import and
 * cannot turn a scoped denial into an ordinary/local-file fallback. */
// Older one-tap callers have no issued review; retain their signature only
// to fail explicitly without reopening their former implicit import route.
export function importPreviousMemories(owner: string, signal?: AbortSignal): Promise<PreviousMemoriesImport>
export function importPreviousMemories(review: LegacyMemoryImportReview, confirmed: boolean, signal?: AbortSignal): Promise<PreviousMemoriesImport>
export async function importPreviousMemories(review: LegacyMemoryImportReview | string, confirmed?: boolean | AbortSignal, signal?: AbortSignal): Promise<PreviousMemoriesImport> {
  if (typeof review === 'string' || confirmed !== true) throw new MemorySyncError('invalid', 'Confirm the reviewed legacy import before continuing.')
  const receipt = issuedImportReviews.get(review)
  const current = (entries = receipt?.entries) => {
    if (signal?.aborted) throw new MemorySyncError('cancelled', 'Memory import cancelled.')
    if (!receipt || receipt.revoked || review.owner !== receipt.owner || review.collectionRevision !== receipt.collectionRevision ||
      review.entries !== receipt.entries || JSON.stringify(review.previous) !== receipt.snapshot ||
      reviewEpoch !== receipt.epoch + (entries !== receipt.entries ? 1 : 0)) {
      throw new MemorySyncError('conflict', 'Memories changed. Review the previous cloud copy again.')
    }
    guard({ owner: receipt.owner, collectionRevision: receipt.collectionRevision, entries: entries! })
    if (!cloudContentConsented()) throw new MemorySyncError('consent', 'Memory import consent changed.')
  }
  try {
    current()
    await withLegacyCloudCopySession(receipt!.owner, async session => {
      session.assertCurrent(); current()
      const previous = await session.pullLegacy()
      session.assertCurrent(); current()
      if (JSON.stringify(previous) !== receipt!.snapshot) throw new MemorySyncError('conflict', 'Memories changed. Review the previous cloud copy again.')
    }, signal)
    current()
    const previous = JSON.parse(receipt!.snapshot) as unknown[]
    if (previous.length === 0) return { found: 0, result: null }
    const result = useMemoryStore.getState().importOrdinaryUntrustedJSON(JSON.stringify({ entries: previous }), receipt!.owner, current)
    return { found: previous.length, result }
  } finally { discardPreviousMemoriesImport(review) }
}
