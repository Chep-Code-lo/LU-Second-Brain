import { useMemoryBindings } from '../../lib/memory-policy-session'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { MemoryFile } from '../../types/agent-mode'
vi.mock('../../api/backend', () => ({ backendCall: vi.fn(), isTauri: () => true }))
import { backendCall } from '../../api/backend'
import { useMemoryStore, __setMemoryEmbedFn } from '../memoryStore'
import { useCloudAuthStore } from '../cloudAuthStore'
import { useProviderStore } from '../providerStore'
import { useRemoteStore, remoteMemoryChanged, REMOTE_MEMORY_CHANGED } from '../remoteStore'

const call = vi.mocked(backendCall)
const entry: MemoryFile = {
  id: 'proof-memory', type: 'user', title: 'Preference', description: '',
  content: 'Synthetic remembered preference', tags: [], source: 'manual',
  createdAt: Date.now(), updatedAt: Date.now(),
}
const started = { port: 11435, passcode: 'fixture', lanUrl: '', mobileUrl: '', passcodeExpiresAt: 1 }
const retrieve = useMemoryStore.getState().getMemoriesForPromptAsync
const select = useMemoryStore.getState().getMemoriesForPrompt
const initialSettings = useMemoryStore.getState().settings
const initialProviders = useProviderStore.getState().providers
const initialEntries = useProviderStore.getState().openaiEntries
function verifiedLegacy(): MemoryFile {
  const id = useMemoryStore.getState().addMemory({ type: 'user', title: entry.title, description: '', content: entry.content, tags: [], source: 'manual' })
  const saved = useMemoryStore.getState().entries.find(e => e.id === id)!
  expect(saved).toMatchObject({ rendererOrigin: 'legacy-write', content: entry.content })
  expect(saved.managedLocal).toBeUndefined()
  expect(saved.scope).toBeUndefined()
  return saved
}
function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>(done => { resolve = done })
  return { promise, resolve }
}
beforeEach(() => {
  call.mockReset().mockResolvedValue(started)
  useRemoteStore.setState({ enabled: false, loading: false, error: null, qrVisible: false })
  useCloudAuthStore.getState().setSignedOut()
  useProviderStore.setState({ providers: initialProviders, openaiEntries: initialEntries })
  // This historical fixture deliberately has no locally written provenance.
  useMemoryStore.setState({ entries: [{ ...entry }], activeMemoryOwner:null, settings: initialSettings, pinnedMemoryIds: [], getMemoriesForPrompt: select, getMemoriesForPromptAsync: retrieve })
  __setMemoryEmbedFn(async () => [])
})

describe('ordinary Remote legacy memory', () => {
  it.each(['startServer', 'restart'] as const)('%s selects verified local memory synchronously after the base prompt', async method => {
    verifiedLegacy()
    const asyncRead = vi.fn().mockRejectedValue(new Error('Remote must not embed'))
    useMemoryStore.setState({ getMemoriesForPromptAsync: asyncRead })
    await useRemoteStore.getState()[method]('fixture-model', 'ordinary prompt')
    const command = method === 'restart' ? 'restart_remote_server' : 'start_remote_server'
    const prompt = String(call.mock.calls.find(([name]) => name === command)?.[1]?.systemPrompt)
    expect(prompt.startsWith('ordinary prompt\n\n')).toBe(true)
    expect(prompt).toContain('remembered context')
    expect(prompt).toContain(entry.content)
    expect(asyncRead).not.toHaveBeenCalled()
  })

  it.each([
    ['unknown', { rendererOrigin: undefined }],
    ['imported', { rendererOrigin: 'untrusted-import' }],
    ['reviewed import', { rendererOrigin: 'reviewed-import' }],
    ['managed', { rendererOrigin: 'managed-write', managedLocal: true }],
    ['scoped import', { rendererOrigin: 'scoped-import', managedLocal: true }],
    ['forged legacy managed flag', { managedLocal: false }],
    ['project', { scope: 'project' }],
    ['empty scope', { scope: '' }],
    ['null scope', { scope: null }],
    ['sensitive', { sensitive: true }],
    ['stale', { stale: true }],
    ['superseded', { supersededBy: 'replacement' }],
    ['needs review', { tags: ['needs-review'] }],
    ['secret in content', { content: 'password=fixture_secret' }],
    ['secret in tag', { tags: ['authorization: fixture_secret'] }],
  ])('omits %s records and keeps ordinary chat available', async (_name, patch) => {
    const saved = verifiedLegacy()
    useMemoryStore.setState({ entries: [{ ...saved, ...patch } as MemoryFile] })
    const read = vi.fn().mockReturnValue('UNVERIFIED ENRICHMENT')
    useMemoryStore.setState({ getMemoriesForPrompt: read })
    await useRemoteStore.getState().startServer('fixture-model', 'ordinary prompt')
    expect(call.mock.calls.find(([name]) => name === 'start_remote_server')?.[1]?.systemPrompt).toBe('ordinary prompt')
    expect(read).not.toHaveBeenCalled()
  })

  it.each(['probing', 'wrong account', 'unselected account', 'signed-out account collection', 'offline account'] as const)('omits memory for %s without dropping the supplied prompt', async kind => {
    verifiedLegacy()
    if (kind === 'probing') useCloudAuthStore.setState({ status: 'probing' })
    if (kind === 'wrong account') {
      useCloudAuthStore.setState({ status: 'signed-in', user: { id: 'alice' } })
      useMemoryStore.setState({ activeMemoryOwner: 'bob' })
    }
    if (kind === 'unselected account') useCloudAuthStore.setState({ status: 'signed-in', user: { id: 'alice' } })
    if (kind === 'signed-out account collection') useMemoryStore.setState({ activeMemoryOwner: 'alice' })
    if (kind === 'offline account') {
      useCloudAuthStore.setState({ status: 'signed-in', user: { id: 'alice' }, offline: true })
      useMemoryStore.setState({ activeMemoryOwner: 'alice' })
    }
    await useRemoteStore.getState().startServer('fixture-model', 'ordinary prompt')
    expect(call.mock.calls.find(([name]) => name === 'start_remote_server')?.[1]?.systemPrompt).toBe('ordinary prompt')
  })

  it('uses only a confirmed matching account collection', async () => {
    verifiedLegacy()
    useCloudAuthStore.setState({ status: 'signed-in', user: { id: 'alice' } })
    useMemoryStore.setState({ activeMemoryOwner: 'alice' })
    await useRemoteStore.getState().startServer('fixture-model', 'ordinary prompt')
    expect(call.mock.calls.find(([name]) => name === 'start_remote_server')?.[1]?.systemPrompt).toContain(entry.content)
  })

  it('obeys the memory injection switch', async () => {
    verifiedLegacy()
    useMemoryStore.getState().updateMemorySettings({ injectEnabled: false })
    await useRemoteStore.getState().startServer('fixture-model', 'ordinary prompt')
    expect(call.mock.calls.find(([name]) => name === 'start_remote_server')?.[1]?.systemPrompt).toBe('ordinary prompt')
  })

  const mutations = {
    account: () => useCloudAuthStore.setState({ status: 'signed-in', user: { id: 'other' } }),
    owner: () => useMemoryStore.setState({ activeMemoryOwner: 'other' }),
    collection: () => useMemoryStore.setState(s => ({ memoryCollectionRevision: s.memoryCollectionRevision + 1 })),
    settings: () => useMemoryStore.getState().updateMemorySettings({ injectEnabled: false }),
    provider: () => useProviderStore.setState(s => ({ providers: { ...s.providers, openai: { ...s.providers.openai, baseUrl: 'http://127.0.0.1:4321/v1' } } })),
    'extra provider': () => useProviderStore.getState().addOpenAIEntry({ name: 'Synthetic endpoint', baseUrl: 'http://127.0.0.1:4321/v1', isLocal: true }),
  }
  it.each(Object.keys(mutations) as (keyof typeof mutations)[])('revokes cached memory when %s changes with the same entries array', async kind => {
    verifiedLegacy()
    await useRemoteStore.getState().startServer('fixture-model', 'ordinary prompt')
    const entries = useMemoryStore.getState().entries
    call.mockClear()
    mutations[kind]()
    expect(useMemoryStore.getState().entries).toBe(entries)
    await vi.waitFor(() => expect(call).toHaveBeenCalledWith('revoke_remote_memory'))
    expect(useRemoteStore.getState().qrVisible).toBe(false)
  })

  it.each(Object.keys(mutations) as (keyof typeof mutations)[])('re-revokes after a late native response when %s changed during dispatch', async kind => {
    verifiedLegacy()
    const native = deferred<typeof started>()
    call.mockImplementation(async name => name === 'start_remote_server' ? native.promise : started)
    const pending = useRemoteStore.getState().startServer('openai::fixture-model', 'ordinary prompt')
    const rejected = expect(pending).rejects.toThrow(REMOTE_MEMORY_CHANGED)
    await vi.waitFor(() => expect(call.mock.calls.some(([name]) => name === 'start_remote_server')).toBe(true))
    expect(call.mock.calls.find(([name]) => name === 'start_remote_server')?.[1]?.systemPrompt).toContain(entry.content)
    mutations[kind]()
    await vi.waitFor(() => expect(call).toHaveBeenCalledWith('revoke_remote_memory'))
    native.resolve(started)
    await rejected
    expect(call.mock.calls.filter(([name]) => name === 'revoke_remote_memory')).toHaveLength(2)
    expect(call).not.toHaveBeenCalledWith('remote_qr_code')
    expect(useRemoteStore.getState().qrVisible).toBe(false)
  })

  it.each(['delete', 'sensitive', 'scope', 'stale', 'superseded', 'clear'] as const)('revokes actually delivered legacy memory after %s and omits it on restart', async kind => {
    const saved = verifiedLegacy()
    await useRemoteStore.getState().startServer('fixture-model', 'ordinary prompt')
    expect(call.mock.calls.find(([name]) => name === 'start_remote_server')?.[1]?.systemPrompt).toContain(entry.content)
    if (kind === 'delete') useMemoryStore.getState().removeMemory(saved.id)
    if (kind === 'clear') useMemoryStore.getState().clearAll()
    if (kind === 'sensitive') useMemoryStore.getState().updateMemory(saved.id, { sensitive: true })
    if (kind === 'scope') useMemoryStore.getState().updateMemory(saved.id, { scope: 'project' })
    if (kind === 'stale') useMemoryStore.setState(s => ({ entries: s.entries.map(e => e.id === saved.id ? { ...e, stale: true } : e) }))
    if (kind === 'superseded') useMemoryStore.setState(s => ({ entries: s.entries.map(e => e.id === saved.id ? { ...e, supersededBy: 'replacement' } : e) }))
    await vi.waitFor(() => expect(call).toHaveBeenCalledWith('revoke_remote_memory'))
    await useRemoteStore.getState().restart('fixture-model', 'ordinary prompt')
    expect(call.mock.calls.find(([name]) => name === 'restart_remote_server')?.[1]?.systemPrompt).toBe('ordinary prompt')
  })

  it.each(['startServer', 'restart'] as const)('re-revokes after a late %s response following an account switch and return', async method => {
    verifiedLegacy()
    const native = deferred<typeof started>()
    const command = method === 'restart' ? 'restart_remote_server' : 'start_remote_server'
    call.mockImplementation(async name => name === command ? native.promise : started)
    const pending = useRemoteStore.getState()[method]('fixture-model', 'ordinary prompt')
    const rejected = expect(pending).rejects.toThrow(REMOTE_MEMORY_CHANGED)
    await vi.waitFor(() => expect(call.mock.calls.some(([name]) => name === command)).toBe(true))
    useCloudAuthStore.setState({ status: 'probing' })
    useCloudAuthStore.getState().setSignedOut()
    await vi.waitFor(() => expect(call.mock.calls.filter(([name]) => name === 'revoke_remote_memory')).toHaveLength(2))
    native.resolve(started)
    await rejected
    expect(call.mock.calls.filter(([name]) => name === 'revoke_remote_memory')).toHaveLength(3)
    expect(call).not.toHaveBeenCalledWith('remote_qr_code')
    expect(useRemoteStore.getState().qrVisible).toBe(false)
  })

  it('rejects a collection change inside synchronous selection before native dispatch', async () => {
    verifiedLegacy()
    useMemoryStore.setState({ getMemoriesForPrompt: (...args) => {
      const text = select(...args)
      useMemoryStore.setState(s => ({ memoryCollectionRevision: s.memoryCollectionRevision + 1 }))
      return text
    } })
    await expect(useRemoteStore.getState().startServer('fixture-model', 'ordinary prompt')).rejects.toThrow(REMOTE_MEMORY_CHANGED)
    expect(call.mock.calls.some(([name]) => name === 'start_remote_server')).toBe(false)
  })
})
afterEach(async () => {
  call.mockResolvedValue(started)
  useRemoteStore.setState({ loading: false })
  await useRemoteStore.getState().stopServer()
  __setMemoryEmbedFn()
})

describe('automatic Remote memory revocation', () => {
  it('revokes a running prompt on edit', async () => {
    const saved = verifiedLegacy()
    await useRemoteStore.getState().startServer('fixture-model', 'ordinary prompt')
    expect(call.mock.calls.find(([name]) => name === 'start_remote_server')?.[1]?.systemPrompt).toContain(entry.content)

    useMemoryStore.getState().updateMemory(saved.id, { content: 'Replacement' })
    expect(useMemoryStore.getState().entries.find(memory => memory.id === saved.id)?.content).toBe('Replacement')
    await vi.waitFor(() => expect(useRemoteStore.getState().error).toBe(REMOTE_MEMORY_CHANGED))
    expect(call).toHaveBeenCalledWith('revoke_remote_memory')
    expect(useRemoteStore.getState().qrVisible).toBe(false)

    await useRemoteStore.getState().restart('fixture-model', 'ordinary prompt')
    const restarted = call.mock.calls.find(([name]) => name === 'restart_remote_server')?.[1]?.systemPrompt
    expect(restarted).not.toContain(entry.content)
    expect(restarted).toContain('Replacement')
  })

  it('stops an unknown busy native operation before accepting recovered state', async () => {
    call.mockResolvedValue({ ...started, running: false, lifecycleBusy: true })
    await useRemoteStore.getState().refreshStatus()
    expect(call).toHaveBeenCalledWith('stop_remote_server')
    expect(useRemoteStore.getState().enabled).toBe(false)
    expect(useRemoteStore.getState().memoryNotice).toContain('was stopped during recovery')
  })

  it('retains an uncertain running state when busy recovery cannot stop native work', async () => {
    call.mockImplementation(async name => {
      if (name === 'stop_remote_server') throw new Error('Synthetic busy failure')
      return { ...started, running: false, lifecycleBusy: true }
    })
    await useRemoteStore.getState().refreshStatus()
    expect(useRemoteStore.getState().enabled).toBe(true)
    expect(useRemoteStore.getState().memoryNotice).toContain('could not be stopped')
    expect(useRemoteStore.getState().memoryNotice).not.toContain('Synthetic busy failure')
    expect(useRemoteStore.getState().qrVisible).toBe(false)
  })

  it.each(['startServer', 'restart'] as const)('stops after pending native %s completes without exposing its QR', async method => {
    const native = deferred<typeof started>()
    const command = method === 'restart' ? 'restart_remote_server' : 'start_remote_server'
    call.mockImplementation(async name => name === command ? native.promise : started)
    const start = useRemoteStore.getState()[method]()
    const cancelled = expect(start).rejects.toThrow('cancelled by a stop request')
    await vi.waitFor(() => expect(call.mock.calls.some(([name]) => name === command)).toBe(true))
    const stop = useRemoteStore.getState().stopServer()
    expect(call).not.toHaveBeenCalledWith('stop_remote_server')
    await expect(useRemoteStore.getState().startServer()).rejects.toThrow('starting or stopping')
    native.resolve(started)
    await cancelled
    await stop
    expect(call).toHaveBeenCalledWith('stop_remote_server')
    expect(call).not.toHaveBeenCalledWith('remote_qr_code')
    expect(useRemoteStore.getState().enabled).toBe(false)
    expect(useRemoteStore.getState().loading).toBe(false)
    expect(useRemoteStore.getState().qrVisible).toBe(false)
  })

  it('cancels pending native startup without starting an enrichment job', async () => {
    const native = deferred<typeof started>()
    const search = vi.fn().mockRejectedValue(new Error('unexpected memory read'))
    useMemoryStore.setState({getMemoriesForPromptAsync: search})
    call.mockImplementation(async name => name === 'start_remote_server' ? native.promise : started)
    const startup = useRemoteStore.getState().startServer('fixture-model','ordinary prompt')
    const rejected = expect(startup).rejects.toThrow('cancelled by a stop request')
    await vi.waitFor(() => expect(call.mock.calls.some(([n])=>n==='start_remote_server')).toBe(true))
    const stop = useRemoteStore.getState().stopServer()
    native.resolve(started)
    await Promise.all([stop,rejected])
    expect(search).not.toHaveBeenCalled()
    expect(useRemoteStore.getState().enabled).toBe(false)
  })

  it('retains the running state if stop after startup fails', async () => {
    const native = deferred<typeof started>()
    call.mockImplementation(async name => {
      if (name === 'start_remote_server') return native.promise
      if (name === 'stop_remote_server') throw new Error('Synthetic stop failure')
      return started
    })
    const start = useRemoteStore.getState().startServer()
    const cancelled = expect(start).rejects.toThrow('cancelled by a stop request')
    await vi.waitFor(() => expect(call.mock.calls.some(([name]) => name === 'start_remote_server')).toBe(true))
    const stop = useRemoteStore.getState().stopServer()
    native.resolve(started)
    await cancelled
    await stop
    expect(useRemoteStore.getState().enabled).toBe(true)
    expect(useRemoteStore.getState().error).toContain('Synthetic stop failure')
    expect(useRemoteStore.getState().qrVisible).toBe(false)
  })

  it('revokes a running native snapshot discovered after frontend state was lost', async () => {
    call.mockResolvedValue({ ...started, running: true })
    await useRemoteStore.getState().refreshStatus()
    expect(call).toHaveBeenCalledWith('revoke_remote_memory')
    expect(useRemoteStore.getState().memoryNotice).toBe(REMOTE_MEMORY_CHANGED)
    call.mockClear()
    await useRemoteStore.getState().refreshStatus()
    expect(call).not.toHaveBeenCalledWith('revoke_remote_memory')
  })

  it('does not treat a normally started session as an unknown snapshot', async () => {
    await useRemoteStore.getState().startServer()
    call.mockClear().mockResolvedValue({ ...started, running: true })
    await useRemoteStore.getState().refreshStatus()
    expect(call).not.toHaveBeenCalledWith('revoke_remote_memory')
  })

  it('ignores a late running status response after explicit stop', async () => {
    const status = deferred<typeof started & { running: boolean }>()
    call.mockImplementation(async name => name === 'remote_server_status' ? status.promise : started)
    const refresh = useRemoteStore.getState().refreshStatus()
    await useRemoteStore.getState().stopServer()
    status.resolve({ ...started, running: true })
    await refresh
    expect(useRemoteStore.getState().enabled).toBe(false)
    expect(call).not.toHaveBeenCalledWith('revoke_remote_memory')
  })

  it('ignores a status response from before a fresh start', async () => {
    const status = deferred<typeof started & { running: boolean }>()
    call.mockImplementation(async name => name === 'remote_server_status' ? status.promise : started)
    const refresh = useRemoteStore.getState().refreshStatus()
    await useRemoteStore.getState().startServer()
    status.resolve({ ...started, running: false })
    await refresh
    expect(useRemoteStore.getState().enabled).toBe(true)
    expect(call).not.toHaveBeenCalledWith('revoke_remote_memory')
  })

  it.each(['delete','edit','sensitive','scope','clear','owner','private'] as const)('does not send memory before or after %s', async kind => {
    const search = vi.fn().mockResolvedValue(entry.content)
    useMemoryStore.setState({getMemoriesForPromptAsync:search})
    await useRemoteStore.getState().startServer('fixture-model','ordinary prompt')
    if (kind === 'delete') useMemoryStore.getState().removeMemory(entry.id)
    if (kind === 'clear') useMemoryStore.getState().clearAll()
    if (kind === 'edit') useMemoryStore.getState().updateMemory(entry.id, { content: 'Replacement' })
    if (kind === 'sensitive') useMemoryStore.getState().updateMemory(entry.id, { sensitive: true })
    if (kind === 'scope') useMemoryStore.getState().updateMemory(entry.id, { scope: 'private-project' })
    if (kind === 'owner') useMemoryStore.setState({activeMemoryOwner:'other-fixture-owner'})
    if (kind === 'private') useMemoryBindings.setState({rooms:{test:{owner:'device',conversation:'test',privateMemory:true,epoch:1,personaSelection:'fixture'}}})
    await useRemoteStore.getState().restart('fixture-model','ordinary prompt')
    for (const name of ['start_remote_server','restart_remote_server']) {
      expect(call.mock.calls.find(([n])=>n===name)?.[1]?.systemPrompt).toBe('ordinary prompt')
    }
    expect(search).not.toHaveBeenCalled()
    expect(JSON.stringify(call.mock.calls)).not.toContain(entry.content)
    expect(useRemoteStore.getState().enabled).toBe(true)
  })

  it('does not interrupt an existing prompt for additions or excluded entries', () => {
    expect(remoteMemoryChanged([entry], [entry, { ...entry, id: 'new' }])).toBe(false)
    expect(remoteMemoryChanged([{ ...entry, sensitive: true }], [])).toBe(false)
    expect(remoteMemoryChanged([{ ...entry, scope: 'project' }], [])).toBe(false)
    expect(remoteMemoryChanged([entry], [{ ...entry, stale: true }])).toBe(true)
  })

  it('delayed native acknowledgement cannot submit stale data after mutation', async () => {
    const native = deferred<typeof started>()
    const search = vi.fn().mockResolvedValue(entry.content)
    useMemoryStore.setState({getMemoriesForPromptAsync:search})
    call.mockImplementation(async name=>name==='start_remote_server'?native.promise:started)
    const start=useRemoteStore.getState().startServer('fixture-model','ordinary')
    await vi.waitFor(()=>expect(call.mock.calls.some(([n])=>n==='start_remote_server')).toBe(true))
    useMemoryStore.getState().removeMemory(entry.id)
    native.resolve(started)
    await expect(start).rejects.toThrow(REMOTE_MEMORY_CHANGED)
    expect(search).not.toHaveBeenCalled()
    expect(JSON.stringify(call.mock.calls)).not.toContain(entry.content)
    expect(call.mock.calls.filter(([n])=>n==='start_remote_server')).toHaveLength(1)
  })

  it.each(['startServer', 'restart'] as const)('revokes again after mutation during native %s, before showing QR', async method => {
    const native = deferred<typeof started>()
    const command = method === 'restart' ? 'restart_remote_server' : 'start_remote_server'
    call.mockImplementation(async name => name === command ? native.promise : started)
    const start = useRemoteStore.getState()[method]()
    const assertion = expect(start).rejects.toThrow(REMOTE_MEMORY_CHANGED)
    await vi.waitFor(() => expect(call.mock.calls.some(([name]) => name === command)).toBe(true))
    useMemoryStore.getState().removeMemory(entry.id)
    await vi.waitFor(() => expect(call).toHaveBeenCalledWith('revoke_remote_memory'))
    native.resolve(started)
    await assertion
    expect(call.mock.calls.filter(([name]) => name === 'revoke_remote_memory')).toHaveLength(2)
    expect(call.mock.calls.some(([name]) => name === 'remote_qr_code')).toBe(false)
    expect(useRemoteStore.getState().enabled).toBe(true)
    expect(useRemoteStore.getState().qrVisible).toBe(false)
  })

  it('stops the native server if the revocation command fails', async () => {
    await useRemoteStore.getState().startServer()
    call.mockImplementation(async name => {
      if (name === 'revoke_remote_memory') throw new Error('synthetic private diagnostic')
      return started
    })
    useMemoryStore.getState().removeMemory(entry.id)
    await vi.waitFor(() => expect(useRemoteStore.getState().enabled).toBe(false))
    expect(call).toHaveBeenCalledWith('stop_remote_server')
    expect(useRemoteStore.getState().error).toBe(REMOTE_MEMORY_CHANGED)
  })

  it('does not claim a failed revoke and failed stop made the server safe', async () => {
    await useRemoteStore.getState().startServer()
    call.mockRejectedValue(new Error('synthetic private diagnostic'))
    useMemoryStore.getState().removeMemory(entry.id)
    await vi.waitFor(() => expect(useRemoteStore.getState().error).toContain('could not be confirmed'))
    expect(useRemoteStore.getState().enabled).toBe(true)
    expect(useRemoteStore.getState().error).not.toContain('synthetic private diagnostic')
    await expect(useRemoteStore.getState().restart()).rejects.toThrow('could not be confirmed')
  })

  it('does not permit overlapping starts', async () => {
    const native = deferred<typeof started>()
    call.mockImplementation(async name => name === 'start_remote_server' ? native.promise : started)
    const start = useRemoteStore.getState().startServer()
    await expect(useRemoteStore.getState().restart()).rejects.toThrow('already starting')
    native.resolve(started)
    await start
  })

  it('waits for a delayed stop fallback before restarting with current memory', async () => {
    await useRemoteStore.getState().startServer()
    const stopped = deferred<typeof started>()
    const stoppedAgain = deferred<typeof started>()
    let stops = 0
    call.mockImplementation(async name => {
      if (name === 'revoke_remote_memory') throw new Error('Synthetic failure')
      if (name === 'stop_remote_server') return ++stops === 1 ? stopped.promise : stoppedAgain.promise
      return started
    })
    useMemoryStore.getState().removeMemory(entry.id)
    await vi.waitFor(() => expect(call).toHaveBeenCalledWith('stop_remote_server'))
    const restart = useRemoteStore.getState().restart()
    await Promise.resolve()
    expect(call.mock.calls.some(([name]) => name === 'restart_remote_server')).toBe(false)
    // Queue another revocation after restart has begun waiting on the first.
    useMemoryStore.setState({ entries: [{ ...entry, id: 'second' }] })
    useMemoryStore.getState().removeMemory('second')
    stopped.resolve(started)
    await vi.waitFor(() => expect(stops).toBe(2))
    expect(call.mock.calls.some(([name]) => name === 'restart_remote_server')).toBe(false)
    stoppedAgain.resolve(started)
    await restart
    const args = call.mock.calls.find(([name]) => name === 'restart_remote_server')?.[1]
    expect(args?.systemPrompt).toBeUndefined()
    expect(useRemoteStore.getState().enabled).toBe(true)
    expect(useRemoteStore.getState().memoryNotice).toBeNull()
  })
})

it.each(['startServer','restart'] as const)('Phase 2A %s sends the supplied prompt without collecting memories', async method => {
  const search = vi.fn().mockResolvedValue(entry.content)
  useMemoryStore.setState({ getMemoriesForPromptAsync: search })
  await useRemoteStore.getState()[method]('fixture-model','Fixture persona')
  const command = method === 'restart' ? 'restart_remote_server' : 'start_remote_server'
  const request = call.mock.calls.find(([name]) => name === command)
  expect(request).toBeDefined()
  expect(JSON.stringify(request![1])).toContain('Fixture persona')
  expect(JSON.stringify(request![1])).not.toContain(entry.content)
  expect(search).not.toHaveBeenCalled()
})
