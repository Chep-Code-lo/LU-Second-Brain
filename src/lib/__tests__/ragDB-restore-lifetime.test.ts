import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import type { TextChunk } from '../../types/rag'
beforeEach(() => vi.resetModules())
afterEach(() => vi.unstubAllGlobals())
function database(afterPut?: () => void, autoCommit = true) {
  const writes = new Map<string, TextChunk[]>()
  let aborted = false
  const transaction = {
    oncomplete: undefined as undefined | (() => void), onabort: undefined as undefined | (() => void), onerror: undefined as undefined | (() => void),
    abort: vi.fn(() => { aborted = true; writes.clear(); queueMicrotask(() => transaction.onabort?.()) }), objectStore: () => store,
  }
  const store = {
    transaction,
    put: vi.fn((value: TextChunk[], id: string) => {
      const request = { onsuccess: undefined as undefined | (() => void), result: id }
      writes.set(id, value)
      queueMicrotask(() => { afterPut?.(); request.onsuccess?.(); if (autoCommit) setTimeout(() => { if (!aborted) transaction.oncomplete?.() }, 0) })
      return request
    }),
  }
  vi.stubGlobal('indexedDB', { open: () => {
    const request = { onsuccess: undefined as undefined | (() => void), result: {
      objectStoreNames: { contains: () => true }, transaction: () => transaction,
    } }
    queueMicrotask(() => request.onsuccess?.())
    return request
  } })
  return { store, writes, transaction }
}
const chunk = (documentId: string): TextChunk => ({ id: documentId + '-chunk', documentId, content: 'Synthetic document', embedding: [1], index: 0 })
const snapshot = { one: [chunk('one')], two: [chunk('two')] }
it('aborts without writing when source authority changed while opening IndexedDB', async () => {
  const db = database()
  const { importAllChunks } = await import('../ragDB')
  await expect(importAllChunks(snapshot, () => false)).rejects.toThrow('source changed')
  expect(db.transaction.abort).toHaveBeenCalledOnce()
  expect(db.store.put).not.toHaveBeenCalled()
})
it('aborts the same transaction and stops further writes when source authority changes during a put', async () => {
  let current = true
  const db = database(() => { current = false })
  const { importAllChunks } = await import('../ragDB')
  await expect(importAllChunks(snapshot, () => current)).rejects.toThrow('source changed')
  expect(db.transaction.abort).toHaveBeenCalledOnce()
  expect(db.store.put).toHaveBeenCalledTimes(1)
  expect(db.writes.size).toBe(0)
})
it('preserves ordinary successful import and the existing no-options caller', async () => {
  const db = database()
  const { importAllChunks } = await import('../ragDB')
  await expect(importAllChunks(snapshot)).resolves.toBe(2)
  expect(db.transaction.abort).not.toHaveBeenCalled()
  expect(db.writes.size).toBe(2)
})

it('resolves only after transaction completion, after the final put already succeeded', async () => {
  const db = database(undefined, false)
  const { importAllChunks } = await import('../ragDB')
  let finished = false
  const work = importAllChunks(snapshot).then(value => { finished = true; return value })
  await vi.waitFor(() => expect(db.store.put).toHaveBeenCalledTimes(2))
  expect(finished).toBe(false)
  db.transaction.oncomplete?.()
  await expect(work).resolves.toBe(2)
})

it('rejects a late transaction abort after successful put requests', async () => {
  const db = database(undefined, false)
  const { importAllChunks } = await import('../ragDB')
  const work = importAllChunks(snapshot)
  const rejected = expect(work).rejects.toThrow('transaction aborted')
  await vi.waitFor(() => expect(db.store.put).toHaveBeenCalledTimes(2))
  db.transaction.abort()
  await rejected
  expect(db.writes.size).toBe(0)
})

it('watches real caller invalidation until commit and aborts successful pending writes', async () => {
  const db = database(undefined, false)
  const { importAllChunks } = await import('../ragDB')
  let current = true
  let changed!: () => void
  const unwatch = vi.fn()
  const work = importAllChunks(snapshot, () => current, callback => { changed = callback; return unwatch })
  const rejected = expect(work).rejects.toThrow('transaction aborted')
  await vi.waitFor(() => expect(db.store.put).toHaveBeenCalledTimes(2))
  current = false
  changed()
  await rejected
  expect(db.transaction.abort).toHaveBeenCalled()
  expect(db.writes.size).toBe(0)
  expect(unwatch).toHaveBeenCalledOnce()
})
