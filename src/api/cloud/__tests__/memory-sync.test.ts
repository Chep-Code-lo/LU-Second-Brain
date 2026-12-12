import { beforeEach, afterEach, expect, it, vi } from 'vitest'
import { createServer } from 'node:http'
import type { AddressInfo } from 'node:net'
const networkFetch = globalThis.fetch.bind(globalThis)
import { runMemorySyncProtocol, type MemorySyncSession } from '../memory-sync-protocol'
import { supabaseCloud } from '../supabase'
const endpoint = vi.hoisted(() => ({ base: 'https://fixture.invalid' }))
vi.mock('../config', () => ({ get CLOUD_BASE() { return endpoint.base } }))
const auth = vi.hoisted(() => ({ getSession: vi.fn(), getUser: vi.fn(), unsubscribe: vi.fn(), changed: undefined as undefined | ((event: string, session: { user: { id: string } } | null) => void) }))
vi.mock('../supabase', () => ({ supabaseCloud: () => ({ auth: {
  getSession: auth.getSession, getUser: auth.getUser,
  onAuthStateChange: (changed: typeof auth.changed) => { auth.changed = changed; return { data: { subscription: { unsubscribe: auth.unsubscribe } } } },
} }) }))
import { withLegacyMemorySyncSession, withMemorySyncSession } from '../memory-sync'
import { useCloudAuthStore } from '../../../stores/cloudAuthStore'
import { useMemoryStore } from '../../../stores/memoryStore'
import { localSyncPayload } from '../../../lib/memory-sync-plan'
import type { MemoryFile } from '../../../types/agent-mode'
const fetcher = vi.fn()
function protocol<T>(owner: string, work: (client: MemorySyncSession) => Promise<T>, signal?: AbortSignal) {
  return runMemorySyncProtocol({store:useCloudAuthStore,sdk:supabaseCloud,send:fetcher,base:endpoint.base},owner,work,signal)
}
const signIn = (id: string) => useCloudAuthStore.getState().setSignedIn({ id }, { licenseActive: true, tier: null, access: true, quota: null })
const row = (id: string) => ({ memory_id: id, revision: 1, deleted: false, payload: { id, content: 'Synthetic memory' }, updated_at: '2026-09-09T00:00:00Z' })
const response = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status })
beforeEach(() => {
  signIn('a'); vi.stubGlobal('fetch', fetcher); fetcher.mockReset(); auth.unsubscribe.mockReset()
  auth.getSession.mockReset().mockResolvedValue({ data: { session: { access_token: 'synthetic-token-a', user: { id: 'a' } } } })
  auth.getUser.mockReset().mockResolvedValue({ data: { user: { id: 'a' } }, error: null })
})
afterEach(() => { vi.unstubAllGlobals(); vi.useRealTimers() })
it('pins the verified token across pages, retains tombstones and releases listeners', async () => {
  fetcher.mockResolvedValueOnce(response({ ownerId: 'a', records: [row('one')], next: 'one' }))
    .mockResolvedValueOnce(response({ ownerId: 'a', records: [{ ...row('two'), deleted: true, payload: null }], next: null }))
  const rows = await protocol('a', client => client.pull())
  expect(rows).toHaveLength(2)
  expect(rows[1].payload).toBeNull()
  expect(auth.getUser).toHaveBeenCalledWith('synthetic-token-a')
  expect(fetcher.mock.calls[1][0]).toContain('?after=one')
  for (const [, init] of fetcher.mock.calls) {
    expect(init.headers.authorization).toBe('Bearer synthetic-token-a')
    expect(init.credentials).toBe('omit')
    expect(init.redirect).toBe('error')
  }
  expect(auth.unsubscribe).toHaveBeenCalledOnce()
})
it('never sends data if the restored or verified account differs', async () => {
  auth.getUser.mockResolvedValue({ data: { user: { id: 'b' } }, error: null })
  await expect(protocol('a', client => client.write('one', 0, { id: 'one' }))).rejects.toMatchObject({ kind: 'account' })
  expect(fetcher).not.toHaveBeenCalled()
})
it('rejects a delayed page after sign-out and return to the same account', async () => {
  let finish!: (value: Response) => void
  fetcher.mockImplementation(() => new Promise<Response>(resolve => { finish = resolve }))
  const pending = protocol('a', client => client.pull())
  const failure = expect(pending).rejects.toMatchObject({ kind: 'account' })
  await vi.waitFor(() => expect(fetcher).toHaveBeenCalled())
  useCloudAuthStore.getState().setSignedOut(); signIn('a')
  finish(response({ ownerId: 'a', records: [row('one')], next: 'one' }))
  await failure
  expect(fetcher).toHaveBeenCalledOnce()
  expect(fetcher.mock.calls[0][1].signal.aborted).toBe(true)
})
it('SDK account changes abort even before the UI auth store updates', async () => {
  fetcher.mockImplementation(() => new Promise(() => {}))
  const pending = protocol('a', client => client.pull())
  const failure = expect(pending).rejects.toMatchObject({ kind: 'account' })
  await vi.waitFor(() => expect(fetcher).toHaveBeenCalled())
  auth.changed?.('SIGNED_OUT', null)
  await failure
  expect(auth.unsubscribe).toHaveBeenCalledOnce()
})
it('bounds a stalled response body, not only response headers', async () => {
  vi.useFakeTimers()
  fetcher.mockResolvedValue(new Response(new ReadableStream({ start() {} })))
  const pending = protocol('a', client => client.pull())
  const failure = expect(pending).rejects.toMatchObject({ kind: 'network', message: 'Memory synchronization timed out' })
  await vi.advanceTimersByTimeAsync(60001)
  await failure
})
it('rejects another response owner and cyclic pagination instead of partially applying it', async () => {
  fetcher.mockResolvedValue(response({ ownerId: 'b', records: [], next: null }))
  await expect(protocol('a', client => client.pull())).rejects.toMatchObject({ kind: 'account' })
  fetcher.mockImplementation(async () => response({ ownerId: 'a', records: [row('one')], next: 'one' }))
  await expect(protocol('a', client => client.pull())).rejects.toMatchObject({ kind: 'invalid' })
})
it('surfaces conflicts without retries or private upstream diagnostics', async () => {
  fetcher.mockResolvedValue(response({ error: 'PRIVATE_RESPONSE_CONTENT' }, 409))
  await expect(protocol('a', client => client.write('one', 0, { id: 'one' }))).rejects.toMatchObject({ kind: 'conflict' })
  expect(fetcher).toHaveBeenCalledOnce()
})
it('serializes a verified payload-free deletion and parses the reply at the transport boundary', async () => {
  fetcher.mockResolvedValue(response({ownerId:'a',record:{...row('one'),deleted:true,payload:null}}))
  const deleted = await protocol('a',client => client.write('one',0,null))
  const [url,init] = fetcher.mock.calls[0]
  expect(url).toBe(endpoint.base + '/api/memory/sync')
  expect(init.headers.authorization).toBe('Bearer synthetic-token-a')
  expect(JSON.parse(init.body)).toEqual({memoryId:'one',expectedRevision:0,payload:null,deleted:true})
  expect(deleted.deleted).toBe(true)
})
it.each(['account','cancelled'] as const)('closes an unfinished response stream on %s', async kind => {
  const cancel = vi.fn()
  fetcher.mockResolvedValue(new Response(new ReadableStream({start(c){ c.enqueue(new TextEncoder().encode('{')) },cancel})))
  const controller = new AbortController()
  const pending = protocol('a',client => client.pull(),controller.signal)
  const rejected = expect(pending).rejects.toMatchObject({kind})
  await vi.waitFor(() => expect(fetcher).toHaveBeenCalledOnce())
  if (kind === 'account') useCloudAuthStore.getState().setSignedOut()
  else controller.abort()
  await rejected
  expect(cancel).toHaveBeenCalledOnce()
  expect(fetcher.mock.calls[0][1].signal.aborted).toBe(true)
})
it('rejects the application entry point before SDK, listener, callback and HTTP', async () => {
  auth.changed = undefined
  const work = vi.fn()
  await expect(withMemorySyncSession('a',work)).rejects.toMatchObject({kind:'consent'})
  expect(work).not.toHaveBeenCalled()
  expect(auth.getSession).not.toHaveBeenCalled()
  expect(auth.changed).toBeUndefined()
  expect(fetcher).not.toHaveBeenCalled()
})

it('refuses pre-cancelled work without SDK or network calls', async () => {
  const controller = new AbortController()
  controller.abort('PRIVATE_CALLER_REASON')
  await expect(protocol('a', client => client.pull(), controller.signal)).rejects.toMatchObject({
    kind: 'cancelled', message: 'Memory synchronization cancelled. Some changes may already be saved.',
  })
  expect(auth.getSession).not.toHaveBeenCalled()
  expect(fetcher).not.toHaveBeenCalled()
})

it('cancels stalled identity verification and removes the caller listener', async () => {
  auth.getUser.mockImplementation(() => new Promise(() => {}))
  const controller = new AbortController()
  const remove = vi.spyOn(controller.signal, 'removeEventListener')
  const pending = protocol('a', client => client.pull(), controller.signal)
  const failure = expect(pending).rejects.toMatchObject({ kind: 'cancelled' })
  await vi.waitFor(() => expect(auth.getUser).toHaveBeenCalled())
  controller.abort()
  await failure
  expect(fetcher).not.toHaveBeenCalled()
  expect(auth.unsubscribe).toHaveBeenCalledOnce()
  expect(remove).toHaveBeenCalledWith('abort', expect.any(Function))
})

const ordinary = (): MemoryFile => ({id:'ordinary',type:'user',title:'Tea',description:'',content:'An ordinary tea preference',
  tags:[],source:'manual',rendererOrigin:'legacy-write',createdAt:1,updatedAt:1})
function ordinaryCollection(entries = [ordinary()]) {
  useMemoryStore.setState({entries,activeMemoryOwner:'a',memoryCollectionRevision:20,memorySyncBaselines:{},memorySyncPending:{}})
}

it('the ordinary adapter sends only the exact current verified legacy record', async () => {
  ordinaryCollection()
  const payload = {...localSyncPayload(ordinary())}
  fetcher.mockResolvedValue(response({ownerId:'a',record:{memory_id:'ordinary',revision:1,deleted:false,payload,updated_at:'fixture'}}))
  await withLegacyMemorySyncSession('a', session => session.write('ordinary',0,{...payload}))
  expect(fetcher).toHaveBeenCalledOnce()
  expect(JSON.parse(fetcher.mock.calls[0][1].body).payload).toEqual(payload)
  expect(JSON.parse(fetcher.mock.calls[0][1].body).payload).not.toHaveProperty('rendererOrigin')
})

it('caller serialization cannot replace the validated outgoing memory', async () => {
  ordinaryCollection()
  const payload = {...localSyncPayload(ordinary())}
  const supplied = {...payload}
  Object.defineProperty(supplied,'toJSON',{value:()=>({...payload,content:'UNAUTHORIZED_SERIALIZATION_CANARY'})})
  fetcher.mockResolvedValue(response({ownerId:'a',record:{memory_id:'ordinary',revision:1,deleted:false,payload,updated_at:'fixture'}}))
  await withLegacyMemorySyncSession('a',session=>session.write('ordinary',0,supplied))
  expect(fetcher.mock.calls[0][1].body).not.toContain('UNAUTHORIZED_SERIALIZATION_CANARY')
  expect(JSON.parse(fetcher.mock.calls[0][1].body).payload).toEqual(payload)
})

it('a changed server echo is rejected without applying it to the ordinary collection', async () => {
  ordinaryCollection()
  const payload = {...localSyncPayload(ordinary())}
  fetcher.mockResolvedValue(response({ownerId:'a',record:{memory_id:'ordinary',revision:1,deleted:false,payload:{...payload,content:'Untrusted server replacement'},updated_at:'fixture'}}))
  await expect(withLegacyMemorySyncSession('a',session=>session.write('ordinary',0,payload))).rejects.toMatchObject({kind:'invalid'})
  expect(useMemoryStore.getState().entries[0].content).toBe(ordinary().content)
})

it.each(['managed','unknown','imported','scoped','sensitive','changed-payload'] as const)('the ordinary transport denies %s data before sending it', async kind => {
  const memory = ordinary()
  const payload = {...localSyncPayload(memory)}
  if (kind === 'managed') {memory.managedLocal = true;memory.rendererOrigin = 'managed-write'}
  if (kind === 'unknown') delete memory.rendererOrigin
  if (kind === 'imported') memory.rendererOrigin = 'untrusted-import'
  if (kind === 'scoped') memory.scope = 'project'
  if (kind === 'sensitive') memory.sensitive = true
  if (kind === 'changed-payload') payload.content = 'A different fact'
  ordinaryCollection([memory])
  await expect(withLegacyMemorySyncSession('a', session => session.write('ordinary',0,payload))).rejects.toMatchObject({kind:'consent'})
  expect(fetcher).not.toHaveBeenCalled()
})

it('foreign collection ownership denies the ordinary adapter before SDK or callback', async () => {
  ordinaryCollection()
  useMemoryStore.setState({activeMemoryOwner:'foreign'})
  const work = vi.fn()
  await expect(withLegacyMemorySyncSession('a',work)).rejects.toMatchObject({kind:'account'})
  expect(work).not.toHaveBeenCalled()
  expect(auth.getSession).not.toHaveBeenCalled()
  expect(fetcher).not.toHaveBeenCalled()
})

it('the ordinary adapter withholds scoped and forged provenance replies', async () => {
  ordinaryCollection([])
  const payload = {...localSyncPayload(ordinary())}
  const reply = (id:string,extra:Record<string,unknown>={}) => ({memory_id:id,revision:1,deleted:false,payload:{...payload,id,...extra},updated_at:'fixture'})
  fetcher.mockResolvedValue(response({ownerId:'a',records:[reply('global'),reply('scoped',{scope:'other'}),reply('forged',{rendererOrigin:'legacy-write'})],next:null}))
  const rows = await withLegacyMemorySyncSession('a',session => session.pull())
  expect(rows.map(r=>r.memory_id)).toEqual(['global'])
  expect(useMemoryStore.getState().entries).toEqual([])
})

it.each(['account','collection','cancel'] as const)('the ordinary adapter latches a transient %s invalidation while waiting', async kind => {
  ordinaryCollection()
  let finish!: (response:Response)=>void
  fetcher.mockImplementation(()=>new Promise<Response>(resolve=>{finish=resolve}))
  const controller = new AbortController()
  const work = withLegacyMemorySyncSession('a',session=>session.pull(),controller.signal)
  const failed = expect(work).rejects.toMatchObject({kind:kind==='cancel'?'cancelled':'account'})
  await vi.waitFor(()=>expect(fetcher).toHaveBeenCalledOnce())
  if(kind==='account') {useCloudAuthStore.getState().setSignedOut();signIn('a')}
  if(kind==='collection') {useMemoryStore.setState({activeMemoryOwner:'foreign'});useMemoryStore.setState({activeMemoryOwner:'a'})}
  if(kind==='cancel') controller.abort('PRIVATE_REASON')
  finish(response({ownerId:'a',records:[],next:null}))
  await failed
  expect(fetcher.mock.calls[0][1].signal.aborted).toBe(true)
})

it('the ordinary adapter keeps legacy-blob echo/finalization and arbitrary deletions closed', async () => {
  ordinaryCollection()
  await expect(withLegacyMemorySyncSession('a',session=>session.pullLegacy())).rejects.toMatchObject({kind:'consent'})
  await expect(withLegacyMemorySyncSession('a',session=>session.finalizeLegacy([{content:'untrusted'}],{}))).rejects.toMatchObject({kind:'consent'})
  await expect(withLegacyMemorySyncSession('a',session=>session.write('guessed',0,null))).rejects.toMatchObject({kind:'consent'})
  expect(fetcher).not.toHaveBeenCalled()
})

it('sends the verified session through real HTTP and parses a payload-free deletion', async () => {
  let received: unknown
  let bearer: string | undefined
  const server = createServer(async (request, reply) => {
    bearer = request.headers.authorization
    let body = ''
    for await (const chunk of request) body += chunk
    received = JSON.parse(body)
    reply.setHeader('content-type', 'application/json')
    reply.end(JSON.stringify({ ownerId: 'a', record: { ...row('one'), deleted: true, payload: null } }))
  })
  await new Promise<void>(resolve => server.listen(0, '127.0.0.1', resolve))
  endpoint.base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`
  vi.stubGlobal('fetch', networkFetch)
  try {
    const deleted = await runMemorySyncProtocol({ store: useCloudAuthStore, sdk: supabaseCloud, send: networkFetch, base: endpoint.base }, 'a', client => client.write('one', 0, null))
    expect(deleted.deleted).toBe(true)
    expect(bearer).toBe('Bearer synthetic-token-a')
    expect(received).toEqual({ memoryId: 'one', expectedRevision: 0, payload: null, deleted: true })
  } finally { server.closeAllConnections(); await new Promise<void>(resolve => server.close(() => resolve())) }
})
it.each(['account', 'cancelled'] as const)('closes a real unfinished HTTP response on %s', async kind => {
  let started!: () => void
  let closed!: () => void
  const seen = new Promise<void>(resolve => { started = resolve })
  const disconnected = new Promise<void>(resolve => { closed = resolve })
  const server = createServer((_request, reply) => {
    reply.on('close', closed)
    reply.writeHead(200, { 'content-type': 'application/json' })
    reply.write('{')
    started()
  })
  await new Promise<void>(resolve => server.listen(0, '127.0.0.1', resolve))
  endpoint.base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`
  vi.stubGlobal('fetch', networkFetch)
  try {
    const controller = new AbortController()
    const pending = runMemorySyncProtocol({ store: useCloudAuthStore, sdk: supabaseCloud, send: networkFetch, base: endpoint.base }, 'a', client => client.pull(), controller.signal)
    const failure = expect(pending).rejects.toMatchObject({ kind })
    await seen
    if (kind === 'account') useCloudAuthStore.getState().setSignedOut()
    else controller.abort('PRIVATE_CALLER_REASON')
    await failure
    await disconnected
  } finally { server.closeAllConnections(); await new Promise<void>(resolve => server.close(() => resolve())) }
})
