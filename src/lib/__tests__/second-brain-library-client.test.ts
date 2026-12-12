import { afterEach, expect, test, vi } from 'vitest'
import { createSecondBrainClient, type BrainTransport } from '../second-brain-client'

const project = '11111111-1111-4111-8111-111111111111', selection = '22222222-2222-4222-8222-222222222222'
const doc = 'a'.repeat(64), chunk = 'b'.repeat(64), node = 'c'.repeat(64), ref = 'd'.repeat(64), edge = 'e'.repeat(64), other = 'f'.repeat(64)
const citation = { document: doc, name: 'synthetic.md', revision: 1, chunk, start: 0, end: 15, section: '', page: null, hash: chunk, text: 'Synthetic text.', parser: 'native-utf8/1' }
const document = { id: doc, name: 'synthetic.md', revision: '1', mime: 'text/markdown', hash: doc, bytes: '15', parser: 'native-utf8/1', status: 'indexed', chunks: '1' }
const detail = { id: doc, name: 'synthetic.md', revision: '1', chunks: [citation], candidates: [[ref, node, 'Synthetic concept', 'concept', 'pending', '1', '0', '15']] }
const graphNode = { id: node, label: 'Synthetic concept', kind: 'concept', sense: 'source text', revision: 1, sources: [{ document: doc, occurrence: [0, 15], alias: '' }], edges: [[edge, node, other, 'RELATED_TO', 'pending', '1', chunk, '']], verification: 'reviewed-evidence' }
const selected = { selection_id: selection, name: 'synthetic.md', mime: 'text/markdown', bytes: 15, digest: doc, expires_in_ms: 120_000 }
const clients: ReturnType<typeof createSecondBrainClient>[] = []
function fixture(override?: BrainTransport['invoke']) {
  let event: ((value?: unknown) => void) | undefined, generation = 0
  const invoke = vi.fn<BrainTransport['invoke']>(async (command, args) => {
    if (command === 'second_brain_unlock') return { lease: { token: 'native-opaque', generation: ++generation }, scope: { project, label: 'Local Second Brain' }, expiresInMs: 900_000 }
    if (command === 'second_brain_lock') return null
    if (override) return override(command, args)
    switch (command) {
      case 'second_brain_status': return { available: true, locked: true, reason: '', identityMode: 'local-device-only', profile: 'manual-first-c', scope: null, generation: null,
        capabilities: { manualCrud: true, review: true, lexicalSearch: true, semanticSearch: false, documents: true, graph: true } }
      case 'second_brain_projects': return [project]
      case 'second_brain_project_change': return null
      case 'second_brain_documents': return { documents: [document] }
      case 'second_brain_document': return detail
      case 'second_brain_document_select': return selected
      case 'second_brain_document_import': return doc
      case 'second_brain_document_change': return null
      case 'second_brain_document_search': return [citation]
      case 'second_brain_graph_search': return [[node, 'Synthetic concept', 'concept', 'source text', '1']]
      case 'second_brain_graph_node': return graphNode
      case 'second_brain_graph_walk': return { nodes: [graphNode], edges: [{ id: edge, src: node, dst: other, relation: 'RELATED_TO', revision: '2' }] }
      case 'second_brain_graph_change': return node
      case 'second_brain_maintenance': return { memories: 2, documents: 1, chunks: 1 }
      default: throw new Error('Unexpected synthetic command')
    }
  })
  const client = createSecondBrainClient({ invoke, async listenInvalidated(fn) { event = fn; return () => { event = undefined } } }, () => 'synthetic-boundary')
  clients.push(client)
  return { client, invoke, invalidate(value?: unknown) { event?.(value) } }
}
afterEach(() => { clients.splice(0).forEach(client => client.dispose()); vi.restoreAllMocks() })

test('graph changes invalidate an in-flight context preview under the same grant', async () => {
  let finish!: (value: unknown) => void
  const f = fixture(async command => {
    if (command === 'second_brain_graph_change') return edge
    return new Promise(resolve => { finish = resolve })
  })
  await f.client.unlock()
  const pending = f.client.contextPreview('Synthetic')
  await f.client.changeGraph({ op: 'review-edge', id: edge, revision: 1, accept: false })
  finish([])
  await expect(pending).rejects.toThrow('Unlock again')
  expect(f.client.session().unlocked).toBe(true)
})

test('native documents and graph capability flags are accepted without requesting data at construction', async () => {
  const f = fixture(); expect(f.invoke).not.toHaveBeenCalled()
  expect((await f.client.check()).capabilities).toMatchObject({ documents: true, graph: true, semanticSearch: false })
  expect(f.invoke.mock.calls.map(([name]) => name)).toEqual(['second_brain_status'])
  await expect(f.client.documents()).rejects.toThrow('Unlock again')
  expect(f.invoke.mock.calls.some(([name]) => name === 'second_brain_documents')).toBe(false)
})

test('explicit native project document graph and maintenance calls carry only the issued lease and bounded action inputs', async () => {
  const f = fixture(); const fetcher = vi.spyOn(globalThis, 'fetch')
  await f.client.unlock(); expect(await f.client.projects()).toEqual([project])
  expect((await f.client.documents())[0]).toMatchObject({ id: doc, revision: 1, bytes: 15 })
  expect((await f.client.document(doc, 1)).candidates[0]).toMatchObject({ id: ref, revision: 1 })
  expect((await f.client.selectDocument()).selectionId).toBe(selection)
  expect(await f.client.importDocument(selection, 1)).toBe(doc)
  await f.client.changeDocument(doc, 1, 'reindex'); expect((await f.client.searchDocuments('synthetic'))[0].text).toBe(citation.text)
  expect((await f.client.searchGraph('Synthetic'))[0].revision).toBe(1)
  expect((await f.client.graphNode(node)).edges[0]).toMatchObject({ id: edge, state: 'pending' })
  expect((await f.client.walkGraph(node)).edges[0].revision).toBe(2)
  await f.client.changeGraph({ op: 'review-source', id: ref, revision: 1, accept: true })
  expect(await f.client.maintenance()).toEqual({ memories: 2, documents: 1, chunks: 1 })
  for (const [command, args] of f.invoke.mock.calls.filter(([name]) => name !== 'second_brain_unlock')) {
    expect(command.startsWith('second_brain_')).toBe(true)
    expect(args.request.lease).toEqual({ token: 'native-opaque', generation: 1 })
    for (const key of ['owner', 'ownerId', 'partition', 'scope', 'path', 'destination', 'provider', 'model', 'approved']) expect(args.request).not.toHaveProperty(key)
  }
  expect(f.invoke.mock.calls.find(([name]) => name === 'second_brain_document_import')?.[1].request).toEqual({ lease: { token: 'native-opaque', generation: 1 }, selection_id: selection, revision: 1 })
  expect(fetcher).not.toHaveBeenCalled()
})

test.each([
  ['projects', () => ['renderer-project']],
  ['projects', () => [project, project]],
  ['documents', () => ({ documents: [{ ...document, revision: '9007199254740992' }] })],
  ['documents', () => ({ documents: Array(65).fill(document) })],
  ['selectDocument', () => ({ ...selected, mime: 'application/pdf' })],
  ['selectDocument', () => ({ ...selected, bytes: 131_073 })],
  ['selectDocument', () => ({ ...selected, selection_id: '../path' })],
  ['searchGraph', () => [[node, 'Incomplete']]],
  ['graphNode', () => ({ ...graphNode, sources: Array(9).fill({ document: doc }) })],
  ['walkGraph', () => ({ nodes: Array(65).fill(graphNode), edges: [] })],
  ['maintenance', () => ({ memories: -1, documents: 1, chunks: 1 })],
] as const)('malformed or over-limit %s replies clear the native session', async (method, value) => {
  const f = fixture(async () => value()); await f.client.unlock()
  const pending = method === 'searchGraph' ? f.client.searchGraph('query') : method === 'graphNode' ? f.client.graphNode(node)
    : method === 'walkGraph' ? f.client.walkGraph(node) : f.client[method]()
  await expect(pending).rejects.toThrow('Unlock again'); expect(f.client.session().unlocked).toBe(false)
})

test.each(['documents', 'selectDocument', 'graphNode'] as const)('late %s results cannot cross native invalidation', async method => {
  let complete!: (value: unknown) => void
  const f = fixture(async () => new Promise(resolve => { complete = resolve })); await f.client.unlock()
  const pending = method === 'graphNode' ? f.client.graphNode(node) : f.client[method]()
  f.invalidate(); complete(method === 'documents' ? { documents: [document] } : method === 'selectDocument' ? selected : graphNode)
  await expect(pending).rejects.toThrow('Unlock again'); expect(f.client.session().unlocked).toBe(false)
})

test('project transition clears the old lease before dispatch and never unlocks or reads the new scope implicitly', async () => {
  let finish!: (value: unknown) => void
  const f = fixture(async () => new Promise(resolve => { finish = resolve })); await f.client.unlock()
  const pending = f.client.changeProject('switch', project)
  expect(f.client.session()).toMatchObject({ unlocked: false, scope: null })
  f.invalidate({ throughGeneration: 1 }); finish(null); await pending
  expect(f.invoke.mock.calls.map(([name]) => name)).toEqual(['second_brain_unlock', 'second_brain_project_change'])
  expect(f.invoke.mock.calls[1][1].request).toEqual({ lease: { token: 'native-opaque', generation: 1 }, op: 'switch', id: project })
})

test('an old project completion and invalidation cannot revoke a newer explicit unlock', async () => {
  let finish!: (value: unknown) => void
  const f = fixture(async () => new Promise(resolve => { finish = resolve })); await f.client.unlock()
  const pending = f.client.changeProject('create'); await f.client.unlock()
  f.invalidate({ throughGeneration: 1 }); finish(null)
  await expect(pending).rejects.toThrow('Unlock again')
  expect(f.client.session().unlocked).toBe(true)
  expect(f.invoke.mock.calls.some(([name]) => name === 'second_brain_lock')).toBe(false)
})
