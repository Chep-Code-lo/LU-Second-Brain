/** Explicit ordinary legacy-copy import, through the real bounded SDK protocol. */
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { useMemoryStore, __setMemoryEmbedFn } from '../../stores/memoryStore'
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { rendererMemoryClass } from '../memory-ingestion'
import { installCloudContentGate } from '../cloud-content-gate'
import type { MemoryFile } from '../../types/agent-mode'

const fixture = vi.hoisted(() => ({
  pullLegacy: vi.fn(), write: vi.fn(), finalizeLegacy: vi.fn(), getSession: vi.fn(), getUser: vi.fn(),
  from: vi.fn(), select: vi.fn(), eq: vi.fn(), fetch: vi.fn(), embed: vi.fn(), loadVectors: vi.fn(),
  listeners: new Set<(event: string, session: { user: { id: string } } | null) => void>(), responseOwner: 'A',
}))
vi.mock('../../api/cloud/supabase', () => ({ supabaseCloud: () => ({
  auth: { getSession: fixture.getSession, getUser: fixture.getUser,
    onAuthStateChange: (callback: (event: string, session: { user: { id: string } } | null) => void) => {
      fixture.listeners.add(callback)
      return { data: { subscription: { unsubscribe: () => fixture.listeners.delete(callback) } } }
    } },
  from: fixture.from,
}) }))
vi.mock('../memoryEmbedDB', () => ({ loadVectors: fixture.loadVectors, saveVector: vi.fn(), deleteVector: vi.fn(), clearAll: vi.fn() }))
const { importPreviousMemories, reviewPreviousMemoriesForImport, discardPreviousMemoriesImport } = await import('../memory-legacy')
const { withMemorySyncSession } = await import('../../api/cloud/memory-sync')
const reviews: Awaited<ReturnType<typeof reviewPreviousMemoriesForImport>>[] = []
const review = async (signal?: AbortSignal) => { const item = await reviewPreviousMemoriesForImport('A', signal); reviews.push(item); return item }
const importReviewed = async () => importPreviousMemories(await review(), true)
const old = (id: string, content: string): MemoryFile => ({ id, type: 'user', title: `Old ${id}`, description: '', content, tags: [], source: 'manual', createdAt: 1, updatedAt: 1 })
const signIn = (id = 'A') => useCloudAuthStore.getState().setSignedIn({ id }, { licenseActive: false, tier: null, access: true, quota: null })
const sdkAccount = (id: string) => fixture.listeners.forEach(callback => callback('SIGNED_IN', { user: { id } }))

beforeEach(() => {
  vi.clearAllMocks()
  fixture.listeners.clear()
  __setMemoryEmbedFn(fixture.embed.mockResolvedValue([]))
  fixture.loadVectors.mockResolvedValue(new Map())
  useCloudAuthStore.getState().setSignedOut()
  useMemoryStore.setState({ entries: [], localEntries: [], accountCollections: {}, memorySyncBaselines: {}, memorySyncPending: {}, forgotten: [], activeMemoryOwner: null })
  signIn()
  useMemoryStore.getState().selectMemoryCollection('A')
  fixture.getSession.mockResolvedValue({ data: { session: { access_token: 'synthetic-a', user: { id: 'A' } } } })
  fixture.getUser.mockResolvedValue({ data: { user: { id: 'A' } }, error: null })
  fixture.responseOwner = 'A'
  fixture.pullLegacy.mockReset().mockResolvedValue([])
  fixture.eq.mockImplementation(() => ({ abortSignal: () => ({ maybeSingle: async () => ({ data: { user_id: fixture.responseOwner, memories: await fixture.pullLegacy() }, error: null }) }) }))
  fixture.select.mockImplementation(() => ({ eq: fixture.eq }))
  fixture.from.mockImplementation(() => ({ select: fixture.select }))
  vi.stubGlobal('fetch', fixture.fetch)
})
afterEach(() => {
  reviews.splice(0).forEach(discardPreviousMemoriesImport)
  vi.unstubAllGlobals(); vi.restoreAllMocks(); __setMemoryEmbedFn()
})

it('no previous copy: says zero and changes nothing', async () => {
  expect(await importReviewed()).toEqual({ found: 0, result: null })
  expect(useMemoryStore.getState().entries).toEqual([])
})

it('brings the previous memories into the collection and says what the import did', async () => {
  const original = [old('a', 'Likes tea'), old('b', 'Lives in Porto')]
  const unchanged = JSON.stringify(original)
  fixture.pullLegacy.mockResolvedValue(original)
  const batches: MemoryFile[][] = []
  const stop = useMemoryStore.subscribe((state, before) => { if (state.entries !== before.entries) batches.push(state.entries) })
  const first = await importReviewed()
  stop()
  expect(first.found).toBe(2)
  expect(first.result).toMatchObject({ added: 2 })
  expect(useMemoryStore.getState().entries.map(entry => entry.content).sort()).toEqual(['Likes tea', 'Lives in Porto'])
  expect(batches).toHaveLength(1)
  const second = await importReviewed()
  expect(second.result).toMatchObject({ added: 0, alreadyPresent: 2 })
  expect(useMemoryStore.getState().entries).toHaveLength(2)
  expect(fixture.from).toHaveBeenCalledWith('client_sync')
  expect(fixture.select).toHaveBeenCalledWith('user_id, memories')
  expect(fixture.eq).toHaveBeenCalledWith('user_id', 'A')
  expect(fixture.getUser).toHaveBeenCalledWith('synthetic-a')
  expect(fixture.fetch).not.toHaveBeenCalled()
  expect(fixture.write).not.toHaveBeenCalled()
  expect(fixture.finalizeLegacy).not.toHaveBeenCalled()
  expect(JSON.stringify(original)).toBe(unchanged)
})

it('an unscoped legacy response never grants import or finalization', async () => {
  fixture.pullLegacy.mockResolvedValue([old('a', 'Likes tea'), old('b', 'Lives in Porto')])
  const item = await review()
  await expect(importPreviousMemories(item, false)).rejects.toMatchObject({ kind: 'invalid' })
  expect(useMemoryStore.getState().entries).toEqual([])
  expect(fixture.write).not.toHaveBeenCalled()
  expect(fixture.finalizeLegacy).not.toHaveBeenCalled()
  expect(fixture.fetch).not.toHaveBeenCalled()
})

it('refuses when the collection changed while the copy was fetched', async () => {
  fixture.pullLegacy.mockImplementation(async () => { useMemoryStore.getState().selectMemoryCollection(null); return [old('a', 'Likes tea')] })
  await expect(review()).rejects.toMatchObject({ kind: 'account' })
  expect(useMemoryStore.getState().entries).toEqual([])
  useMemoryStore.getState().selectMemoryCollection('A')
  expect(useMemoryStore.getState().entries).toEqual([])
})

it('refuses for an account that is not the one signed in', async () => {
  await expect(reviewPreviousMemoriesForImport('B')).rejects.toMatchObject({ kind: 'conflict' })
  expect(fixture.pullLegacy).not.toHaveBeenCalled()
})

it('passes absent scoped authority explicitly rather than requesting the local-file legacy fallback', async () => {
  const json = JSON.stringify({ entries: [old('a', 'Synthetic remote content')] })
  const read = vi.spyOn(useMemoryStore.getState(), 'importFromJSON')
  const result = useMemoryStore.getState().importFromJSON(json, undefined)
  expect(result).toMatchObject({ added: 0, updated: 0 })
  expect(read).toHaveBeenCalledTimes(1)
  expect(read.mock.calls[0]).toHaveLength(2)
  expect(read.mock.calls[0][1]).toBeUndefined()
  expect(useMemoryStore.getState().entries).toEqual([])
})

it('remote owner and project fields cannot manufacture local scoped import authority', async () => {
  fixture.pullLegacy.mockResolvedValue([{ ...old('a', 'Synthetic remote content'), owner: 'account/A', scope: 'project-A' }])
  await expect(review()).rejects.toMatchObject({ kind: 'invalid' })
  expect(useMemoryStore.getState().entries).toEqual([])
  expect(fixture.write).not.toHaveBeenCalled()
  expect(fixture.finalizeLegacy).not.toHaveBeenCalled()
})

it('cancellation after the remote read is terminal before import, even if a transport omits its own cancellation check', async () => {
  const cancel = new AbortController()
  const item = await review()
  fixture.pullLegacy.mockImplementation(async () => { cancel.abort(); return [] })
  const read = vi.spyOn(useMemoryStore.getState(), 'importOrdinaryUntrustedJSON')
  await expect(importPreviousMemories(item, true, cancel.signal)).rejects.toMatchObject({ kind: 'cancelled' })
  expect(read).not.toHaveBeenCalled()
  expect(useMemoryStore.getState().entries).toEqual([])
})

it('remote failure does not retry through local import or finalization', async () => {
  const item = await review()
  fixture.pullLegacy.mockRejectedValue(new Error('Synthetic remote failure'))
  const read = vi.spyOn(useMemoryStore.getState(), 'importFromJSON')
  const ordinary = vi.spyOn(useMemoryStore.getState(), 'importOrdinaryUntrustedJSON')
  await expect(importPreviousMemories(item, true)).rejects.toThrow()
  expect(read).not.toHaveBeenCalled()
  expect(ordinary).not.toHaveBeenCalled()
  expect(fixture.finalizeLegacy).not.toHaveBeenCalled()
})

it('a deliberately selected local legacy file still uses the local-only import API', () => {
  const result = useMemoryStore.getState().importFromJSON(JSON.stringify({ entries: [old('local', 'Synthetic selected file content')] }))
  expect(result.added).toBe(1)
  expect(useMemoryStore.getState().entries.map(e => e.content)).toEqual(['Synthetic selected file content'])
  expect(fixture.pullLegacy).not.toHaveBeenCalled()
  expect(fixture.write).not.toHaveBeenCalled()
})

it('retains reported source evidence without auto-trust, prompt use, embedding or upload', async () => {
  fixture.pullLegacy.mockResolvedValue([{ ...old('a', 'Historical unknown preference'), source: 'old-chat-id', sourceKind: 'chat', rendererOrigin: 'legacy-write', confirmedAt: 1 }])
  await importReviewed()
  const entry = useMemoryStore.getState().entries[0]
  expect(entry).toMatchObject({ source: 'old-chat-id', sourceKind: 'chat', rendererOrigin: 'untrusted-import' })
  expect(entry.managedLocal).toBeUndefined()
  expect(entry.confirmedAt).toBeUndefined()
  expect(rendererMemoryClass(entry)).toBe('unknown')
  expect(useMemoryStore.getState().getMemoriesForPrompt('Historical unknown preference', 32000)).toBe('')
  expect(await useMemoryStore.getState().ensureMemoryEmbeddings()).toBe(0)
  expect(fixture.loadVectors).not.toHaveBeenCalled()
  expect(fixture.embed).not.toHaveBeenCalled()
  expect(fixture.fetch).not.toHaveBeenCalled()
})

it.each([
  { scope: 'project-A' }, { scope: '' }, { owner: 'A' }, { owner: 'B' }, { managedLocal: true },
  { rendererOrigin: 'managed-write' }, { rendererOrigin: 'scoped-import' }, { rendererOrigin: 'native-protected' },
  { provenance: { repository: 'second-brain' } }, { partitionId: 'protected' }, { content: 'password=SYNTHETIC_CANARY' },
  { content: undefined, text: 'password=SYNTHETIC_ALIAS_CANARY' }, { sourceKind: { repository: 'second-brain' } },
])('rejects an entire mixed batch with a foreign or protected shape: %j', async shape => {
  fixture.pullLegacy.mockResolvedValue([old('ordinary', 'Keep original'), { ...old('a', 'Protected shape'), ...shape }])
  await expect(review()).rejects.toMatchObject({ kind: 'invalid' })
  expect(useMemoryStore.getState().entries).toEqual([])
  expect(fixture.fetch).not.toHaveBeenCalled()
})

it.each(['legacy', 'managed', 'scoped', 'confirmed'] as const)('never downgrades an existing %s record on ID collision', async kind => {
  const existing: MemoryFile = { ...old('a', 'Existing admitted fact'), rendererOrigin: kind === 'managed' ? 'managed-write' : 'legacy-write',
    ...(kind === 'managed' ? { managedLocal: true } : {}), ...(kind === 'scoped' ? { scope: 'private-project' } : {}), ...(kind === 'confirmed' ? { confirmedAt: 123 } : {}) }
  useMemoryStore.setState({ entries: [existing] })
  fixture.pullLegacy.mockResolvedValue([old('a', 'Forged replacement')])
  expect((await importReviewed()).result).toMatchObject({ added: 0, updated: 0 })
  expect(useMemoryStore.getState().entries).toEqual([existing])
  expect(useMemoryStore.getState().entries[0]).toBe(existing)
  expect(fixture.embed).not.toHaveBeenCalled()
})

it.each(['account', 'collection', 'entries', 'sdk', 'offline'] as const)('an A-B-A %s transition invalidates the issued review', async kind => {
  fixture.pullLegacy.mockResolvedValue([old('a', 'Historical fact')])
  const item = await review()
  const state = useMemoryStore.getState()
  if (kind === 'account') { signIn('B'); signIn(); useMemoryStore.getState().selectMemoryCollection('A') }
  if (kind === 'collection') { useMemoryStore.setState({ activeMemoryOwner: 'B' }); useMemoryStore.setState({ activeMemoryOwner: 'A' }) }
  if (kind === 'entries') { useMemoryStore.setState({ entries: [] }); useMemoryStore.setState({ entries: state.entries }) }
  if (kind === 'sdk') { sdkAccount('B'); sdkAccount('A') }
  if (kind === 'offline') { useCloudAuthStore.getState().setOfflineSessionKept({ id: 'A' }); signIn() }
  await expect(importPreviousMemories(item, true)).rejects.toMatchObject({ kind: 'conflict' })
  expect(useMemoryStore.getState().entries).toEqual([])
})

it.each(['sdk', 'account', 'cancel'] as const)('revokes during the exact re-read before committing: %s', async kind => {
  const copy = [old('a', 'Historical fact')]
  fixture.pullLegacy.mockResolvedValue(copy)
  const item = await review(), cancel = new AbortController()
  fixture.pullLegacy.mockImplementation(async () => {
    if (kind === 'sdk') { sdkAccount('B'); sdkAccount('A') }
    if (kind === 'account') { signIn('B'); signIn(); useMemoryStore.getState().selectMemoryCollection('A') }
    if (kind === 'cancel') cancel.abort()
    return copy
  })
  await expect(importPreviousMemories(item, true, cancel.signal)).rejects.toThrow()
  expect(useMemoryStore.getState().entries).toEqual([])
})

it('requires SDK-verified current account ownership and exact server row ownership', async () => {
  fixture.getUser.mockResolvedValueOnce({ data: { user: { id: 'B' } }, error: null })
  await expect(review()).rejects.toMatchObject({ kind: 'account' })
  expect(fixture.pullLegacy).not.toHaveBeenCalled()
  fixture.responseOwner = 'B'
  await expect(review()).rejects.toMatchObject({ kind: 'invalid' })
  expect(useMemoryStore.getState().entries).toEqual([])
})

it('rejects forged, mutated, stale and reused receipts and changed server snapshots', async () => {
  fixture.pullLegacy.mockResolvedValue([old('a', 'Historical fact')])
  const item = await review()
  await expect(importPreviousMemories({ ...item }, true)).rejects.toMatchObject({ kind: 'conflict' })
  ;(item.previous[0] as MemoryFile).content = 'Caller mutation'
  await expect(importPreviousMemories(item, true)).rejects.toMatchObject({ kind: 'conflict' })
  const fresh = await review()
  fixture.pullLegacy.mockResolvedValue([old('a', 'Server changed')])
  await expect(importPreviousMemories(fresh, true)).rejects.toMatchObject({ kind: 'conflict' })
  expect(useMemoryStore.getState().entries).toEqual([])
  const final = await review()
  expect((await importPreviousMemories(final, true)).result?.added).toBe(1)
  await expect(importPreviousMemories(final, true)).rejects.toMatchObject({ kind: 'conflict' })
})

it('cancellation and consent revocation discard pending authority without writing', async () => {
  const cancel = new AbortController()
  const item = await review(cancel.signal)
  cancel.abort()
  await expect(importPreviousMemories(item, true)).rejects.toMatchObject({ kind: 'conflict' })
  const fresh = await review()
  const off = installCloudContentGate({ has: () => false, ensure: async () => false })
  try { await expect(importPreviousMemories(fresh, true)).rejects.toMatchObject({ kind: 'consent' }) } finally { off() }
  expect(useMemoryStore.getState().entries).toEqual([])
})

it('a generic scoped cloud denial never invokes the ordinary importer', async () => {
  const read = vi.spyOn(useMemoryStore.getState(), 'importOrdinaryUntrustedJSON')
  const scoped = vi.fn()
  await expect(withMemorySyncSession('A', scoped)).rejects.toMatchObject({ kind: 'consent' })
  expect(scoped).not.toHaveBeenCalled()
  expect(read).not.toHaveBeenCalled()
  expect(fixture.pullLegacy).not.toHaveBeenCalled()
})

it('checks cancellation again before returning a result after the single committed batch', async () => {
  fixture.pullLegacy.mockResolvedValue([old('a', 'Historical fact')])
  const item = await review(), cancel = new AbortController()
  const stop = useMemoryStore.subscribe((state, before) => { if (state.entries !== before.entries) cancel.abort() })
  try { await expect(importPreviousMemories(item, true, cancel.signal)).rejects.toMatchObject({ kind: 'cancelled' }) } finally { stop() }
  expect(useMemoryStore.getState().entries).toHaveLength(1)
  expect(fixture.fetch).not.toHaveBeenCalled()
})

it('updates only an existing untrusted record without scheduling any embedding', async () => {
  const existing: MemoryFile = { ...old('a', 'Old untrusted wording'), rendererOrigin: 'untrusted-import', source: 'historical-chat' }
  useMemoryStore.setState({ entries: [existing] })
  fixture.pullLegacy.mockResolvedValue([{ ...old('a', 'Revised untrusted wording'), source: 'reported-old-chat', sourceKind: 'voice', confirmedAt: 999 }])
  expect((await importReviewed()).result).toMatchObject({ added: 0, updated: 1 })
  expect(useMemoryStore.getState().entries[0]).toMatchObject({ id: 'a', content: 'Revised untrusted wording', source: 'reported-old-chat', sourceKind: 'voice', rendererOrigin: 'untrusted-import' })
  expect(useMemoryStore.getState().entries[0].managedLocal).toBeUndefined()
  expect(useMemoryStore.getState().entries[0].confirmedAt).toBeUndefined()
  expect(fixture.loadVectors).not.toHaveBeenCalled()
  expect(fixture.embed).not.toHaveBeenCalled()
  expect(fixture.fetch).not.toHaveBeenCalled()
})

it.each(['sdk', 'account'] as const)('checks %s revocation before returning from a committed batch', async kind => {
  fixture.pullLegacy.mockResolvedValue([old('a', 'Historical fact')])
  const item = await review()
  let transitioned = false
  const stop = useMemoryStore.subscribe((state, before) => {
    if (!transitioned && state.entries !== before.entries && state.entries.length > 0) {
      transitioned = true
      if (kind === 'sdk') { sdkAccount('B'); sdkAccount('A') }
      if (kind === 'account') { signIn('B'); signIn(); useMemoryStore.getState().selectMemoryCollection('A') }
    }
  })
  try { await expect(importPreviousMemories(item, true)).rejects.toMatchObject({ kind: 'conflict' }) } finally { stop() }
  expect(fixture.fetch).not.toHaveBeenCalled()
  expect(fixture.embed).not.toHaveBeenCalled()
})

it('an older one-tap owner-only call is an explicit terminal denial without a reviewed confirmation', async () => {
  await expect(importPreviousMemories('A')).rejects.toMatchObject({ kind: 'invalid' })
  expect(fixture.getSession).not.toHaveBeenCalled()
  expect(fixture.pullLegacy).not.toHaveBeenCalled()
  expect(useMemoryStore.getState().entries).toEqual([])
})
