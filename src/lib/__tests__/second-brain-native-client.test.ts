import { afterEach, expect, test, vi } from 'vitest'
import { createSecondBrainClient, type BrainTransport, type NativeMemory } from '../second-brain-client'

const memory: NativeMemory = { id: 'native-id', title: 'Synthetic note', content: 'Synthetic pending content', kind: 'user-fact',
  revision: 1, status: 'pending', sensitive: false, created: 1, updated: 1 }
const scope = { project: 'native-project', label: 'Local Second Brain' }
const available = { available: true, locked: true, reason: '', identityMode: 'local-device-only', profile: 'manual-first-c', scope: null, generation: null,
  capabilities: { manualCrud: true, review: true, lexicalSearch: true, semanticSearch: false, documents: false, graph: false } }
const snapshotId = 'a'.repeat(32)
const snapshotReceipt = { id: snapshotId, head: '11111111-1111-4111-8111-111111111111', fresh: true }
const clients: ReturnType<typeof createSecondBrainClient>[] = []
function setup(override?: BrainTransport['invoke'], clock?: () => number) {
  let key = 'context-a', event: ((metadata?: unknown) => void) | undefined
  const invoke = vi.fn<BrainTransport['invoke']>(override ?? (async command => {
    if (command.endsWith('_status')) return available
    if (command.endsWith('_unlock')) return { lease: { token: 'native-opaque-grant', generation: 7 }, scope, expiresInMs: 900_000 }
    if (command.endsWith('_list') || command.endsWith('_search')) return [memory]
    if (command.endsWith('_lock') || command.endsWith('_delete')) return null
    if (command.endsWith('_source')) return { id: memory.id, revision: 1, evidence: [{ actor: 'explicit-user', evidence: 'manual/native', revision: 1, at: 1 }] }
    return memory
  }))
  const client = createSecondBrainClient({ invoke, async listenInvalidated(fn) { event = fn; return () => { event = undefined } } }, () => key, clock)
  clients.push(client)
  return { client, invoke, change(value: string) { key = value }, invalidate(metadata?: unknown) { event?.(metadata) } }
}
afterEach(() => { clients.splice(0).forEach(c => c.dispose()); vi.useRealTimers(); vi.restoreAllMocks() })

test('construction and reads without a native grant perform no protected retrieval or provider fallback', async () => {
  const fetch = vi.spyOn(globalThis, 'fetch').mockImplementation(() => { throw new Error('No remote fallback') })
  const { client, invoke } = setup()
  expect(invoke).not.toHaveBeenCalled()
  await expect(client.list()).rejects.toThrow('Unlock again')
  expect(invoke.mock.calls.every(([name]) => name === 'second_brain_lock')).toBe(true)
  expect(fetch).not.toHaveBeenCalled()
})

test('explicit CRUD search provenance and review use only native commands with the issued opaque lease', async () => {
  const { client, invoke } = setup(); expect((await client.check()).available).toBe(true)
  await client.unlock(); await client.create('Selected note', 'Selected displayed quote', { conversationId: 'chat', messageId: 'msg', revision: 1, digest: 'a'.repeat(64) })
  await client.list(); await client.get('native-id'); await client.search('pending'); await client.source('native-id')
  await client.review('native-id', 1); await client.update('native-id', 2, 'Edited', 'Edited content'); await client.forget('native-id', 3)
  const operations = invoke.mock.calls.filter(([name]) => !name.endsWith('_status') && !name.endsWith('_unlock'))
  for (const [name, args] of operations) {
    expect(name.startsWith('second_brain_')).toBe(true)
    expect(args.request.lease).toEqual({ token: 'native-opaque-grant', generation: 7 })
    for (const key of ['owner', 'ownerId', 'partition', 'partitionId', 'project', 'destination', 'provider', 'model']) expect(args.request).not.toHaveProperty(key)
  }
  expect(invoke.mock.calls.find(([name]) => name.endsWith('_review'))?.[1].request).toMatchObject({ id: 'native-id', revision: 1 })
  expect(invoke.mock.calls.find(([name]) => name.endsWith('_create'))?.[1].request.source).toMatchObject({ messageId: 'msg', revision: 1 })
})

test('late protected results after native revocation are rejected rather than delivered', async () => {
  let complete!: (value: unknown) => void
  const { client, invalidate } = setup(async command => {
    if (command.endsWith('_unlock')) return { lease: { token: 'opaque', generation: 1 }, scope, expiresInMs: 1000 }
    if (command.endsWith('_search')) return new Promise(resolve => { complete = resolve })
    return null
  })
  await client.unlock(); const pending = client.search('synthetic')
  invalidate(); complete([memory])
  await expect(pending).rejects.toThrow('Unlock again'); expect(client.session().unlocked).toBe(false)
})

test('context rotation A to B to A never resurrects an older grant or pending read', async () => {
  let complete!: (value: unknown) => void
  const fixture = setup(async command => {
    if (command.endsWith('_unlock')) return { lease: { token: 'opaque', generation: 1 }, scope, expiresInMs: 1000 }
    if (command.endsWith('_get')) return new Promise(resolve => { complete = resolve })
    return null
  })
  await fixture.client.unlock(); const pending = fixture.client.get('native-id')
  fixture.change('context-b'); await fixture.client.lock(); fixture.change('context-a'); complete(memory)
  await expect(pending).rejects.toThrow('Unlock again'); expect(fixture.client.session().scope).toBeNull()
})

test('grant expiry revokes without implicit renewal and denies later access', async () => {
  vi.useFakeTimers()
  const { client, invoke } = setup(); await client.unlock(); await vi.advanceTimersByTimeAsync(900_001)
  expect(client.session().unlocked).toBe(false)
  await expect(client.search('synthetic')).rejects.toThrow('Unlock again')
  expect(invoke.mock.calls.filter(([name]) => name.endsWith('_unlock'))).toHaveLength(1)
})

test('native invalidation while approval is pending rejects its late lease', async () => {
  let finish!: (value: unknown) => void
  const { client, invalidate } = setup(async command => command.endsWith('_unlock') ? new Promise(resolve => { finish = resolve }) : null)
  const pending = client.unlock(); await Promise.resolve(); invalidate()
  finish({ lease: { token: 'late', generation: 1 }, scope, expiresInMs: 1000 })
  await expect(pending).rejects.toThrow('Unlock again'); expect(client.session().unlocked).toBe(false)
})

test('unsupported semantic/remote feature claims fail closed in this typed local-only V1 client', async () => {
  const { client } = setup(async () => ({ ...available, capabilities: { ...available.capabilities, semanticSearch: true } }))
  await expect(client.check()).rejects.toThrow('Unsupported native Second Brain profile')
})

test('native repository failures do not expose returned secret text or retry through another transport', async () => {
  const { client, invoke } = setup(async command => {
    if (command.endsWith('_unlock')) return { lease: { token: 'opaque', generation: 1 }, scope, expiresInMs: 1000 }
    if (command.endsWith('_create')) throw new Error('Synthetic protected error body must not reach UI')
    return null
  })
  await client.unlock(); await expect(client.create('title', 'content')).rejects.toThrow('Second Brain access changed')
  expect(invoke.mock.calls.filter(([name]) => name.endsWith('_create'))).toHaveLength(1)
  expect(client.session().unlocked).toBe(false)
})

test('snapshot catalog is explicit, bounded and uses only the native memory lease', async () => {
  const { client, invoke } = setup(async command => {
    if (command.endsWith('_unlock')) return { lease: { token: 'opaque', generation: 1 }, scope, expiresInMs: 1000 }
    if (command.endsWith('_snapshots')) return [snapshotReceipt, { ...snapshotReceipt, id: 'b'.repeat(32), fresh: false }]
    return null
  })
  await expect(client.snapshots()).rejects.toThrow('Unlock again')
  expect(invoke.mock.calls.filter(([name]) => name.endsWith('_snapshots'))).toHaveLength(0)
  await client.unlock()
  await expect(client.snapshots()).resolves.toEqual([snapshotReceipt, { ...snapshotReceipt, id: 'b'.repeat(32), fresh: false }])
  expect(invoke.mock.calls.find(([name]) => name.endsWith('_snapshots'))?.[1]).toEqual({ request: { lease: { token: 'opaque', generation: 1 } } })
})

test.each([
  { value: [{ ...snapshotReceipt, id: '../outside.sqlite' }] },
  { value: [{ ...snapshotReceipt, head: 'not-a-native-head' }] },
  { value: [{ ...snapshotReceipt, fresh: 'true' }] },
  { value: [snapshotReceipt, snapshotReceipt] },
  { value: Array.from({ length: 101 }, () => snapshotReceipt) },
])('invalid native snapshot catalog fails closed', async ({ value }) => {
  const { client } = setup(async command => command.endsWith('_unlock')
    ? { lease: { token: 'opaque', generation: 1 }, scope, expiresInMs: 1000 } : value)
  await client.unlock()
  await expect(client.snapshots()).rejects.toThrow('Unlock again')
  expect(client.session().unlocked).toBe(false)
})

test('snapshot creation clears access before dispatch and accepts only opaque completion across its native lock event', async () => {
  let finish!: (value: unknown) => void
  const f = setup(async command => {
    if (command.endsWith('_unlock')) return { lease: { token: 'opaque', generation: 1 }, scope, expiresInMs: 1000 }
    if (command.endsWith('_snapshot_create')) return new Promise(resolve => { finish = resolve })
    return null
  })
  await f.client.unlock()
  const pending = f.client.createSnapshot()
  expect(f.client.session()).toMatchObject({ unlocked: false, scope: null, remainingMs: 0 })
  f.invalidate()
  finish({ id: snapshotId, locked: true })
  await expect(pending).resolves.toEqual({ id: snapshotId, locked: true })
  expect(f.client.session().unlocked).toBe(false)
  expect(f.invoke.mock.calls.find(([name]) => name.endsWith('_snapshot_create'))?.[1]).toEqual({ request: { lease: { token: 'opaque', generation: 1 } } })
  expect(f.invoke.mock.calls.filter(([name]) => name.endsWith('_unlock'))).toHaveLength(1)
})

test('restore forwards only an opaque artifact ID and the current memory lease, never approval or destination', async () => {
  const { client, invoke } = setup(async command => command.endsWith('_unlock')
    ? { lease: { token: 'opaque', generation: 1 }, scope, expiresInMs: 1000 } : { id: snapshotId, locked: true })
  await client.unlock()
  await expect(client.restoreSnapshot(snapshotId)).resolves.toEqual({ id: snapshotId, locked: true })
  expect(invoke.mock.calls.find(([name]) => name.endsWith('_snapshot_restore'))?.[1]).toEqual({ request: { lease: { token: 'opaque', generation: 1 }, id: snapshotId } })
  expect(client.session().unlocked).toBe(false)
})

test('restore rejects paths and malformed IDs before issuing a snapshot request', async () => {
  const { client, invoke } = setup(); await client.unlock()
  await expect(client.restoreSnapshot('C:\\outside\\snapshot.sqlite')).rejects.toThrow('Unlock again')
  expect(invoke.mock.calls.filter(([name]) => name.endsWith('_snapshot_restore'))).toHaveLength(0)
})

test.each([
  { id: snapshotId, locked: false },
  { id: 'b'.repeat(32), locked: true },
  { id: snapshotId, locked: true, path: 'C:\\protected\\snapshot.sqlite' },
])('restore rejects malformed or mismatched completion and remains locked', async value => {
  const { client } = setup(async command => command.endsWith('_unlock')
    ? { lease: { token: 'opaque', generation: 1 }, scope, expiresInMs: 1000 } : value)
  await client.unlock()
  await expect(client.restoreSnapshot(snapshotId)).rejects.toThrow('Unlock again')
  expect(client.session().unlocked).toBe(false)
})

test('snapshot decline or native error is sanitized and never retries through export or another transport', async () => {
  const { client, invoke } = setup(async command => {
    if (command.endsWith('_unlock')) return { lease: { token: 'opaque', generation: 1 }, scope, expiresInMs: 1000 }
    if (command.endsWith('_snapshot_create')) throw new Error('Synthetic protected native path and key must remain private')
    return null
  })
  await client.unlock()
  await expect(client.createSnapshot()).rejects.toThrow('Second Brain access changed or expired. Unlock again.')
  expect(client.session().unlocked).toBe(false)
  expect(invoke.mock.calls.map(([name]) => name)).toEqual(['second_brain_unlock', 'second_brain_snapshot_create', 'second_brain_lock'])
})

test('late snapshot completion after explicit context A-B-A and new unlock cannot affect the new lease', async () => {
  let finish!: (value: unknown) => void
  const f = setup(async command => {
    if (command.endsWith('_unlock')) return { lease: { token: 'opaque', generation: 1 }, scope, expiresInMs: 1000 }
    if (command.endsWith('_snapshot_create')) return new Promise(resolve => { finish = resolve })
    return null
  })
  await f.client.unlock(); const pending = f.client.createSnapshot()
  f.change('context-b'); await f.client.lock(); f.change('context-a'); await f.client.unlock()
  const lockCount = f.invoke.mock.calls.filter(([name]) => name.endsWith('_lock')).length
  finish({ id: snapshotId, locked: true })
  await expect(pending).rejects.toThrow('Unlock again')
  expect(f.client.session().unlocked).toBe(true)
  expect(f.invoke.mock.calls.filter(([name]) => name.endsWith('_lock'))).toHaveLength(lockCount)
})

test('disposing during snapshot approval sends native lock and rejects the delayed completion', async () => {
  let finish!: (value: unknown) => void
  const { client, invoke } = setup(async command => {
    if (command.endsWith('_unlock')) return { lease: { token: 'opaque', generation: 1 }, scope, expiresInMs: 1000 }
    if (command.endsWith('_snapshot_restore')) return new Promise(resolve => { finish = resolve })
    return null
  })
  await client.unlock(); const pending = client.restoreSnapshot(snapshotId); client.dispose()
  finish({ id: snapshotId, locked: true })
  await expect(pending).rejects.toThrow('Unlock again')
  expect(invoke.mock.calls.at(-1)?.[0]).toBe('second_brain_lock')
})

test('snapshot completion past original lease expiry is rejected without renewing access', async () => {
  let now = 0, finish!: (value: unknown) => void
  const { client, invoke } = setup(async command => {
    if (command.endsWith('_unlock')) return { lease: { token: 'opaque', generation: 1 }, scope, expiresInMs: 1000 }
    if (command.endsWith('_snapshot_create')) return new Promise(resolve => { finish = resolve })
    return null
  }, () => now)
  await client.unlock(); const pending = client.createSnapshot(); now = 1001; finish({ id: snapshotId, locked: true })
  await expect(pending).rejects.toThrow('Unlock again')
  expect(client.session().unlocked).toBe(false)
  expect(invoke.mock.calls.filter(([name]) => name.endsWith('_unlock'))).toHaveLength(1)
})

test('delayed snapshot invalidation cannot clear a newer grant while current lifecycle invalidation still clears it', async () => {
  let generation = 1
  const f = setup(async command => {
    if (command.endsWith('_unlock')) return { lease: { token: `opaque-${generation}`, generation: generation++ }, scope, expiresInMs: 1000 }
    if (command.endsWith('_list')) return [memory]
    return null
  })
  await f.client.unlock(); await f.client.lock(); await f.client.unlock()
  f.invalidate({ throughGeneration: 1 })
  expect(f.client.session().unlocked).toBe(true)
  await expect(f.client.list()).resolves.toEqual([memory])
  f.invalidate()
  expect(f.client.session().unlocked).toBe(false)
})

test('old snapshot invalidation during a newer pending approval does not cancel its later native grant', async () => {
  let finish!: (value: unknown) => void, calls = 0
  const f = setup(async command => {
    if (command.endsWith('_unlock')) {
      if (++calls === 1) return { lease: { token: 'old', generation: 1 }, scope, expiresInMs: 1000 }
      return new Promise(resolve => { finish = resolve })
    }
    return null
  })
  await f.client.unlock(); await f.client.lock()
  const pending = f.client.unlock(); await Promise.resolve()
  f.invalidate({ throughGeneration: 1 })
  finish({ lease: { token: 'new', generation: 3 }, scope, expiresInMs: 1000 })
  await expect(pending).resolves.toMatchObject({ unlocked: true })
  expect(f.client.session().unlocked).toBe(true)
  f.invalidate({ throughGeneration: 3 })
  expect(f.client.session().unlocked).toBe(false)
})

test.each(['unlocked', 'locked', 'malformed', 'rejected'] as const)('a superseded status check (%s) cannot revoke a fresh grant', async outcome => {
  let generation = 0, finish!: (value: unknown) => void, reject!: (error: Error) => void
  const f = setup(async command => {
    if (command.endsWith('_unlock')) return { lease: { token: `opaque-${++generation}`, generation }, scope, expiresInMs: 1000 }
    if (command.endsWith('_status')) return new Promise((resolve, fail) => { finish = resolve; reject = fail })
    if (command.endsWith('_list')) return [memory]
    return null
  })
  await f.client.unlock()
  const check = f.client.check()
  await f.client.lock(); await f.client.unlock()
  const locks = f.invoke.mock.calls.filter(([name]) => name.endsWith('_lock')).length
  if (outcome === 'rejected') reject(new Error('Old status transport failure'))
  else finish(outcome === 'malformed' ? {} : { ...available, locked: outcome === 'locked', scope, generation: 1 })
  await expect(check).rejects.toThrow()
  expect(f.invoke.mock.calls.filter(([name]) => name.endsWith('_lock'))).toHaveLength(locks)
  expect(f.client.session().unlocked).toBe(true)
  await expect(f.client.list()).resolves.toEqual([memory])
})

test('a boundary change without a lifecycle notification still revokes the captured status grant', async () => {
  let finish!: (value: unknown) => void
  const f = setup(async command => {
    if (command.endsWith('_unlock')) return { lease: { token: 'opaque', generation: 1 }, scope, expiresInMs: 1000 }
    if (command.endsWith('_status')) return new Promise(resolve => { finish = resolve })
    return null
  })
  await f.client.unlock(); const check = f.client.check()
  f.change('context-b')
  finish({ ...available, locked: false, scope, generation: 1 })
  await expect(check).rejects.toThrow('Unlock again')
  expect(f.invoke.mock.calls.filter(([name]) => name.endsWith('_lock'))).toHaveLength(1)
  expect(f.client.session().unlocked).toBe(false)
})

test.each([null, 2])('a current status with another native generation (%s) clears local access', async generation => {
  const f = setup(async command => {
    if (command.endsWith('_unlock')) return { lease: { token: 'opaque', generation: 1 }, scope, expiresInMs: 1000 }
    if (command.endsWith('_status')) return { ...available, locked: false, scope, generation }
    return null
  })
  await f.client.unlock(); await f.client.check()
  expect(f.client.session().unlocked).toBe(false)
  await expect(f.client.list()).rejects.toThrow('Unlock again')
  expect(f.invoke.mock.calls.filter(([name]) => name.endsWith('_list'))).toHaveLength(0)
})
