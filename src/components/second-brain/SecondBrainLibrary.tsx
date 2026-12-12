import { useEffect, useState } from 'react'
import type { DocumentDetail, DocumentCitation, GraphNode, GraphSummary, GraphWalk, NativeDocument, NativeGraphAction, NativeSelection, SecondBrainClient } from '../../lib/second-brain-client'

interface Props {
  client: SecondBrainClient; enabled: boolean; documents: boolean; graph: boolean; inference?: boolean; networkBlocked?: boolean
  run(operation: () => Promise<void>): Promise<void>
  protect<T>(pending: Promise<T>): Promise<T>
}
const button = 'rounded border border-gray-300 px-2 py-1 text-xs disabled:opacity-40 dark:border-white/20'
const field = 'w-full rounded border border-gray-300 bg-transparent p-2 text-sm dark:border-white/20'

/** Explicit local repository views. No provider, prompt injection, filesystem
 * path, HTML execution, persisted protected state, or mount-time retrieval. */
export function SecondBrainLibrary({ client, enabled, documents, graph, inference, networkBlocked, run, protect }: Props) {
  const [question, setQuestion] = useState('')
  const [conversation, setConversation] = useState('')
  const [catalog, setCatalog] = useState<Awaited<ReturnType<SecondBrainClient['conversations']>>>([])
  const [turns, setTurns] = useState<Awaited<ReturnType<SecondBrainClient['transcript']>>>([])
  const [task, setTask] = useState('')
  const lastTurn = turns.at(-1)
  const resetConversation = () => { setTurns([]); setConversation(''); setQuestion(''); setPreview([]); setConfirm('') }
  const [asking, setAsking] = useState(false)
  const [projects, setProjects] = useState<string[]>([]), [project, setProject] = useState('')
  const [docs, setDocs] = useState<NativeDocument[]>([]), [detail, setDetail] = useState<DocumentDetail | null>(null)
  const [selection, setSelection] = useState<NativeSelection | null>(null), [selectedAt, setSelectedAt] = useState(0)
  const [docQuery, setDocQuery] = useState(''), [hits, setHits] = useState<DocumentCitation[]>([])
  const [preview, setPreview] = useState<Awaited<ReturnType<SecondBrainClient['contextPreview']>>>([])
  const [graphQuery, setGraphQuery] = useState(''), [nodes, setNodes] = useState<GraphSummary[]>([])
  const [node, setNode] = useState<GraphNode | null>(null), [walk, setWalk] = useState<GraphWalk | null>(null)
  const [confirm, setConfirm] = useState(''), [notice, setNotice] = useState('Use an explicit refresh to read this native scope.')
  useEffect(() => client.subscribe(() => {
    resetConversation(); setCatalog([]); setTask('')
    if (client.session().unlocked) return
    setProjects([]); setProject(''); setDocs([]); setDetail(null); setSelection(null); setSelectedAt(0)
    setDocQuery(''); setHits([]); setGraphQuery(''); setNodes([]); setNode(null); setWalk(null); setConfirm('')
    setNotice('Locked or changed native scope. Document, graph and selected-file results were cleared.')
  }), [client])
  const loadDocs = async () => { setDocs(await protect(client.documents())); setDetail(null); setHits([]); setNodes([]); setNode(null); setWalk(null); setConfirm('') }
  const openDocument = async (doc: NativeDocument) => { setDetail(await protect(client.document(doc.id, doc.revision))); setConfirm('') }
  const graphAction = async (action: NativeGraphAction) => {
    await protect(client.changeGraph(action)); setConfirm(''); setWalk(null)
    if (detail) setDetail(await protect(client.document(detail.id, detail.revision)))
    setNodes(await protect(client.searchGraph(graphQuery)))
    // A rejected/forgotten source can withdraw a node. Clear the old evidence
    // and require explicit re-selection from the newly authorized result set.
    setNode(null)
    setNotice('Native graph change saved with revision and source checks. Review remains explicit.')
  }
  const destroy = (key: string, operation: () => Promise<void>) => {
    if (confirm !== key) { setConfirm(key); return }
    void run(operation)
  }
  return <section aria-label="Native documents and graph" className="space-y-3 border-t pt-2">
    <h4 className="font-medium">Document Library and Knowledge Graph</h4>
    {!documents && !graph ? <p>Unavailable for this local-profile adapter. Selected-file parser isolation and room-free graph authorization are not accepted; no legacy fixture library is exposed as a production feature.</p> : <>
      <p>These are encrypted native local projects. A UUID selected here does not establish LU or cloud project ownership. Every operation is authorized again by the native host.</p>
      <p role="status">{notice}</p>
      <button className={button} disabled={!enabled} onClick={() => void run(async () => {
        const result = await protect(client.maintenance()); setHits([]); setNodes([]); setNode(null); setWalk(null)
        setNotice(`Local search indexes rebuilt for ${result.memories} memories, ${result.documents} documents and ${result.chunks} chunks. No model, automatic review or graph inference ran.`)
      })}>Rebuild local search indexes</button>
      <fieldset disabled={!enabled} className="space-y-2"><legend className="font-medium">Native local projects</legend>
        <button className={button} onClick={() => void run(async () => { setProjects(await protect(client.projects())); setProject('') })}>Refresh native projects</button>
        <label className="block">Approved local project<select className={field} aria-label="Native local project" value={project} onChange={e => { setProject(e.target.value); setConfirm('') }}>
          <option value="">Select a native project</option>{projects.map(id => <option key={id} value={id}>{id}</option>)}
        </select></label>
        <div className="flex flex-wrap gap-2">
          <button className={button} onClick={() => void run(() => client.changeProject('create'))}>Create local project with native approval</button>
          <button className={button} disabled={!project} onClick={() => void run(() => client.changeProject('switch', project))}>Switch local project with native approval</button>
          <button className={button} disabled={!project} onClick={() => destroy('project', () => client.changeProject('delete', project))}>
            {confirm === 'project' ? 'Confirm project deletion with native approval' : 'Delete selected local project'}</button>
        </div>
        <p>Project creation, switching or deletion requires separate native approval and ends locked. Deletion permanently revokes access to that project and its old snapshots. Unlock separately afterward.</p>
      </fieldset>
      {documents && <fieldset disabled={!enabled} className="space-y-2"><legend className="font-medium">Native Document Library</legend>
        <p>Only explicitly selected synthetic UTF-8 TXT, Markdown or Rust files are supported. PDF/DOCX ingestion remains unavailable without OS parser isolation. Native file selection requires this isolated candidate to pass its native runtime gate; overall GUI isolation acceptance remains HOLD.</p>
        <div className="flex flex-wrap gap-2">
          <button className={button} onClick={() => void run(loadDocs)}>Refresh native documents</button>
          <button className={button} onClick={() => void run(async () => { setSelection(await protect(client.selectDocument())); setSelectedAt(Date.now()); setNotice('Native file selected. Inspect its name, size and digest before explicit import; the one-use receipt expires.') })}>Select synthetic text with native picker</button>
        </div>
        {selection && <div aria-label="Selected native document" className="space-y-1">
          <p>{selection.name} — {selection.mime} — {selection.bytes} bytes</p><p className="break-all">SHA-256: {selection.digest}</p>
          <p>Receipt lifetime: {Math.ceil(selection.expiresInMs / 1000)} seconds. Replacing an existing document uses its currently selected revision; select the matching document first.</p>
          <button className={button} onClick={() => void run(async () => {
            if (Date.now() >= selectedAt + selection.expiresInMs) { setSelection(null); setNotice('Selected-file receipt expired. Select again.'); return }
            const revision = detail?.name === selection.name ? detail.revision : 0
            await protect(client.importDocument(selection.selectionId, revision)); setSelection(null); await loadDocs()
            setNotice('Selected document imported by the native repository. Source occurrences remain pending review.')
          })}>Confirm native document import</button>
        </div>}
        <ul aria-label="Native document list">{docs.map(doc => <li key={doc.id}>
          <button className="text-left underline" disabled={doc.status === 'archived'} onClick={() => void run(() => openDocument(doc))}>{doc.name} — revision {doc.revision} — {doc.status}</button>
          <span> ({doc.bytes} bytes, {doc.chunks} chunks; {doc.parser})</span>
        </li>)}</ul>
        <div className="flex gap-2"><input className={field} aria-label="Search native document text" maxLength={256} value={docQuery} onChange={e => setDocQuery(e.target.value)} />
          <button className={button} disabled={!docQuery.trim()} onClick={() => void run(async () => { setHits(await protect(client.searchDocuments(docQuery))); setNotice('Explicit lexical document results. No semantic model or provider was used.') })}>Search native documents</button></div>
        <button className={button} disabled={!docQuery.trim()} onClick={() => void run(async () => {
          setPreview([])
          const items = await protect(client.contextPreview(docQuery))
          setPreview(items)
          setNotice(items.length ? 'Protected source preview. No model received these excerpts.' : 'No eligible sources matched.')
        })}>Preview memory, document and graph sources</button>
        {inference && <section aria-label="Protected local chat" className="space-y-2">
          <h4 className="font-medium">Protected Local Chat</h4>
          <p>Completed turns are saved in this encrypted project. Tools are disabled here. Ordinary chat history and export use a separate store.</p>
          <button className={button} onClick={() => void run(async () => setCatalog(await protect(client.conversations())))}>Show saved conversations</button>
          {catalog.map(item => <button key={item.id} className={button} onClick={() => void run(async () => {
            const saved = await protect(client.transcript(item.id)); resetConversation(); setConversation(item.id); setTurns(saved)
          })}>{new Date(item.stamp).toLocaleString()} / {item.count} turns / {item.id.slice(0, 8)}</button>)}
          {conversation && <div><button className={button} onClick={resetConversation}>New conversation</button>
            <button className={button} onClick={() => destroy('conversation', async () => { await protect(client.forgetConversation(conversation)); resetConversation(); setCatalog([]) })}>
              {confirm === 'conversation' ? 'Confirm forget conversation and derived memories' : 'Forget conversation'}</button></div>}
          {turns.map(turn => <article key={turn.id} aria-label={`Saved turn ${turn.sequence}`}>
            <p>{turn.question}</p><pre aria-label="Protected answer" className="whitespace-pre-wrap">{turn.answer}</pre>
            <details><summary>Sources ({turn.sources.length})</summary>{turn.sources.map(item => <p key={item.source+item.citation}>{item.kind} {item.source} (revision {item.revision}) {item.citation} {item.excerpt}</p>)}</details>
            <button className={button} onClick={() => void run(async () => {
              await protect(client.suggestTurn(turn.id)); setNotice('Pending model suggestion saved. Refresh memories to edit, confirm or forget it.')
            })}>Send this answer to memory review</button>
          </article>)}
          <label className="block">Task<select className={field} value={task} onChange={e => setTask(e.target.value)}>
            <option value="">Ask a question</option>
            <option value="Summarize the supplied project evidence, distinguishing facts and uncertainties.">Project summary</option>
            <option value="Find overlapping claims in the supplied evidence. Suggest a merged memory and identify the original sources.">Suggest duplicate merges</option>
            <option value="Identify potentially outdated or conflicting claims and propose memory updates for review.">Suggest memory updates</option>
          </select></label>
          {task && <p>Enter a source search above, or leave it empty to analyze up to six recently updated, reviewed memories.</p>}
          <label className="block">Local model<select className={field} aria-label="Protected local model"><option>Qwen2.5 Coder 7B Instruct Q4_K_M</option></select></label>
          <label className="block">Question about the search results<textarea className={field} maxLength={2048} value={question} onChange={e => setQuestion(e.target.value)} /></label>
          {networkBlocked && <p role="status">Local inference is unavailable because Windows network filtering could not be verified. Saved conversations remain accessible with project approval.</p>}
          <button className={button} disabled={networkBlocked || (!question.trim() && !task)} onClick={() => void run(async () => {
            setAsking(true); setPreview([]);
            try {
              const prompt = [task, question.trim()].filter(Boolean).join('\n')
              const reply = await protect(client.localInference(docQuery, prompt, 'qwen2.5-coder-7b-instruct-q4_k_m.gguf',
                lastTurn ? { conversation, parent:lastTurn.id } : undefined, !!task))
              setConversation(reply.conversation); setQuestion(''); setCatalog([])
              setTurns([...turns, {id:reply.turn, sequence:turns.length+1, question:prompt, answer:reply.answer, sources:reply.sources}])
              setPreview(reply.sources)
            } finally { setAsking(false) }
          })}>Ask local model</button>

        </section>}
        {preview.map(item => <div key={item.kind + item.source + item.citation}>
          <p>{item.kind} {item.source} (revision {item.revision}) {item.citation}</p><pre className="whitespace-pre-wrap">{item.excerpt}</pre>
        </div>)}
        {!!hits.length && <ul aria-label="Native document search results">{hits.map(hit => <li key={hit.chunk}><p>{hit.name}, revision {hit.revision}, bytes {hit.start}–{hit.end}, digest {hit.hash}</p><pre className="whitespace-pre-wrap">{hit.text}</pre></li>)}</ul>}
        {detail && <section aria-label="Native document detail" className="space-y-2"><h5>{detail.name} — revision {detail.revision}</h5>
          <p>Document assertions are source material, not verified facts. Review source occurrences explicitly.</p>
          {detail.chunks.map(chunk => <div key={chunk.chunk}><p>{chunk.parser}; bytes {chunk.start}–{chunk.end}; digest {chunk.hash}</p><pre className="whitespace-pre-wrap">{chunk.text}</pre></div>)}
          <ul aria-label="Pending document source occurrences">{detail.candidates.map(candidate => <li key={candidate.id}>
            {candidate.label} — {candidate.kind} — {candidate.state} — source bytes {candidate.start}–{candidate.end}
            {candidate.state === 'pending' && <><button className={button} onClick={() => void run(() => graphAction({ op: 'review-source', id: candidate.id, revision: candidate.revision, accept: true }))}>Confirm source occurrence {candidate.label}</button>
              <button className={button} onClick={() => void run(() => graphAction({ op: 'review-source', id: candidate.id, revision: candidate.revision, accept: false }))}>Reject source occurrence {candidate.label}</button></>}
          </li>)}</ul>
          <div className="flex flex-wrap gap-2">
            <button className={button} onClick={() => void run(() => graphAction({ op: 'from-document', id: detail.id, revision: detail.revision }))}>Propose source-backed relationships</button>
            <button className={button} onClick={() => void run(async () => { await protect(client.changeDocument(detail.id, detail.revision, 'reindex')); await loadDocs(); setNotice('Native lexical document index rebuilt.') })}>Reindex selected document</button>
            <button className={button} onClick={() => destroy('archive-document', async () => { await protect(client.changeDocument(detail.id, detail.revision, 'archive')); await loadDocs(); setNotice('Document archived; active chunks and derived links withdrawn.') })}>{confirm === 'archive-document' ? 'Confirm archive document' : 'Archive selected document'}</button>
            <button className={button} onClick={() => destroy('delete-document', async () => { await protect(client.changeDocument(detail.id, detail.revision, 'delete')); await loadDocs(); setNotice('Document forgotten; native tombstones prevent automatic resurrection.') })}>{confirm === 'delete-document' ? 'Confirm forget document' : 'Forget selected document'}</button>
          </div>
        </section>}
      </fieldset>}
      {asking && <button className={button} onClick={() => void client.lock()}>Stop inference and lock workspace</button>}
      {graph && <fieldset disabled={!enabled} className="space-y-2"><legend className="font-medium">Native Knowledge Graph</legend>
        <p>Only source-reviewed nodes and explicitly reviewed relations are traversed. This view performs no learning, inference or automatic chat injection.</p>
        <div className="flex gap-2"><input className={field} aria-label="Search native graph" maxLength={256} value={graphQuery} onChange={e => setGraphQuery(e.target.value)} />
          <button className={button} onClick={() => void run(async () => { setNodes(await protect(client.searchGraph(graphQuery))); setNode(null); setWalk(null); setConfirm('') })}>Search native graph</button></div>
        <ul aria-label="Native graph nodes">{nodes.map(item => <li key={item.id}><button className="underline" onClick={() => void run(async () => { setNode(await protect(client.graphNode(item.id))); setWalk(null); setConfirm('') })}>{item.label} — {item.kind}</button></li>)}</ul>
        {node && <section aria-label="Native graph evidence" className="space-y-2"><h5>{node.label} — revision {node.revision}</h5><p>{node.verification}; {node.sense}</p>
          {node.sources.map((source, index) => <pre key={index} className="whitespace-pre-wrap break-all">{source}</pre>)}
          <button className={button} onClick={() => void run(async () => { setWalk(await protect(client.walkGraph(node.id))); setNotice('Bounded native traversal: depth at most 2, at most 64 nodes and 128 reviewed edges.') })}>Traverse reviewed relationships</button>
          <button className={button} onClick={() => destroy('delete-node', () => graphAction({ op: 'delete-node', id: node.id, revision: node.revision }))}>{confirm === 'delete-node' ? 'Confirm forget graph node' : 'Forget graph node'}</button>
          <ul aria-label="Native graph edges">{node.edges.map(edge => <li key={edge.id}>
            {edge.src} — {edge.kind} → {edge.dst} ({edge.state}, revision {edge.revision})
            {edge.state === 'pending' && <><button className={button} onClick={() => void run(() => graphAction({ op: 'review-edge', id: edge.id, revision: edge.revision, accept: true }))}>Confirm relationship {edge.id}</button>
              <button className={button} onClick={() => void run(() => graphAction({ op: 'review-edge', id: edge.id, revision: edge.revision, accept: false }))}>Reject relationship {edge.id}</button></>}
            <button className={button} onClick={() => destroy(edge.id, () => graphAction({ op: 'delete-edge', id: edge.id, revision: edge.revision }))}>{confirm === edge.id ? 'Confirm forget relationship' : 'Forget relationship'} {edge.id}</button>
          </li>)}</ul>
        </section>}
        {walk && <section aria-label="Reviewed native graph traversal"><p>{walk.nodes.length} nodes; {walk.edges.length} reviewed relations.</p>
          <ul>{walk.nodes.map(item => <li key={item.id}>{item.label} — {item.kind}</li>)}</ul>
          <ul>{walk.edges.map(edge => <li key={edge.id}>{edge.src} — {edge.kind} → {edge.dst}</li>)}</ul>
        </section>}
      </fieldset>}
    </>}
  </section>
}
