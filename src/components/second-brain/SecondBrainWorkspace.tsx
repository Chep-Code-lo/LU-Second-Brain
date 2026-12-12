import { useEffect, useMemo, useRef, useState } from 'react'
import { nativeSecondBrainClient } from '../../api/second-brain'
import type { BrainStatus, EncryptedSnapshot, MemorySource, NativeMemory, QuoteSource, SecondBrainClient } from '../../lib/second-brain-client'
import { SecondBrainLibrary } from './SecondBrainLibrary'

export interface SelectedBrainQuote {
  content: string; title: string; source: QuoteSource; current(): boolean
}
export interface BrainContextLifecycle {
  current(sourceCurrent?: () => boolean): { key: string; blocked: boolean; reason: string }
  watch(changed: () => void): () => void
}
interface Props {
  quote?: SelectedBrainQuote; client?: SecondBrainClient; lifecycle: BrainContextLifecycle
  receiveDraft?: () => Promise<SelectedBrainQuote | null>
}
const button = 'rounded border border-gray-300 px-2 py-1 text-xs disabled:opacity-40 dark:border-white/20'
const field = 'w-full rounded border border-gray-300 bg-transparent p-2 text-sm dark:border-white/20'

/** Actual native operations only. No mount-time read, legacy write, fetch,
 * context injection, model request or claimed production availability. */
export function SecondBrainWorkspace({ quote, client: supplied, lifecycle, receiveDraft }: Props) {
  const initialQuote = useRef(quote)
  const currentContext = () => lifecycle.current(initialQuote.current?.current)
  const client = useMemo(() => supplied ?? nativeSecondBrainClient(() => lifecycle.current(initialQuote.current?.current).key), [supplied, lifecycle])
  const [native, setNative] = useState<BrainStatus | null>(null)
  const [session, setSession] = useState(client.session())
  const [busy, setBusy] = useState(false)
  const [notice, setNotice] = useState('Check native availability, then request explicit native approval.')
  const [rows, setRows] = useState<NativeMemory[]>([])
  const [selected, setSelected] = useState<NativeMemory | null>(null)
  const [proof, setProof] = useState<MemorySource | null>(null)
  const [query, setQuery] = useState('')
  const [title, setTitle] = useState('')
  const [content, setContent] = useState('')
  const [classification, setClassification] = useState<'note' | 'project-decision' | 'experience'>('note')
  const [forget, setForget] = useState(false)
  const [snapshots, setSnapshots] = useState<EncryptedSnapshot[]>([])
  const [snapshotId, setSnapshotId] = useState('')
  const [restoreConfirmed, setRestoreConfirmed] = useState(false)
  const [snapshotPending, setSnapshotPending] = useState(false)
  const [blocked, setBlocked] = useState(currentContext().reason)
  const mounted = useRef(true)
  const uiEpoch = useRef(0)
  const snapshotUiAction = useRef(0)
  useEffect(() => {
    mounted.current = true
    const clear = () => { uiEpoch.current++; setRows([]); setSelected(null); setProof(null); setQuery(''); setTitle(''); setContent(''); setForget(false); setSnapshots([]); setSnapshotId(''); setRestoreConfirmed(false) }
    const off = client.subscribe(() => {
      if (!mounted.current) return
      const next = client.session(); setSession(next)
      if (!next.unlocked) { clear(); setNotice('Locked or invalidated. Protected results were cleared; request native approval again.') }
    })
    let context = lifecycle.current(initialQuote.current?.current).key
    const stop = lifecycle.watch(() => {
      const next = lifecycle.current(initialQuote.current?.current)
      if (next.key === context) return
      context = next.key; snapshotUiAction.current++; clear(); setNative(null); setBlocked(next.reason); setSnapshotPending(false); setBusy(false)
      void client.lock()
      setNotice('App context changed. Protected results were cleared; request new native approval.')
    })
    // The client revokes only the grant owned by a failed current check. An
    // earlier focus read can finish after snapshot preparation or a new unlock;
    // its stale rejection must not lock that newer native operation.
    const focus = () => { if (client.session().unlocked) void client.check().catch(() => {}) }
    window.addEventListener('focus', focus)
    return () => { mounted.current = false; uiEpoch.current++; snapshotUiAction.current++; off(); stop(); window.removeEventListener('focus', focus); client.dispose() }
  }, [client, lifecycle])
  const run = async (operation: () => Promise<void>) => {
    if (busy || currentContext().blocked) return
    const e = uiEpoch.current; setBusy(true); setNotice('Working in the native local repository...')
    try { await operation() }
    catch { if (mounted.current && uiEpoch.current === e) setNotice('Native operation unavailable or access changed. Existing data was not replaced; check status and unlock again.') }
    finally { if (mounted.current) setBusy(false) }
  }
  const protect = async <T,>(pending: Promise<T>) => {
    const e = uiEpoch.current, value = await pending
    if (!mounted.current || e !== uiEpoch.current || !client.session().unlocked || currentContext().blocked) throw new Error('Stale native result')
    return value
  }
  const load = async () => { const value = await protect(client.list()); setRows(value); setNotice('Current native scope loaded. Pending records require review.') }
  const choose = async (row: NativeMemory) => {
    const value = await protect(client.get(row.id)); setSelected(value); setTitle(value.title); setContent(value.content); setProof(null); setForget(false)
    setNotice('Selected native record. Editing makes it pending again.')
  }
  const runSnapshot = async (restore?: string) => {
    if (busy || currentContext().blocked || !client.session().unlocked) return
    if (restore !== undefined && !snapshots.some(row => row.id === restore && row.fresh)) return
    const action = ++snapshotUiAction.current, key = currentContext().key
    const current = () => mounted.current && snapshotUiAction.current === action && currentContext().key === key && !currentContext().blocked
    setBusy(true); setSnapshotPending(true)
    try {
      // The client clears protected editors/catalogs before dispatch. This
      // result contains only a confirmed opaque receipt, never restored data.
      const pending = restore === undefined ? client.createSnapshot() : client.restoreSnapshot(restore)
      setNotice('Waiting for separate native snapshot approval. Protected results were cleared; this action ends locked.')
      await pending
      if (current()) setNotice(restore === undefined
        ? 'Encrypted snapshot created. Second Brain is locked; unlock again to inspect the native receipt catalog.'
        : 'Encrypted snapshot restored. Second Brain is locked; unlock again to read the current native partition.')
    } catch {
      if (current()) setNotice('Snapshot completion was not confirmed. Second Brain is locked; unlock and refresh the native receipt catalog before trying again.')
    } finally {
      if (current()) { setBusy(false); setSnapshotPending(false) }
    }
  }
  const enabled = session.unlocked && !blocked && !busy
  return <section aria-label="Native Second Brain workspace" className="space-y-3 text-sm">
    <p>Manual-first C. Local-device profile only; this is not a cloud account or a mapping of the current chat project.</p>
    <p>Automatic extraction, automatic context injection, model Dreaming, background inference, remote enrichment and cloud memory sync are disabled.</p>
    <p>Native approval is required for protected operations. Locking clears protected results.</p>
    {blocked && <p role="alert">{blocked}</p>}
    <p role="status">{notice}</p>
    <div className="flex flex-wrap gap-2">
      <button className={button} disabled={busy || !!blocked} onClick={() => void run(async () => {
        const e = uiEpoch.current
        const value = await client.check()
        if (value.available && receiveDraft) {
          const draft = await receiveDraft()
          if (!mounted.current || uiEpoch.current !== e || currentContext().blocked) return
          if (draft) initialQuote.current = draft
        }
        setNative(value); setNotice(value.available ? 'Encrypted native storage is available. Native approval is still required.' : value.reason)
      })}>Check native availability</button>
      <button className={button} disabled={busy || !!blocked || !native?.available || !native.capabilities.manualCrud || session.unlocked} onClick={() => void run(async () => {
        snapshotUiAction.current++
        await client.unlock(); await load()
        if (initialQuote.current && initialQuote.current.current()) { setTitle(initialQuote.current.title); setContent(initialQuote.current.content) }
      })}>Unlock with native approval</button>
      <button className={button} disabled={busy || !!blocked || !native?.available || !native.capabilities.manualCrud || session.unlocked} onClick={() => void run(async () => {
        snapshotUiAction.current++
        await client.unlock()
        setNotice('Snapshot recovery unlocked without reading the primary partition. Refresh encrypted snapshots to inspect the independent witness catalog; restore still requires separate native approval.')
      })}>Unlock for snapshot recovery</button>
      <button className={button} disabled={!session.unlocked || busy} onClick={() => { snapshotUiAction.current++; void client.lock(); setNotice('Locked. Protected results were cleared.') }}>Lock Second Brain</button>
    </div>
    <dl><dt className="inline font-medium">Authorized native scope: </dt><dd className="inline">{session.scope ? `${session.scope.label} (${session.scope.project})` : 'None - locked'}</dd></dl>
    <p>Semantic search is unavailable. Explicit lexical search is available only with an unlocked native grant.</p>
    <div className="flex gap-2"><input className={field} aria-label="Search native knowledge" value={query} onChange={e => setQuery(e.target.value)} disabled={!enabled} />
      <button className={button} disabled={!enabled || !query.trim()} onClick={() => void run(async () => { setRows(await protect(client.search(query))); setSelected(null); setProof(null); setNotice('Explicit lexical results from the authorized native scope.') })}>Search my knowledge</button>
      <button className={button} disabled={!enabled} onClick={() => void run(load)}>Refresh memories</button></div>
    <ul aria-label="Native memories" className="max-h-48 space-y-1 overflow-auto">{rows.map(row => <li key={row.id}><button className="text-left underline" disabled={!enabled} onClick={() => void run(() => choose(row))}>{row.title} - {row.status}</button></li>)}</ul>
    <fieldset disabled={!enabled} className="space-y-2"><legend className="font-medium">{selected ? 'Edit or review memory' : 'Save a pending memory'}</legend>
      {initialQuote.current && <p>Selected displayed chat quote. Provenance is user-supplied; it is not native-authenticated chat history. Review the text before saving.</p>}
      <label className="block">Title<input className={field} aria-label="Native memory title" maxLength={480} value={title} onChange={e => setTitle(e.target.value)} /></label>
      <label className="block">Content<textarea className={field} aria-label="Native memory content" maxLength={32000} rows={4} value={content} onChange={e => setContent(e.target.value)} /></label>
      {!selected && <label className="block">Record type<select className={field} value={classification} onChange={e => setClassification(e.target.value as typeof classification)}>
        <option value="note">Memory</option><option value="project-decision">Project decision</option><option value="experience">Experience</option></select></label>}
      <div className="flex flex-wrap gap-2"><button className={button} disabled={!title.trim() || !content.trim()} onClick={() => void run(async () => {
        const prefix = classification === 'project-decision' ? 'Project decision: ' : classification === 'experience' ? 'Experience: ' : ''
        const source = initialQuote.current && content === initialQuote.current.content && initialQuote.current.current() ? initialQuote.current.source : undefined
        const value = await protect(selected ? client.update(selected.id, selected.revision, title, content) : client.create(prefix + title, content, source))
        await load(); setSelected(value); setTitle(value.title); setContent(value.content); setProof(null); setNotice('Saved as pending. Explicit manual review is required before confirmation.')
      })}>{selected ? 'Save edit as pending' : 'Save to Second Brain'}</button>
      <button className={button} onClick={() => { setSelected(null); setProof(null); setTitle(''); setContent(''); setForget(false) }}>New memory</button>
      {selected && <><button className={button} onClick={() => void run(async () => { const value = await protect(client.source(selected.id)); setProof(value); setNotice('Native provenance; chat references are user-supplied citations.') })}>View source and provenance</button>
        <button className={button} disabled={selected.status !== 'pending' || title !== selected.title || content !== selected.content} onClick={() => void run(async () => { const value = await protect(client.review(selected.id, selected.revision)); await load(); setSelected(value); setNotice('Confirmed by explicit manual review.') })}>Confirm reviewed memory</button>
        <button className={button} onClick={() => { if (!forget) { setForget(true); return }; void run(async () => { await protect(client.forget(selected.id, selected.revision)); await load(); setSelected(null); setProof(null); setTitle(''); setContent(''); setForget(false); setNotice('Forgotten in the native repository; the deletion ledger prevents automatic resurrection.') }) }}>{selected.kind === 'hypothesis' && selected.status === 'pending' ? (forget ? 'Confirm reject suggestion' : 'Reject suggestion') : (forget ? 'Confirm forget memory' : 'Forget memory')}</button></>}
      </div>
    </fieldset>
    {proof && <section aria-label="Native memory provenance" className="space-y-1 border-t pt-2"><h4 className="font-medium">Source and provenance</h4>
      <p>Record {proof.id}; native revision {proof.revision}.</p>
      {proof.chatSource && <p>User-supplied chat citation: conversation {proof.chatSource.conversationId}, message {proof.chatSource.messageId}, selected-quote revision {proof.chatSource.revision}, digest {proof.chatSource.digest}. This does not authenticate legacy chat history.</p>}
      <ul>{proof.evidence.map((row, i) => <li key={i}>{row.actor} - revision {row.revision} - {row.evidence}</li>)}</ul></section>}
    <section aria-label="Encrypted native snapshots" className="space-y-2 border-t pt-2">
      <h4 className="font-medium">Encrypted snapshots</h4>
      <p>Snapshots remain inside this isolated profile and require the matching key protected for the current Windows user. Portable key recovery is unavailable. Cross-machine recovery and online key rotation are unavailable. Key loss without the matching wrapped key, or loss of the external freshness witness, fails closed. Freshness checks do not protect against full-machine rollback.</p>
      <p>Creation and restore each require separate native approval and lock Second Brain afterward. Restore replaces the entire authorized partition; stale receipts are quarantined by the native repository.</p>
      <p>If the primary partition cannot be read, use Unlock for snapshot recovery. It opens no memory list or search; refresh the independent native witness catalog before requesting restore.</p>
      <div className="flex flex-wrap gap-2">
        <button className={button} disabled={!enabled} onClick={() => void run(async () => {
          setSnapshots(await protect(client.snapshots())); setSnapshotId(''); setRestoreConfirmed(false)
          setNotice('Native encrypted snapshot receipts loaded. Only a current receipt can request restore; native validation runs again.')
        })}>Refresh encrypted snapshots</button>
        <button className={button} disabled={!enabled} onClick={() => void runSnapshot()}>Create encrypted snapshot</button>
      </div>
      <label className="block">Native receipt<select className={field} aria-label="Encrypted snapshot" disabled={!enabled} value={snapshotId} onChange={event => {
        setSnapshotId(event.target.value); setRestoreConfirmed(false)
      }}><option value="">Select a native snapshot receipt</option>{snapshots.map(row => <option key={row.id} value={row.id} disabled={!row.fresh}>
        {row.id} — {row.fresh ? 'current receipt' : 'stale — restore unavailable'}
      </option>)}</select></label>
      <button className={button} disabled={!enabled || !snapshots.some(row => row.id === snapshotId && row.fresh)} onClick={() => {
        if (!restoreConfirmed) { setRestoreConfirmed(true); return }
        void runSnapshot(snapshotId)
      }}>{restoreConfirmed ? 'Confirm restore with native approval' : 'Restore selected snapshot'}</button>
      {restoreConfirmed && <p>Restore the selected native receipt for the whole current partition? Continue to a separate native approval; this confirmation grants no restore rights.</p>}
      {snapshotPending && <button className={button} onClick={() => {
        snapshotUiAction.current++; void client.lock(); setSnapshotPending(false); setBusy(false)
        setNotice('Snapshot cancellation requested and Second Brain locked. Refresh the native receipt catalog after unlocking to check whether an action had already committed.')
      }}>Cancel snapshot action and lock</button>}
    </section>
    <SecondBrainLibrary client={client} enabled={enabled} documents={!!native?.capabilities.documents} graph={!!native?.capabilities.graph} inference={!!native?.capabilities.protectedInference} networkBlocked={!!native?.capabilities.protectedNetworkBlocked} run={run} protect={protect} />
    <p>Records stay in this native workspace. Search results and selected memories are never inserted into chat context or sent to a provider.</p>
  </section>
}
