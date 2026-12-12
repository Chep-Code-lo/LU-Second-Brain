// @vitest-environment jsdom
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { createSecondBrainClient } from '../../../lib/second-brain-client'

const context = vi.hoisted(() => ({ key: 'synthetic-ui-context', listeners: new Set<() => void>() }))
vi.mock('../../../lib/second-brain-lifecycle', () => ({
  secondBrainContext: () => ({ key: context.key, blocked: false, reason: '' }),
  watchSecondBrainContext: (listener: () => void) => { context.listeners.add(listener); return () => { context.listeners.delete(listener) } },
}))
import { SecondBrainPanel } from '../SecondBrainPanel'
const project = '11111111-1111-4111-8111-111111111111', selection = '22222222-2222-4222-8222-222222222222'
const doc = 'a'.repeat(64), chunk = 'b'.repeat(64), node = 'c'.repeat(64), ref = 'd'.repeat(64), edge = 'e'.repeat(64), other = 'f'.repeat(64)
const sourceText = '<script>synthetic document text must stay inert</script>'
const citation = { document: doc, name: 'synthetic.md', revision: 1, chunk, start: 0, end: sourceText.length, section: '', page: null, hash: chunk, text: sourceText, parser: 'native-utf8/1' }
function fixture(protectedInference = false, protectedNetworkBlocked = false) {
  let event: ((value?: unknown) => void) | undefined, reviewedSource = false, reviewedEdge = false, forgotten = false
  const deferred = new Map<string, () => Promise<unknown>>()
  const invoke = vi.fn(async (command: string, args: { request: Record<string, unknown> }) => {
    if (deferred.has(command)) return deferred.get(command)!()
    switch (command) {
      case 'second_brain_status': return { available: true, locked: true, reason: '', identityMode: 'local-device-only', profile: 'manual-first-c', scope: null, generation: null,
        capabilities: { manualCrud: true, review: true, lexicalSearch: true, semanticSearch: false, documents: true, graph: true, protectedInference, protectedNetworkBlocked } }
      case 'second_brain_unlock': return { lease: { token: 'native-library-opaque', generation: 1 }, scope: { project, label: 'Local Second Brain' }, expiresInMs: 900_000 }
      case 'second_brain_list': return []
      case 'second_brain_lock': return null
      case 'second_brain_projects': return [project]
      case 'second_brain_project_change': event?.({ throughGeneration: 1 }); return null
      case 'second_brain_documents': return { documents: forgotten ? [] : [{ id: doc, name: 'synthetic.md', revision: '1', mime: 'text/markdown', hash: doc, bytes: String(sourceText.length), parser: 'native-utf8/1', status: 'indexed', chunks: '1' }] }
      case 'second_brain_document': return { id: doc, name: 'synthetic.md', revision: '1', chunks: [citation], candidates: [[ref, node, 'Synthetic concept', 'concept', reviewedSource ? 'reviewed' : 'pending', reviewedSource ? '2' : '1', '0', String(sourceText.length)]] }
      case 'second_brain_document_select': return { selection_id: selection, name: 'synthetic.md', mime: 'text/markdown', bytes: sourceText.length, digest: doc, expires_in_ms: 120_000 }
      case 'second_brain_document_import': return doc
      case 'second_brain_document_change': if (args.request.action === 'delete') forgotten = true; return null
      case 'second_brain_document_search': return [citation]
      case 'second_brain_graph_search': return reviewedSource ? [[node, 'Synthetic concept', 'concept', 'source meaning', '2']] : []
      case 'second_brain_graph_node': return { id: node, label: 'Synthetic concept', kind: 'concept', sense: 'source meaning', revision: 2,
        sources: [{ document: doc, name: 'synthetic.md', occurrence: [0, sourceText.length], alias: '<script>inert graph source</script>' }],
        edges: [[edge, node, other, 'RELATED_TO', reviewedEdge ? 'reviewed' : 'pending', reviewedEdge ? '2' : '1', chunk, '']], verification: 'reviewed-evidence' }
      case 'second_brain_graph_change': {
        const action = args.request.action as { op: string }
        if (action.op === 'review-source') reviewedSource = true
        if (action.op === 'review-edge') reviewedEdge = true
        return node
      }
      case 'second_brain_graph_walk': return { nodes: [{ id: node, label: 'Synthetic concept', kind: 'concept', sense: 'source meaning', revision: 2 }],
        edges: [{ id: edge, src: node, dst: other, relation: 'RELATED_TO', revision: '2' }] }
      case 'second_brain_maintenance': return { memories: 2, documents: 1, chunks: 1 }
      default: throw new Error('Unexpected native library command')
    }
  })
  const client = createSecondBrainClient({ invoke, async listenInvalidated(fn) { event = fn; return () => { event = undefined } } }, () => context.key)
  return { client, invoke, invalidate() { event?.() }, defer(command: string, callback: () => Promise<unknown>) { deferred.set(command, callback) } }
}

test('a stopped protected turn clears the question and suppresses its late native answer', async () => {
  const f = fixture(true)
  let finish!: (reply: unknown) => void
  f.defer('second_brain_local_inference', () => new Promise(resolve => { finish = resolve }))
  render(<SecondBrainPanel client={f.client} />)
  await unlock()
  fireEvent.change(screen.getByLabelText('Search native document text'), { target: { value: 'Alpha' } })
  fireEvent.change(screen.getByLabelText('Question about the search results'), { target: { value: 'Describe Alpha' } })
  fireEvent.click(screen.getByRole('button', { name: 'Ask local model' }))
  const stop = await screen.findByRole('button', { name: 'Stop inference and lock workspace' })
  expect(f.invoke.mock.calls.find(([name]) => name === 'second_brain_local_inference')?.[1].request).toEqual({
    question: 'Describe Alpha', query: 'Alpha', model: 'qwen2.5-coder-7b-instruct-q4_k_m.gguf', lease: { token: 'native-library-opaque', generation: 1 },
  })
  fireEvent.click(stop)
  await waitFor(() => expect(f.client.session().unlocked).toBe(false))
  await act(async () => finish({ answer: 'late synthetic marker', sources: [] }))
  expect(screen.queryByText('late synthetic marker')).toBeNull()
  expect(screen.queryByDisplayValue('Describe Alpha')).toBeNull()
})
beforeEach(() => { context.key = 'synthetic-ui-context'; context.listeners.clear() })
afterEach(() => { cleanup(); vi.restoreAllMocks() })
async function unlock() {
  fireEvent.click(screen.getByRole('button', { name: 'Check native availability' }))
  await waitFor(() => expect((screen.getByRole('button', { name: 'Unlock with native approval' }) as HTMLButtonElement).disabled).toBe(false))
  fireEvent.click(screen.getByRole('button', { name: 'Unlock with native approval' }))
  await screen.findByText('Current native scope loaded. Pending records require review.')
}
async function openDoc() {
  fireEvent.click(screen.getByRole('button', { name: 'Refresh native documents' }))
  fireEvent.click(await screen.findByRole('button', { name: 'synthetic.md — revision 1 — indexed' }))
  await screen.findByRole('region', { name: 'Native document detail' })
}

test('the actual workspace exposes explicit native project actions without mount-time data reads or cloud ownership claims', async () => {
  const f = fixture(); render(<SecondBrainPanel client={f.client} />)
  expect(f.invoke).not.toHaveBeenCalled(); await unlock()
  expect(f.invoke.mock.calls.map(([name]) => name)).toEqual(['second_brain_status', 'second_brain_unlock', 'second_brain_list'])
  expect(screen.getByText(/does not establish LU or cloud project ownership/)).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Refresh native projects' }))
  await screen.findByRole('option', { name: project })
  fireEvent.change(screen.getByRole('combobox', { name: 'Native local project' }), { target: { value: project } })
  fireEvent.click(screen.getByRole('button', { name: 'Switch local project with native approval' }))
  await waitFor(() => expect(f.client.session().unlocked).toBe(false))
  expect(f.invoke.mock.calls.find(([name]) => name === 'second_brain_project_change')?.[1].request).toEqual({ lease: { token: 'native-library-opaque', generation: 1 }, op: 'switch', id: project })
  expect(f.invoke.mock.calls.filter(([name]) => name === 'second_brain_unlock')).toHaveLength(1)
  expect(screen.queryByRole('option', { name: project })).toBeNull()
})

test('native file selection and digest inspection precede a separate explicit import with selected revision CAS', async () => {
  const f = fixture(), view = render(<SecondBrainPanel client={f.client} />); await unlock(); await openDoc()
  fireEvent.click(screen.getByRole('button', { name: 'Select synthetic text with native picker' }))
  const selected = await screen.findByLabelText('Selected native document')
  expect(within(selected).getByText(`SHA-256: ${doc}`)).toBeTruthy()
  expect(f.invoke.mock.calls.some(([name]) => name === 'second_brain_document_import')).toBe(false)
  expect(screen.getByText(sourceText)).toBeTruthy(); expect(view.container.querySelector('script')).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'Confirm native document import' }))
  await waitFor(() => expect(f.invoke.mock.calls.some(([name]) => name === 'second_brain_document_import')).toBe(true))
  expect(f.invoke.mock.calls.find(([name]) => name === 'second_brain_document_import')?.[1].request).toEqual({ lease: { token: 'native-library-opaque', generation: 1 }, selection_id: selection, revision: 1 })
  expect(screen.getByText(/PDF\/DOCX ingestion remains unavailable/)).toBeTruthy()
  expect(screen.getByText(/Native file selection requires this isolated candidate to pass its native runtime gate; overall GUI isolation acceptance remains HOLD/)).toBeTruthy()
  expect(screen.queryByText(/native picker also stays unavailable while GUI isolation is HOLD/)).toBeNull()
})

test('document source review and graph relationship review are explicit revision-bound native changes', async () => {
  const f = fixture(), view = render(<SecondBrainPanel client={f.client} />); await unlock(); await openDoc()
  fireEvent.click(screen.getByRole('button', { name: 'Confirm source occurrence Synthetic concept' }))
  const nodeButton = await screen.findByRole('button', { name: 'Synthetic concept — concept' }); fireEvent.click(nodeButton)
  const evidence = await screen.findByRole('region', { name: 'Native graph evidence' })
  expect(evidence.textContent).toContain('<script>inert graph source</script>'); expect(view.container.querySelector('script')).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: `Confirm relationship ${edge}` }))
  await waitFor(() => expect(f.invoke.mock.calls.filter(([name]) => name === 'second_brain_graph_change')).toHaveLength(2))
  expect(f.invoke.mock.calls.filter(([name]) => name === 'second_brain_graph_change').map(([, args]) => args.request.action)).toEqual([
    { op: 'review-source', id: ref, revision: 1, accept: true }, { op: 'review-edge', id: edge, revision: 1, accept: true },
  ])
  fireEvent.click(await screen.findByRole('button', { name: 'Synthetic concept — concept' }))
  fireEvent.click(await screen.findByRole('button', { name: 'Traverse reviewed relationships' }))
  expect(await screen.findByRole('region', { name: 'Reviewed native graph traversal' })).toHaveProperty('textContent', expect.stringContaining('1 nodes; 1 reviewed relations.'))
})

test('document forget requires two gestures and clears the displayed document and derived graph views', async () => {
  const f = fixture(); render(<SecondBrainPanel client={f.client} />); await unlock(); await openDoc()
  fireEvent.click(screen.getByRole('button', { name: 'Forget selected document' }))
  expect(f.invoke.mock.calls.some(([name]) => name === 'second_brain_document_change')).toBe(false)
  fireEvent.click(screen.getByRole('button', { name: 'Confirm forget document' }))
  await waitFor(() => expect(screen.queryByRole('region', { name: 'Native document detail' })).toBeNull())
  expect(f.invoke.mock.calls.find(([name]) => name === 'second_brain_document_change')?.[1].request).toMatchObject({ id: doc, revision: 1, action: 'delete' })
  expect(screen.queryByText(sourceText)).toBeNull()
})

test('late graph evidence cannot reappear after a context lock, including A-B-A', async () => {
  const f = fixture(); render(<SecondBrainPanel client={f.client} />); await unlock(); await openDoc()
  fireEvent.click(screen.getByRole('button', { name: 'Confirm source occurrence Synthetic concept' }))
  const button = await screen.findByRole('button', { name: 'Synthetic concept — concept' })
  let finish!: (value: unknown) => void
  f.defer('second_brain_graph_node', () => new Promise(resolve => { finish = resolve }))
  fireEvent.click(button); await waitFor(() => expect(finish).toBeTypeOf('function'))
  context.key = 'synthetic-context-b'; context.listeners.forEach(fn => fn())
  context.key = 'synthetic-ui-context'; context.listeners.forEach(fn => fn())
  finish({ id: node, label: 'STALE_GRAPH_SECRET', kind: 'concept', sense: '', revision: 1, sources: [], edges: [], verification: 'reviewed-evidence' })
  await waitFor(() => expect(f.client.session().unlocked).toBe(false))
  expect(screen.queryByText('STALE_GRAPH_SECRET')).toBeNull(); expect(screen.queryByText(sourceText)).toBeNull()
})

test('revocation discards a traversal reply already in flight', async () => {
  const f = fixture()
  render(<SecondBrainPanel client={f.client} />)
  await unlock()
  await openDoc()
  fireEvent.click(screen.getByRole('button', { name: 'Confirm source occurrence Synthetic concept' }))
  fireEvent.click(await screen.findByRole('button', { name: 'Synthetic concept — concept' }))

  let finish!: (value: unknown) => void
  f.defer('second_brain_graph_walk', () => new Promise(resolve => { finish = resolve }))
  fireEvent.click(await screen.findByRole('button', { name: 'Traverse reviewed relationships' }))
  await waitFor(() => expect(finish).toBeTypeOf('function'))
  const walks = f.invoke.mock.calls.filter(([command]) => command === 'second_brain_graph_walk')
  expect(walks).toHaveLength(1)
  expect(walks[0][1].request).toMatchObject({ id: node, lease: { generation: 1 } })

  await act(async () => { f.invalidate() })
  expect(f.client.session().unlocked).toBe(false)
  await act(async () => {
    finish({ nodes: [{ id: node, label: 'Revoked traversal marker', kind: 'concept', sense: '', revision: 2 }], edges: [] })
  })
  expect(screen.queryByRole('region', { name: 'Reviewed native graph traversal' })).toBeNull()
  expect(screen.queryByText(/Revoked traversal marker/)).toBeNull()
  expect(f.client.session().unlocked).toBe(false)
})

test('manual local index maintenance performs one native command and no model or provider request', async () => {
  const f = fixture(), fetcher = vi.spyOn(globalThis, 'fetch'); render(<SecondBrainPanel client={f.client} />); await unlock()
  expect(f.invoke.mock.calls.some(([name]) => name === 'second_brain_maintenance')).toBe(false)
  fireEvent.click(screen.getByRole('button', { name: 'Rebuild local search indexes' }))
  expect(await screen.findByText(/Local search indexes rebuilt for 2 memories, 1 documents and 1 chunks/)).toBeTruthy()
  expect(f.invoke.mock.calls.filter(([name]) => name === 'second_brain_maintenance')).toHaveLength(1)
  expect(fetcher).not.toHaveBeenCalled(); expect(screen.getByText(/Semantic search is unavailable/)).toBeTruthy()
})

test('protected preview renders inert excerpts and clears them on revocation', async () => {
  const f = fixture()
  const fetcher = vi.spyOn(globalThis, 'fetch')
  f.defer('second_brain_context_preview', async () => [
    { kind: 'document', source: doc, revision: 1, chunk, hash: chunk, start: 0, excerpt: sourceText },
    { kind: 'relation', source: edge, revision: 2, document: doc, document_revision: 1, chunk, hash: chunk, start: 0, excerpt: 'Synthetic reviewed relation' },
  ])
  const view = render(<SecondBrainPanel client={f.client} />)
  await unlock()
  fireEvent.change(screen.getByLabelText('Search native document text'), { target: { value: 'synthetic' } })
  fireEvent.click(screen.getByRole('button', { name: 'Preview memory, document and graph sources' }))
  await screen.findByText(sourceText)
  expect(screen.getByText('Synthetic reviewed relation')).toBeTruthy()
  expect(view.container.querySelector('script')).toBeNull()
  await act(async () => { f.invalidate() })
  expect(screen.queryByText(sourceText)).toBeNull()
  expect(screen.queryByText('Synthetic reviewed relation')).toBeNull()
  expect(fetcher).not.toHaveBeenCalled()
})

test('resumes an encrypted turn by native identifiers and submits only its answer ID for review', async () => {
  const f = fixture(true)
  const next = '33333333-3333-4333-8333-333333333333'
  f.defer('second_brain_conversations', async () => [[project, '1', '1700000000000']])
  f.defer('second_brain_transcript', async () => [{id:selection,sequence:1,question:'Earlier synthetic question',answer:'Earlier synthetic answer',sources:[]}])
  f.defer('second_brain_local_inference', async () => ({conversation:project,turn:next,answer:'Continued synthetic answer',sources:[]}))
  f.defer('second_brain_suggest_turn', async () => next)
  const writes = vi.spyOn(Storage.prototype, 'setItem')
  const network = vi.spyOn(globalThis, 'fetch')
  render(<SecondBrainPanel client={f.client} />)
  await unlock()
  fireEvent.click(screen.getByRole('button', {name:'Show saved conversations'}))
  fireEvent.click(await screen.findByRole('button', {name:/1 turns/}))
  await screen.findByText('Earlier synthetic answer')
  fireEvent.change(screen.getByLabelText('Question about the search results'), {target:{value:'Continue from history'}})
  fireEvent.click(screen.getByRole('button', {name:'Ask local model'}))
  const turn = await screen.findByRole('article', {name:'Saved turn 2'})
  expect(within(turn).getByText('Continued synthetic answer')).toBeTruthy()
  expect(f.invoke.mock.calls.find(([cmd])=>cmd==='second_brain_local_inference')?.[1].request).toMatchObject({conversation:project,parent:selection,query:''})
  fireEvent.click(within(turn).getByRole('button',{name:'Send this answer to memory review'}))
  await screen.findByText(/Pending model suggestion saved/)
  expect(f.invoke.mock.calls.find(([cmd])=>cmd==='second_brain_suggest_turn')?.[1].request).toEqual({lease:{token:'native-library-opaque',generation:1},id:next})
  expect(f.invoke.mock.calls.some(([cmd])=>cmd==='second_brain_review')).toBe(false)
  expect(writes).not.toHaveBeenCalled()
  expect(network).not.toHaveBeenCalled()
})

test('blocked Windows network policy disables inference while encrypted history stays accessible', async () => {
  const f=fixture(true,true)
  f.defer('second_brain_conversations',async()=>[])
  render(<SecondBrainPanel client={f.client} />)
  await unlock()
  fireEvent.change(screen.getByLabelText('Question about the search results'),{target:{value:'synthetic question'}})
  expect((screen.getByRole('button',{name:'Ask local model'}) as HTMLButtonElement).disabled).toBe(true)
  fireEvent.click(screen.getByRole('button',{name:'Show saved conversations'}))
  await waitFor(()=>expect(f.invoke.mock.calls.some(([name])=>name==='second_brain_conversations')).toBe(true))
  expect(f.invoke.mock.calls.some(([name])=>name==='second_brain_local_inference')).toBe(false)
})
