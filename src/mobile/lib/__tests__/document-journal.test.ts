// @vitest-environment jsdom
/**
 * Finding D-VW (mobile-docs/r41/funde.md): passages IndexedDB refuses go into
 * the native backup, the entry of the list into the note. Both or nothing.
 */
import { webcrypto } from 'node:crypto'
import { mkdtemp, readFile, rename, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { createHash } from 'node:crypto'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const world = vi.hoisted(() => ({
  dir: '',
  commands: [] as string[],
  file: null as string | null,
  writeFails: false,
  vault: new Map<string, string>(),
  idbRefuses: true,
}))

vi.mock('../../../api/backend', () => ({
  isTauri: () => true,
  backendCall: async (cmd: string, args: { scope: string; data: string; expected: string | null }) => {
    world.commands.push(cmd)
    if (world.dir) {
      const file = join(world.dir, createHash('sha256').update(args.scope).digest('hex')+'.json')
      const before = await readFile(file, 'utf8').catch((err: NodeJS.ErrnoException) => {
        if (err.code !== 'ENOENT') throw err
        return null
      })
      if (cmd === 'read_document_journal') return before
      if (cmd !== 'replace_document_journal' || before !== args.expected) throw new Error('Fixture CAS refused')
      await writeFile(file+'.tmp', args.data, 'utf8')
      if (world.writeFails) throw new Error('Synthetic interruption before atomic replacement')
      await rename(file+'.tmp', file)
      return
    }
    if (cmd === 'read_document_journal') return world.vault.get(args.scope) ?? null
    if (cmd === 'replace_document_journal') {
      if (world.writeFails || args.expected !== (world.vault.get(args.scope) ?? null)) throw new Error('write refused')
      world.vault.set(args.scope, args.data)
      return
    }
    throw new Error('Unexpected native operation')
  },
}))
vi.mock('../../policy/decision-vault', () => ({
  decisionVaultAvailable: () => true,
  loadDecision: async (id: string) => world.vault.get(id) || null,
  saveDecision: async (id: string, value: string) => {
    if (value) world.vault.set(id, value)
    else world.vault.delete(id)
    return true
  },
}))
vi.mock('../../../lib/ragDB', () => ({
  saveChunks: async () => {
    if (world.idbRefuses) throw new Error('UnknownError: Internal error opening backing store for indexedDB.open.')
  },
  deleteChunks: async () => {},
  loadChunks: async () => [],
}))

import { useChatStore } from '../../../stores/chatStore'
import { useCloudAuthStore } from '../../../stores/cloudAuthStore'
import { bindDocumentSource, documentRoomIdentity } from '../../../lib/memory-policy-session'
import { chunksKept, useRAGStore } from '../../../stores/ragStore'
import { __resetDocumentJournalForTests, installDocumentJournal, mergeDocumentJournal, pruneDocumentJournal } from '../document-journal'

const chunk = (documentId: string) => ({ id: `${documentId}-0`, documentId, content: 'text', embedding: [0.1], index: 0 })
const doc = (id: string) => ({ id, name: `${id}.txt`, type: 'txt' as const, size: 4, addedAt: 1, chunkCount: 1 })
const snapshot = () => JSON.parse(world.vault.get(documentRoomIdentity()!.key)!)

function read(id: string) {
  bindDocumentSource(id,documentRoomIdentity()!.key)
  useRAGStore.getState().addDocument('c1', doc(id))
  useRAGStore.getState().addChunks([chunk(id)])
  return chunksKept(id)
}

beforeEach(() => {
  vi.stubGlobal('crypto',webcrypto)
  __resetDocumentJournalForTests()
  localStorage.clear()
  world.file = JSON.stringify({ old: [chunk('old')], __memory_vectors__: { m1: { dim: 1 } } })
  world.writeFails = false
  world.vault = new Map()
  world.idbRefuses = true
  useRAGStore.setState({ documents: {}, pausedIndex: {}, chunks: [] })
  world.commands = []
  useCloudAuthStore.setState({status: 'signed-out', user: null})
  const id = useChatStore.getState().createConversation('synthetic-model', '')
  const c = useChatStore.getState().conversations.find(c => c.id === id)!
  useChatStore.setState({activeConversationId:'c1', conversations:[{...c, id:'c1', personaEnabled:false}]})
  installDocumentJournal()
})

afterEach(async () => {
  if (!world.dir) return
  const { readdir, rmdir } = await import('node:fs/promises')
  for (const name of await readdir(world.dir)) {
    if (!/^[a-f0-9]{64}\.json(?:\.tmp)?$/.test(name)) throw new Error('Unexpected fixture file')
    await rm(join(world.dir,name))
  }
  await rmdir(world.dir)
  world.dir = ''
})

describe('document journal (D-VW)', () => {
  it.each(['mixed', 'documents'])('keeps new passages and metadata independently of a %s snapshot', async kind => {
    if (kind === 'documents') world.file = JSON.stringify({old: [chunk('old')]})
    const original = world.file
    expect(await read('late')).toBe(true)
    expect(world.file).toBe(original)
    expect(world.commands).toEqual(['read_document_journal','replace_document_journal'])
    expect(snapshot().docs).toEqual([{meta: doc('late'), chunks: [chunk('late')]}])
    expect(JSON.stringify(snapshot())).not.toContain('__memory_vectors__')
  })
  it('preserves the last complete snapshot on interrupted write', async () => {
    expect(await read('old')).toBe(true)
    const before = snapshot()
    world.writeFails = true
    expect(await read('late')).toBe(false)
    expect(snapshot()).toEqual(before)
  })
  it('keeps a removal tombstone which prevents reinsertion', async () => {
    expect(await read('late')).toBe(true)
    useRAGStore.getState().removeDocument('c1','late')
    await pruneDocumentJournal()
    expect(snapshot().docs).toEqual([])
    expect(snapshot().deleted).toEqual(['late'])
    expect(await read('late')).toBe(false)
  })
  it.each(['malformed','owner mismatch','reserved memory','unsupported schema'])('refuses to overwrite %s', async kind => {
    const key = documentRoomIdentity()!.key
    const raw = kind === 'malformed' ? '{' : JSON.stringify({version:kind === 'unsupported schema' ? 2 : 1,
      scope:kind === 'owner mismatch' ? 'different-owner' : key, docs:[], deleted:[], ...(kind === 'reserved memory' ? {__memory_vectors__:{}} : {})})
    world.vault.set(key,raw)
    expect(await read('late')).toBe(false)
    expect(await mergeDocumentJournal()).toBe(0)
    expect(world.vault.get(key)).toBe(raw)
    expect(world.commands).not.toContain('replace_document_journal')
  })
  it('serializes two simultaneous document backups without losing the first', async () => {
    expect(await Promise.all([read('first'),read('during')])).toEqual([true,true])
    expect(snapshot().docs.map((d: {meta:{id:string}}) => d.meta.id)).toEqual(['first','during'])
  })
  it('restores a missing document with its actual passages without another native write', async () => {
    expect(await read('late')).toBe(true)
    __resetDocumentJournalForTests()
    useRAGStore.setState({documents:{},chunks:[]})
    installDocumentJournal()
    expect(await mergeDocumentJournal()).toBe(1)
    expect(useRAGStore.getState().documents.c1).toEqual([doc('late')])
    expect(useRAGStore.getState().getConversationChunks('c1')).toEqual([chunk('late')])
    expect(await mergeDocumentJournal()).toBe(0)
    expect(world.commands.filter(c => c==='replace_document_journal')).toHaveLength(1)
  })
  it('does not resurrect a document when the native tombstone write was interrupted', async () => {
    expect(await read('late')).toBe(true)
    world.writeFails = true
    useRAGStore.getState().removeDocument('c1','late')
    await pruneDocumentJournal()
    expect(snapshot().docs).toHaveLength(1)
    world.writeFails = false
    expect(await mergeDocumentJournal()).toBe(0)
    expect(snapshot().deleted).toEqual(['late'])
    expect(useRAGStore.getState().documents.c1).toEqual([])
  })
  it('cannot access another owner partition after an account change', async () => {
    expect(await read('late')).toBe(true)
    const count = world.commands.length
    useCloudAuthStore.setState({status:'probing'})
    expect(await mergeDocumentJournal()).toBe(0)
    expect(world.commands).toHaveLength(count)
  })
  it('rehearses restore from an isolated disk snapshot after an interrupted replacement', async () => {
    world.dir = await mkdtemp(join(tmpdir(),'lu-doc-journal-'))
    expect(await read('kept')).toBe(true)
    world.writeFails = true
    expect(await read('interrupted')).toBe(false)
    __resetDocumentJournalForTests()
    useRAGStore.setState({documents:{},chunks:[]})
    installDocumentJournal()
    expect(await mergeDocumentJournal()).toBe(1)
    expect(useRAGStore.getState().getConversationChunks('c1')).toEqual([chunk('kept')])
  })
  it('rejects recognisable credential fields before serialization', async () => {
    expect(bindDocumentSource('sample',documentRoomIdentity()!.key)).toBe(true)
    useRAGStore.getState().addDocument('c1',doc('sample'))
    useRAGStore.getState().addChunks([{...chunk('sample'),content:'Authorization: '+ 'synthetic-only'}])
    expect(await chunksKept('sample')).toBe(false)
    expect(world.vault.size).toBe(0)
  })
  it('backs up a successfully indexed new document in its own partition', async () => {
    world.idbRefuses = false
    expect(await read('fine')).toBe(true)
    expect(snapshot().docs[0]).toEqual({meta:doc('fine'), chunks:[chunk('fine')]})
    expect(world.commands).not.toContain('backup_rag_chunks')
  })
})
