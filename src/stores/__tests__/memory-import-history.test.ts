import { transfer, fileEnvelope, readOptions } from './memory-policy-fixture'
import { afterEach, beforeEach, expect, it } from 'vitest'
import { useMemoryStore, __setMemoryEmbedFn } from '../memoryStore'
beforeEach(() => { useMemoryStore.setState({ entries: [] }); __setMemoryEmbedFn(async () => []) })
afterEach(() => __setMemoryEmbedFn())
it('never falls back from a failed scoped transfer to the legacy collection', () => {
  const store = useMemoryStore.getState()
  store.addEntry('fact', 'Ordinary local legacy note')
  expect(store.exportAsJSON()).toContain('Ordinary local legacy note')
  expect(store.exportAsJSON(undefined)).toBe('')
  expect(store.exportAsMarkdown(undefined)).toBe('')
  expect(store.exportAsJSON({ operation: 'export', owner: 'device', current: () => false })).toBe('')
  const input = JSON.stringify({ entries: [{ content: 'Failed scoped import' }] })
  expect(store.importFromJSON(input, undefined).added).toBe(0)
  expect(store.importFromMarkdown('- Failed scoped import', undefined).added).toBe(0)
  expect(store.entries).not.toContainEqual(expect.objectContaining({ content: 'Failed scoped import' }))
})
it('does not reinterpret a scoped transfer envelope as a legacy memory file', () => {
  const store = useMemoryStore.getState()
  expect(store.importFromJSON(fileEnvelope([{ content: 'Scoped synthetic note' }])).added).toBe(0)
  for (const prefix of ['', '\uFEFF', '\n  ']) {
    expect(store.importFromMarkdown(prefix + '<!-- lu-transfer scoped -->\n- Scoped synthetic note').added).toBe(0)
  }
})
it('keeps outdated records excluded and remaps internal history after JSON round trip', async () => {
  const store = useMemoryStore.getState()
  store.importFromJSON(fileEnvelope([
    { id: 'old', content: 'private old fact', supersededBy: 'new' },
    { id: 'new', content: 'private current fact', supersedesId: 'old', validFrom: 1000 },
    { id: 'stale', content: 'private stale fact', stale: true },
  ]), transfer('import'))
  const exported = store.exportAsJSON(transfer('export'))
  store.clearAll()
  expect(store.importFromJSON(exported, transfer('import')).added).toBe(0)
  // A separate synthetic repository rehearses recovery without a deletion ledger.
  useMemoryStore.setState({entries:[],forgotten:[]})
  store.importFromJSON(exported, transfer('import'))
  const [old, current, stale] = useMemoryStore.getState().entries
  expect(old.supersededBy).toBe(current.id)
  expect(current.supersedesId).toBe(old.id)
  expect(current.validFrom).toBe(1000)
  expect(stale.stale).toBe(true)
  expect((await store.getMemoryContextAsync('private', 8192, readOptions())).memoryIds).toEqual([])
  store.confirmMemory(current.id)
  const selected = await store.getMemoryContextAsync('private', 8192, readOptions())
  expect(selected.memoryIds).toEqual([current.id])
  expect(selected.text).not.toContain('old fact')
  expect(selected.text).not.toContain('stale fact')
})
it('does not bind missing or ambiguous imported history IDs to existing records', () => {
  const store = useMemoryStore.getState()
  store.importFromJSON(fileEnvelope([{ id: 'target', content: 'existing' }]), transfer('import'))
  const existingId = useMemoryStore.getState().entries[0].id
  store.importFromJSON(fileEnvelope([
    { content: 'missing replacement', supersededBy: existingId },
    { content: 'ambiguous replacement', supersededBy: 'duplicate' },
    { id: 'duplicate', content: 'first' }, { id: 'duplicate', content: 'second' },
  ]), transfer('import'))
  const imported = useMemoryStore.getState().entries.slice(1, 3)
  for (const entry of imported) {
    expect(entry.stale).toBe(true)
    expect(entry.supersededBy).toBeUndefined()
  }
})

it('excludes opaque legacy fields from a portable memory record', () => {
  const store = useMemoryStore.getState()
  store.importFromJSON(fileEnvelope([{id:'fixture',content:'portable synthetic text'}]), transfer('import'))
  useMemoryStore.setState(s => ({entries:s.entries.map(e => ({...e,unknownMetadata:{privateNote:'fixture-only note'}}))}))
  const serialized = store.exportAsJSON(transfer('export'))
  expect(serialized).toContain('portable synthetic text')
  expect(serialized).not.toContain('unknownMetadata')
  expect(serialized).not.toContain('fixture-only note')
})

it('quarantines a pre-deletion backup when the restored repository lost its tombstones', async () => {
  const store = useMemoryStore.getState()
  store.importFromJSON(fileEnvelope([{id:'before-deletion',content:'synthetic amber preference'}]),transfer('import'))
  const id = useMemoryStore.getState().entries[0].id
  store.confirmMemory(id)
  expect((await store.getMemoryContextAsync('amber',8192,readOptions())).memoryIds).toContain(id)
  const snapshot = store.exportAsJSON(transfer('export'))
  store.removeMemory(id)
  expect(store.importFromJSON(snapshot,transfer('import')).added).toBe(0)
  useMemoryStore.setState({entries:[],forgotten:[]})
  expect(store.importFromJSON(snapshot,transfer('import')).added).toBe(1)
  const candidate = useMemoryStore.getState().entries[0]
  expect(candidate.tags).toContain('needs-review')
  expect(candidate.confirmedAt).toBeFalsy()
  expect((await store.getMemoryContextAsync('amber',8192,readOptions())).memoryIds).toEqual([])
})
