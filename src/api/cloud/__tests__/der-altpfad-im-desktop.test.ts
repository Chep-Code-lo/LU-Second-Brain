/**
 * R5-30, Entscheid vom 12.09.2026: der Desktop bekommt den Altpfad fuer
 * alte Cloud-Erinnerungen, den bis dahin nur das Web hatte.
 *
 * Geprueft wird der Draht, nicht der Quelltext: welche Adresse wirklich
 * angefragt wird, was im Koerper steht und was eine Antwort ausloest, die
 * nicht passt.
 *
 * Run: npx vitest run src/api/cloud/__tests__/der-altpfad-im-desktop.test.ts
 */
import { beforeEach, afterEach, describe, expect, it, vi } from 'vitest'

const endpoint = vi.hoisted(() => ({ base: 'https://fixture.invalid' }))
vi.mock('../config', () => ({ get CLOUD_BASE() { return endpoint.base } }))
const auth = vi.hoisted(() => ({ getSession: vi.fn(), getUser: vi.fn(), unsubscribe: vi.fn() }))
const tabelle = vi.hoisted(() => ({ antwort: { data: null as unknown, error: null as unknown } }))
// Synthetic storage boundary: retain the real persistence queue and guard,
// with exact compare-and-set semantics and no browser/profile access.
const disk = vi.hoisted(() => new Map<string, string>())
vi.mock('../../../lib/idbStorage', async importOriginal => ({
  ...await importOriginal<typeof import('../../../lib/idbStorage')>(),
  idbStorage: { getItem: (key: string) => disk.get(key) ?? null,
    setItem: (key: string, value: string) => { disk.set(key, value) }, removeItem: (key: string) => { disk.delete(key) } },
  compareAndSetIdbItem: async (key: string, expected: string, value: string, current: () => boolean) => {
    if (disk.get(key) !== expected || !current()) return false
    disk.set(key, value); return true
  },
}))
vi.mock('../supabase', () => ({
  supabaseCloud: () => ({
    auth: {
      getSession: auth.getSession,
      getUser: auth.getUser,
      onAuthStateChange: () => ({ data: { subscription: { unsubscribe: auth.unsubscribe } } }),
    },
    from: () => ({
      select: () => ({
        eq: () => ({ abortSignal: () => ({ maybeSingle: () => Promise.resolve(tabelle.antwort) }) }),
      }),
    }),
  }),
}))

import { withLegacyCloudCopySession, withLegacyMemorySyncSession, withMemorySyncSession } from '../memory-sync'
import { useCloudAuthStore } from '../../../stores/cloudAuthStore'
import { useMemoryStore } from '../../../stores/memoryStore'
import { installCloudContentGate } from '../../../lib/cloud-content-gate'
import { reviewPreviousMemories, finalizePreviousMemories } from '../../../lib/memory-legacy'
import type { MemoryFile } from '../../../types/agent-mode'

const fetcher = vi.fn()
const antwort = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status })
const old = (id = 'eins') => ({ id, type: 'user', title: 'Tea', description: '', content: 'Synthetic tea preference', tags: [], source: 'manual', createdAt: 1, updatedAt: 1 })
const current = (id = 'eins', revision = 3) => ({ memory_id: id, revision, deleted: false, payload: old(id), updated_at: 'fixture' })
const signIn = (id = 'a') => useCloudAuthStore.getState().setSignedIn({ id }, { licenseActive: true, tier: null, access: true, quota: null })
const readThenFinalize = (memories: unknown[] = [], revisions: Record<string, number> = {}) => withLegacyCloudCopySession('a', async session => {
  await session.pullLegacy(); await session.pull(); await session.finalizeLegacy(memories, revisions)
})
const finalizationReply = (body: unknown, status = 200) => fetcher.mockImplementation(async (_url, init) => init.method === 'GET'
  ? antwort({ ownerId: 'a', records: [current()], next: null }) : antwort(body, status))

beforeEach(() => {
  signIn()
  useMemoryStore.setState({ entries: [], activeMemoryOwner: 'a', memoryCollectionRevision: 7 })
  vi.stubGlobal('fetch', fetcher)
  fetcher.mockReset()
  auth.unsubscribe.mockReset()
  auth.getSession.mockReset().mockResolvedValue({ data: { session: { access_token: 'synthetic-token-a', user: { id: 'a' } } } })
  auth.getUser.mockReset().mockResolvedValue({ data: { user: { id: 'a' } }, error: null })
  tabelle.antwort = { data: null, error: null }
})
afterEach(() => { vi.unstubAllGlobals(); useCloudAuthStore.getState().setSignedOut(); useMemoryStore.setState({ activeMemoryOwner: null }) })

describe('die alte Kontokopie lesen', () => {
  it('gibt die alte Liste zurueck und schickt dafuer keine Anfrage ins Netz', async () => {
    tabelle.antwort = { data: { user_id: 'a', memories: [{ id: 'eins' }, { id: 'zwei' }] }, error: null }
    const alt = await withLegacyCloudCopySession('a', session => session.pullLegacy())
    expect(alt).toEqual([{ id: 'eins' }, { id: 'zwei' }])
    expect(fetcher, 'der Lesepfad geht ueber die Datenbank, nicht ueber eine Route').not.toHaveBeenCalled()
  })

  it('nimmt keine leere Zeile als Verlust und keine fremde Zeile als eigene', async () => {
    expect(await withLegacyCloudCopySession('a', session => session.pullLegacy())).toEqual([])
    tabelle.antwort = { data: { user_id: 'b', memories: [] }, error: null }
    await expect(withLegacyCloudCopySession('a', session => session.pullLegacy())).rejects.toMatchObject({ kind: 'invalid' })
  })
})

describe('die alte Kontokopie entfernen', () => {
  it('schickt den angesehenen Beleg an die Altroute und nirgendwo sonst hin', async () => {
    tabelle.antwort = { data: { user_id: 'a', memories: [old()] }, error: null }
    finalizationReply({ ownerId: 'a', finalized: true })
    await readThenFinalize([old()], { eins: 3 })
    expect(fetcher).toHaveBeenCalledTimes(2)
    expect(fetcher.mock.calls[0][0]).toBe('https://fixture.invalid/api/memory/sync')
    expect(fetcher.mock.calls[0][1].method).toBe('GET')
    const [url, init] = fetcher.mock.calls[1]
    expect(url).toBe('https://fixture.invalid/api/memory/legacy')
    expect(init.method).toBe('POST')
    expect(init.headers.authorization).toBe('Bearer synthetic-token-a')
    expect(init.credentials).toBe('omit')
    expect(init.redirect).toBe('error')
    expect(JSON.parse(init.body)).toEqual({
      expectedMemories: [old()], expectedRevisions: { eins: 3 }, confirmDiscard: true,
    })
  })

  it('glaubt kein Entfernen, das der Server nicht bestaetigt hat', async () => {
    finalizationReply({ ownerId: 'a' })
    await expect(readThenFinalize())
      .rejects.toMatchObject({ kind: 'invalid' })
  })

  it('sagt bei einer Kollision, dass noch einmal hingesehen werden muss', async () => {
    finalizationReply({ error: 'nope' }, 409)
    await expect(readThenFinalize())
      .rejects.toMatchObject({ kind: 'conflict', message: 'Memories changed. Review the previous cloud copy again.' })
  })

  it('laesst den normalen Weg auf seiner eigenen Route und mit seiner eigenen Meldung', async () => {
    // Negativkontrolle: der neue Pfadparameter darf den Synchronisierungslauf
    // nicht mitnehmen. Gleiche Kollision, andere Route, andere Meldung.
    fetcher.mockResolvedValue(antwort({ error: 'nope' }, 409))
    useMemoryStore.setState({ entries: [{ ...old(), type: 'user', rendererOrigin: 'legacy-write' } as MemoryFile] })
    const payload = await import('../../../lib/memory-sync-plan').then(module => module.localSyncPayload(useMemoryStore.getState().entries[0]))
    await expect(withLegacyMemorySyncSession('a', session => session.write('eins', 0, { ...payload })))
      .rejects.toMatchObject({ kind: 'conflict', message: 'Memory changed or was deleted. Pull before resolving the conflict.' })
    expect(fetcher.mock.calls[0][0]).toBe('https://fixture.invalid/api/memory/sync')
  })
})

describe('foreground maintenance authority', () => {
  it('keeps generic and ordinary blob callbacks closed', async () => {
    const work = vi.fn()
    await expect(withMemorySyncSession('a', work)).rejects.toMatchObject({ kind: 'consent' })
    await expect(withLegacyMemorySyncSession('a', session => session.pullLegacy())).rejects.toMatchObject({ kind: 'consent' })
    expect(work).not.toHaveBeenCalled()
    expect(fetcher).not.toHaveBeenCalled()
  })

  it('requires cloud consent before SDK, callback or HTTP', async () => {
    const off = installCloudContentGate({ has: () => false, ensure: async () => false })
    const work = vi.fn()
    try {
      await expect(withLegacyCloudCopySession('a', work)).rejects.toMatchObject({ kind: 'consent' })
      expect(work).not.toHaveBeenCalled(); expect(auth.getSession).not.toHaveBeenCalled(); expect(fetcher).not.toHaveBeenCalled()
    } finally { off() }
  })

  it('cancels pending consent before SDK, callback or HTTP', async () => {
    const ensure = vi.fn(() => new Promise<boolean>(() => {}))
    const off = installCloudContentGate({ has: () => false, ensure })
    const controller = new AbortController(), work = vi.fn()
    try {
      const pending = withLegacyCloudCopySession('a', work, controller.signal)
      const failed = expect(pending).rejects.toMatchObject({ kind: 'cancelled' })
      await vi.waitFor(() => expect(ensure).toHaveBeenCalledOnce())
      controller.abort(); await failed
      expect(work).not.toHaveBeenCalled(); expect(auth.getSession).not.toHaveBeenCalled(); expect(fetcher).not.toHaveBeenCalled()
    } finally { off() }
  })

  it('rechecks consent after a read and stops before the next request', async () => {
    let allowed = true
    const off = installCloudContentGate({ has: () => allowed, ensure: async () => allowed })
    try {
      await expect(withLegacyCloudCopySession('a', async session => {
        await session.pullLegacy(); allowed = false; await session.pull()
      })).rejects.toMatchObject({ kind: 'consent' })
      expect(fetcher).not.toHaveBeenCalled()
    } finally { off() }
  })

  it.each(['signed-out', 'foreign', 'collection', 'offline', 'verified'] as const)('denies invalid foreground authority: %s', async kind => {
    if (kind === 'signed-out') useCloudAuthStore.getState().setSignedOut()
    if (kind === 'foreign') signIn('b')
    if (kind === 'collection') useMemoryStore.setState({ activeMemoryOwner: 'b' })
    if (kind === 'offline') useCloudAuthStore.getState().setOfflineSessionKept({ id: 'a' })
    if (kind === 'verified') auth.getUser.mockResolvedValue({ data: { user: { id: 'b' } }, error: null })
    const work = vi.fn()
    await expect(withLegacyCloudCopySession('a', work)).rejects.toMatchObject({ kind: 'account' })
    expect(work).not.toHaveBeenCalled(); expect(fetcher).not.toHaveBeenCalled()
    if (kind !== 'verified') expect(auth.getSession).not.toHaveBeenCalled()
  })

  it('does not expose uploads or deletion without same-session reads', async () => {
    await expect(withLegacyCloudCopySession('a', session => session.write('eins', 0, old()))).rejects.toMatchObject({ kind: 'consent' })
    await expect(withLegacyCloudCopySession('a', session => session.finalizeLegacy([], {}))).rejects.toMatchObject({ kind: 'consent' })
    expect(fetcher).not.toHaveBeenCalled()
  })

  it('a scoped denial is terminal even when the caller catches it', async () => {
    useMemoryStore.setState({ entries: [{ ...old(), type: 'user', scope: 'private', rendererOrigin: 'legacy-write' } as MemoryFile] })
    await expect(withLegacyMemorySyncSession('a', async session => {
      try { await session.write('eins', 0, old()) } catch { /* attempt an ordinary fallback */ }
      useMemoryStore.setState({ entries: [{ ...old(), type: 'user', rendererOrigin: 'legacy-write' } as MemoryFile] })
      await session.write('eins', 0, old())
    })).rejects.toMatchObject({ kind: 'consent' })
    expect(fetcher).not.toHaveBeenCalled()
  })

  it.each(['scoped', 'managed', 'unknown-field', 'secret', 'sensitive', 'local-protected', 'changed-snapshot', 'changed-revision'] as const)('never echoes unauthorized data: %s', async kind => {
    const previous: Record<string, unknown> = old()
    if (kind === 'scoped') previous.scope = 'private-project'
    if (kind === 'managed') previous.managedLocal = true
    if (kind === 'unknown-field') previous.unknown = 'UNTRUSTED_FIELD_CANARY'
    if (kind === 'secret') previous.content = 'password=SYNTHETIC_SECRET_CANARY'
    if (kind === 'sensitive') previous.sensitive = true
    if (kind === 'local-protected') useMemoryStore.setState({ entries: [{ ...old(), type: 'user', content: 'LOCAL_PROTECTED_CANARY', scope: 'private', managedLocal: true, rendererOrigin: 'managed-write' } as MemoryFile] })
    tabelle.antwort = { data: { user_id: 'a', memories: [previous] }, error: null }
    finalizationReply({ ownerId: 'a', finalized: true })
    await expect(readThenFinalize(kind === 'changed-snapshot' ? [{ ...previous, content: 'LOCAL_FORGERY_CANARY' }] : [previous], { eins: kind === 'changed-revision' ? 4 : 3 }))
      .rejects.toMatchObject({ kind: 'consent' })
    expect(fetcher.mock.calls.filter(([, init]) => init.method === 'POST')).toHaveLength(0)
    expect(JSON.stringify(fetcher.mock.calls)).not.toContain('CANARY')
  })

  it('uses an issued review once, confirms explicitly and echoes only the server snapshot', async () => {
    tabelle.antwort = { data: { user_id: 'a', memories: [old()] }, error: null }
    finalizationReply({ ownerId: 'a', finalized: true })
    const review = await reviewPreviousMemories('a')
    expect(useMemoryStore.getState().entries).toEqual([])
    await expect(finalizePreviousMemories(review, false)).rejects.toMatchObject({ kind: 'invalid' })
    await expect(finalizePreviousMemories({ ...review }, true)).rejects.toMatchObject({ kind: 'conflict' })
    await finalizePreviousMemories(review, true)
    const posts = fetcher.mock.calls.filter(([, init]) => init.method === 'POST')
    expect(posts).toHaveLength(1)
    expect(JSON.parse(posts[0][1].body)).toEqual({ expectedMemories: [old()], expectedRevisions: { eins: 3 }, confirmDiscard: true })
    await expect(finalizePreviousMemories(review, true)).rejects.toMatchObject({ kind: 'conflict' })
  })

  it.each(['account', 'collection', 'entries', 'snapshot', 'revision', 'current-payload'] as const)('invalidates an issued review on %s changes', async kind => {
    tabelle.antwort = { data: { user_id: 'a', memories: [old()] }, error: null }
    finalizationReply({ ownerId: 'a', finalized: true })
    const review = await reviewPreviousMemories('a')
    if (kind === 'account') { useCloudAuthStore.getState().setSignedOut(); signIn() }
    if (kind === 'collection') { useMemoryStore.setState({ activeMemoryOwner: 'b' }); useMemoryStore.setState({ activeMemoryOwner: 'a' }) }
    if (kind === 'entries') { const entries = useMemoryStore.getState().entries; useMemoryStore.setState({ entries: [] }); useMemoryStore.setState({ entries }) }
    if (kind === 'snapshot') (review.previous[0] as Record<string, unknown>).content = 'FORGED_LOCAL_CANARY'
    if (kind === 'revision') review.current[0].revision++
    if (kind === 'current-payload') review.current[0].payload!.content = 'FORGED_LOCAL_CANARY'
    await expect(finalizePreviousMemories(review, true)).rejects.toMatchObject({ kind: 'conflict' })
    expect(fetcher.mock.calls.filter(([, init]) => init.method === 'POST')).toHaveLength(0)
  })

  it('rejects changed remote revisions before POST', async () => {
    tabelle.antwort = { data: { user_id: 'a', memories: [old()] }, error: null }
    finalizationReply({ ownerId: 'a', finalized: true })
    const review = await reviewPreviousMemories('a')
    fetcher.mockImplementation(async () => antwort({ ownerId: 'a', records: [current('eins', 4)], next: null }))
    await expect(finalizePreviousMemories(review, true)).rejects.toMatchObject({ kind: 'conflict' })
    expect(fetcher.mock.calls.filter(([, init]) => init.method === 'POST')).toHaveLength(0)
  })

  it.each(['account', 'collection', 'abort'] as const)('latches a transient %s revocation during maintenance', async kind => {
    let finish!: (reply: Response) => void
    fetcher.mockImplementation(() => new Promise<Response>(resolve => { finish = resolve }))
    const controller = new AbortController()
    const pending = withLegacyCloudCopySession('a', session => session.pull(), controller.signal)
    const failed = expect(pending).rejects.toMatchObject({ kind: kind === 'abort' ? 'cancelled' : 'account' })
    await vi.waitFor(() => expect(fetcher).toHaveBeenCalledOnce())
    if (kind === 'account') { useCloudAuthStore.getState().setSignedOut(); signIn() }
    if (kind === 'collection') { useMemoryStore.setState({ activeMemoryOwner: 'b' }); useMemoryStore.setState({ activeMemoryOwner: 'a' }) }
    if (kind === 'abort') controller.abort()
    finish(antwort({ ownerId: 'a', records: [], next: null }))
    await failed
    expect(fetcher.mock.calls[0][1].signal.aborted).toBe(true)
  })
})
