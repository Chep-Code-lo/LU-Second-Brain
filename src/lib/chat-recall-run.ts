/** Optional B33 recall of ordinary text hidden by this conversation's summary.
 * No Second Brain repository/grant is read. Missing provenance skips recall. */
import { generateEmbeddings } from '../api/rag'
import { embeddingLane, laneIsOnThisMachine } from '../api/embed-availability'
import { singleModelSlot } from './capabilities'
import { useChatStore } from '../stores/chatStore'
import { useRAGStore } from '../stores/ragStore'
import { useSettingsStore } from '../stores/settingsStore'
import type { Conversation } from '../types/chat'
import { captureLegacyMemoryAccess } from './legacy-memory-access'
import { hasTranscriptEvidence, onTranscriptOriginChange, transcriptRecallOrigin } from './transcript-lineage'
import { PHASE8B_MANUAL_FIRST } from './phase8b-build'
import { log } from './logger'
import {
  RECALL_EMBED_PER_TURN, formatRecall, pickRecall, recallCandidates, recallHash,
  type RecallMessage,
} from './chat-recall'
import type { StoredCompaction } from './compact-summary'
import { loadRecallVectors, saveRecallVectors, type RecallVectorRecord } from './chatRecallDB'

/** Capture the real ordinary room after compaction, never caller JSON. The
 * existing renderer route capability binds owner/model/provider and excludes
 * private/scoped/remote rooms; the stricter receipt independently binds source. */
export function captureChatRecall(conversationId: string, model: string, outputId: string, signal: AbortSignal) {
  if (PHASE8B_MANUAL_FIRST || signal.aborted || singleModelSlot() || useSettingsStore.getState().settings.chatRecall !== true) return null
  const room = () => useChatStore.getState().conversations.find(c => c.id === conversationId)
  const initialRoom = room()
  const origin = initialRoom && transcriptRecallOrigin(initialRoom)
  if (!initialRoom || !origin || !recallCandidates(initialRoom.messages, initialRoom.compactions).length) return null
  const source = (c: Conversation) => {
    // External evidence is not ordinary typed conversation text. The output
    // bubble is allowed to grow, but must retain its identity and text-only form.
    if (c.messages.some(m => hasTranscriptEvidence(m) || m.fromPhone || m.groupPersonaId)) return null
    return JSON.stringify([c.compactions, c.messages.map(m => m.id === outputId ? { id: m.id, role: m.role } : m)])
  }
  const snapshot = source(initialRoom)
  if (!snapshot) return null
  const route = captureLegacyMemoryAccess(conversationId, model, signal)
  if (!route) return null
  const embeddingModel = useRAGStore.getState().embeddingModel
  const controller = new AbortController()
  const cancel = () => controller.abort()
  signal.addEventListener('abort', cancel, { once: true })
  route.signal.addEventListener('abort', cancel, { once: true })
  let live = true
  const current = () => {
    const now = live && room()
    if (!now || signal.aborted || controller.signal.aborted || !route.current() ||
        useSettingsStore.getState().settings.chatRecall !== true ||
        useRAGStore.getState().embeddingModel !== embeddingModel ||
        transcriptRecallOrigin(now) !== origin || source(now) !== snapshot) { live = false; controller.abort() }
    return live
  }
  const changed = () => { current() }
  const off = [useChatStore.subscribe(changed), useSettingsStore.subscribe(changed), useRAGStore.subscribe(changed), onTranscriptOriginChange(changed)]
  const storageChanged = (event: StorageEvent) => {
    if (event.key === null || event.key === 'lu-transcript-origin-v1/' + conversationId) { live = false; controller.abort() }
  }
  if (typeof window !== 'undefined') window.addEventListener('storage', storageChanged)
  // Copy text and summaries once: a later mutation cannot change the work.
  const messages = initialRoom.messages.map(({ id, role, content }) => ({ id, role, content }))
  const compactions = initialRoom.compactions?.map(c => c ? { ...c } : c)
  return {
    conversationId, messages, compactions, embeddingModel, current, signal: controller.signal,
    cacheNamespace: JSON.stringify([route.context.owner, route.context.project ?? null, route.context.persona ?? null, model]),
    destinationAllowed: (url: string) => current() && route.allow('inject', url),
    close() {
      live = false; controller.abort(); off.forEach(remove => remove()); route.close()
      signal.removeEventListener('abort', cancel); route.signal.removeEventListener('abort', cancel)
      if (typeof window !== 'undefined') window.removeEventListener('storage', storageChanged)
    },
  }
}

export interface RecallTurn {
  conversationId: string
  messages: readonly RecallMessage[]
  compactions: readonly (StoredCompaction | null | undefined)[] | null | undefined
  query: string
  embeddingModel: string
  cacheNamespace: string
  current: () => boolean
  signal: AbortSignal
}

/** The note, or ''. Every await and cache commit is fenced by live authority. */
export async function recallForTurn(turn: RecallTurn): Promise<string> {
  const current = () => !turn.signal.aborted && turn.current()
  if (!current() || singleModelSlot()) return ''
  const query = turn.query.trim()
  if (!query) return ''
  const candidates = recallCandidates(turn.messages, turn.compactions)
  if (!candidates.length) return ''
  try {
    const { lane } = await embeddingLane(turn.embeddingModel)
    if (!current() || !laneIsOnThisMachine(lane)) return ''
    // Old unowned cache entries are never indexing authority. The room still
    // leads the key, so normal deletion removes every owner/scope namespace.
    const cacheAccess = { namespace: turn.cacheNamespace, current, signal: turn.signal }
    const stored = await loadRecallVectors(turn.conversationId, candidates.map(c => c.id), cacheAccess)
    if (!current()) return ''
    const fresh = (id: string, text: string): RecallVectorRecord | null => {
      const rec = stored.get(id)
      return rec && rec.model === turn.embeddingModel && rec.contentHash === recallHash(text) &&
        rec.dim === rec.vector.length && rec.vector.every(Number.isFinite) ? rec : null
    }
    const missing = candidates.filter(c => !fresh(c.id, c.text)).slice(-RECALL_EMBED_PER_TURN)
    if (!current()) return ''
    // 'memory' selects the existing strict bundled-embedding transport. It
    // does not request a managed-memory model destination or a native grant.
    const [queryVec, ...vectors] = await generateEmbeddings([query, ...missing.map(c => c.text)], turn.embeddingModel, {
      purpose: 'memory', current, signal: turn.signal,
    })
    if (!current() || !queryVec?.length) return ''
    const records: Array<[string, RecallVectorRecord]> = []
    missing.forEach((c, i) => {
      const vector = vectors[i]
      if (vector?.length && vector.every(Number.isFinite)) {
        const rec = { model: turn.embeddingModel, dim: vector.length, vector, contentHash: recallHash(c.text) }
        stored.set(c.id, rec); records.push([c.id, rec])
      }
    })
    if (!current()) return ''
    await saveRecallVectors(turn.conversationId, records, cacheAccess)
    if (!current()) return ''
    const picked = pickRecall(queryVec, candidates.map(c => ({ ...c, vector: fresh(c.id, c.text)?.vector ?? null })))
    if (!current()) return ''
    log.info('[recall] turn', { lane, candidates: candidates.length, embedded: missing.length, picked: picked.length })
    return current() ? formatRecall(picked) : ''
  } catch (err) {
    log.warn('[recall] skipped for this turn', { err: String(err) })
    return ''
  }
}
