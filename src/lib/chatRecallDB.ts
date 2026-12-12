/**
 * IndexedDB for the recall vectors of long chats (B33, 3.0.9). Modeled on
 * memoryEmbedDB.ts: the vectors are far too big for localStorage, and they
 * never leave this machine.
 *
 *   DB "locally-uncensored-chat-recall" (v1), store "vectors"
 *   key `<conversation id>\u0000<message id>`, value RecallVectorRecord
 *
 * The conversation id leads the key so a deleted chat takes its vectors with
 * it in one key range (dropConversationSideState). Every function is a no-op
 * without IndexedDB (node vitest), so the chat path never throws from here.
 */

export interface RecallVectorRecord {
  model: string
  dim: number
  vector: number[]
  /** recallHash of the embedded text: re-embed only when it changed. */
  contentHash: string
}

const DB_NAME = 'locally-uncensored-chat-recall'
const DB_VERSION = 1
const STORE = 'vectors'
const SEP = '\u0000'

let dbPromise: Promise<IDBDatabase> | null = null

function hasIDB(): boolean {
  return typeof indexedDB !== 'undefined' && indexedDB !== null
}

function openDB(): Promise<IDBDatabase> {
  if (dbPromise) return dbPromise
  dbPromise = new Promise((resolve, reject) => {
    const request = indexedDB.open(DB_NAME, DB_VERSION)
    request.onupgradeneeded = () => {
      const db = request.result
      if (!db.objectStoreNames.contains(STORE)) db.createObjectStore(STORE)
    }
    request.onsuccess = () => resolve(request.result)
    request.onerror = () => {
      dbPromise = null
      reject(request.error)
    }
  })
  return dbPromise
}

function req<T>(r: IDBRequest<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    r.onsuccess = () => resolve(r.result)
    r.onerror = () => reject(r.error)
  })
}

export function recallKey(conversationId: string, messageId: string): string {
  return `${conversationId}${SEP}${messageId}`
}

export interface RecallCacheAccess {
  namespace: string
  current: () => boolean
  signal: AbortSignal
}
const allowed = (access?: RecallCacheAccess) => !access || (!access.signal.aborted && access.current())
const cacheKey = (room: string, id: string, access?: RecallCacheAccess) =>
  recallKey(room, access ? `${access.namespace}${SEP}${id}` : id)

/** Await transaction completion, not just the last request being queued. A
 * source/owner/Stop revocation aborts before commit, including a pending put. */
function completed(tx: IDBTransaction, access?: RecallCacheAccess): Promise<void> {
  return new Promise((resolve, reject) => {
    const abort = () => { try { tx.abort() } catch { /* already complete */ } }
    const cleanup = () => access?.signal.removeEventListener('abort', abort)
    tx.oncomplete = () => { cleanup(); if (allowed(access)) resolve(); else reject(new Error('Recall cache authority expired.')) }
    tx.onabort = () => { cleanup(); reject(tx.error ?? new Error('Recall cache transaction aborted.')) }
    tx.onerror = () => { /* onabort supplies the completed failure */ }
    access?.signal.addEventListener('abort', abort, { once: true })
    if (!allowed(access)) abort()
  })
}

/** Stored vectors in this exact owner/scope namespace; unowned entries never
 * become a source receipt. All reads finish before returning the map. */
export async function loadRecallVectors(conversationId: string, messageIds: string[], access?: RecallCacheAccess): Promise<Map<string, RecallVectorRecord>> {
  const out = new Map<string, RecallVectorRecord>()
  if (!allowed(access) || !hasIDB() || messageIds.length === 0) return out
  const db = await openDB()
  if (!allowed(access)) return out
  const tx = db.transaction(STORE, 'readonly'), done = completed(tx, access)
  const store = tx.objectStore(STORE)
  try {
    const reads = messageIds.map(id => req(store.get(cacheKey(conversationId, id, access))).then(value => {
      const rec = value as RecallVectorRecord | undefined
      if (allowed(access) && rec && Array.isArray(rec.vector)) out.set(id, rec)
    }))
    await Promise.all([...reads, done])
    return allowed(access) ? out : new Map()
  } catch (error) {
    try { tx.abort() } catch { /* already closed */ }
    await done.catch(() => {})
    throw error
  }
}

export async function saveRecallVectors(conversationId: string, records: Array<[string, RecallVectorRecord]>, access?: RecallCacheAccess): Promise<void> {
  if (!allowed(access) || !hasIDB() || records.length === 0) return
  const db = await openDB()
  if (!allowed(access)) return
  const tx = db.transaction(STORE, 'readwrite'), done = completed(tx, access)
  const store = tx.objectStore(STORE)
  try {
    for (const [id, rec] of records) {
      if (!allowed(access)) { tx.abort(); break }
      const request = store.put(rec, cacheKey(conversationId, id, access))
      request.onsuccess = () => { if (!allowed(access)) { try { tx.abort() } catch { /* completed */ } } }
    }
    await done
  } catch (error) {
    try { tx.abort() } catch { /* already closed */ }
    await done.catch(() => {})
    throw error
  }
}

/** Forget every namespace of a chat, and finish deletion before resolving. */
export async function deleteRecallConversation(conversationId: string): Promise<void> {
  if (!hasIDB()) return
  const db = await openDB()
  const tx = db.transaction(STORE, 'readwrite'), done = completed(tx)
  tx.objectStore(STORE).delete(IDBKeyRange.bound(`${conversationId}${SEP}`, `${conversationId}\u0001`, false, true))
  await done
}
