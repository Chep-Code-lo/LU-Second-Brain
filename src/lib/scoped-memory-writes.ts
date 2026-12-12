import { afterAgentRun, isAgentRunOpen, type AgentRunContext } from '../api/agent-context'
import { useMemoryStore } from '../stores/memoryStore'
import { useModelStore } from '../stores/modelStore'
import type { MemoryFile } from '../types/agent-mode'
import { captureMemoryAccess, type MemoryAccess, readableEntry, settingsMemoryTransferChoice, useMemoryBindings } from './memory-policy-session'
import { useChatStore } from '../stores/chatStore'
import { permitsMemory, writeScope, scopeKey } from './memory-policy'
import { runMemoryTool } from './memory-tool'
import { safeMemoryRecord } from './memory-ingestion'
import { PHASE8B_MANUAL_FIRST } from './phase8b-build'

const runs = new Map<string, MemoryAccess>()
export function bindMemoryRun(run: AgentRunContext, model: string) {
  const access = captureMemoryAccess(run.conversationId, model, run.abortSignal)
  if (!access) return
  runs.set(run.token, access)
  afterAgentRun(run, () => { access.close(); runs.delete(run.token) })
}
export function runMemoryAccess(run?: AgentRunContext): MemoryAccess | null {
  if (!run?.abortSignal || run.abortSignal.aborted || !isAgentRunOpen(run.token)) return null
  const access = runs.get(run.token)
  return access?.current() && access.context.conversation === run.conversationId ? access : null
}
type Draft = Pick<MemoryFile, 'type' | 'title' | 'description' | 'content' | 'tags'>
export function savePendingMemory(access: MemoryAccess | null, draft: Draft): string {
  if (PHASE8B_MANUAL_FIRST) return ''
  if (!access?.current() || !safeMemoryRecord(draft)) return ''
  const { context } = access
  const scope = writeScope(context)
  if (!permitsMemory(context, 'write', { owner: context.owner, scope })) return ''
  return useMemoryStore.getState().addMemory({ ...draft, managedLocal: true, scope: scopeKey(scope), source: context.conversation,
    tags: [...new Set([...draft.tags, 'needs-review'])] }, { auto: true })
}
export function scopedToolMemory(args: Record<string, unknown>, run?: AgentRunContext) {
  const access = runMemoryAccess(run)
  const denied = { text: 'Memory unavailable for this action.' }
  if (!access) return denied
  // An agent can feed a search result to any tool. Until a tool-result egress
  // channel exists, expose no memory text or search IDs to tool-capable runs.
  if (!['add', 'remove', 'replace'].includes(String(args.action))) return denied
  const state = useMemoryStore.getState()
  const pending = () => state.entries.filter(e => !e.confirmedAt && e.tags.includes('needs-review') &&
    readableEntry(access.context, e, args.action === 'remove' ? 'delete' : 'update'))
  const result = runMemoryTool(args, {
    entries: pending, search: () => [], add: draft => savePendingMemory(access, draft),
    update: (id, fields) => { if (pending().some(e => e.id === id)) state.updateMemory(id, fields) },
    remove: id => pending().some(e => e.id === id) && !!state.removeMemory(id),
  }, { convId: access.context.conversation, scope: scopeKey(writeScope(access.context)) })
  if (result.text.startsWith('Error:')) return denied
  return { text: 'Memory action processed. Review pending changes in Memory settings.' }
}
export function captureWorkflowMemory(conversation: string, signal: AbortSignal) {
  // A managed/private/stale binding can never select the ordinary collection.
  if (Object.prototype.hasOwnProperty.call(useMemoryBindings.getState().rooms, conversation)) {
    const access = captureMemoryAccess(conversation, useModelStore.getState().activeModel, signal)
    if (access) workflowCapabilities.add(access)
    return access
  }
  const choice = settingsMemoryTransferChoice('import', true, signal)
  const chat = useChatStore.getState()
  const room = chat.conversations.find(c => c.id === conversation)
  if (choice.kind !== 'legacy' || !choice.current() || chat.activeConversationId !== conversation || !room) {
    choice.close()
    return null
  }
  const access = { kind: 'legacy-workflow-write' as const, conversation, scope: room.memoryScope,
    current: choice.current, close: choice.close }
  workflowLegacyWrites.add(access)
  workflowCapabilities.add(access)
  return access
}

// Issued only for a current ordinary renderer collection. There is no native
// Second Brain grant, repository handle, tool-read or model-egress capability.
const workflowLegacyWrites = new WeakSet<object>()
const workflowCapabilities = new WeakSet<object>()
type WorkflowMemoryAccess = NonNullable<ReturnType<typeof captureWorkflowMemory>>
// A nested engine borrows only the capability already captured by its parent.
// The object identity is in-process only: tool arguments and invented run tokens
// cannot issue this proof, nor can a failed parent admission select a fallback.
const workflowRuns = new WeakMap<AgentRunContext, { access: WorkflowMemoryAccess | null; current(): boolean }>()
export function inheritWorkflowMemory(run: AgentRunContext, access: WorkflowMemoryAccess | null, signal: AbortSignal): AgentRunContext {
  if (access && !workflowCapabilities.has(access)) access = null
  const conversation = run.conversationId, abort = run.abortSignal, token = run.token
  workflowRuns.set(run, { access, current: () => !signal.aborted && !!abort && !abort.aborted &&
    run.conversationId === conversation && run.abortSignal === abort && run.token === token && !!access?.current() })
  return run
}
function legacyWorkflowWrite(access: WorkflowMemoryAccess): access is Extract<WorkflowMemoryAccess, {kind: 'legacy-workflow-write'}> {
  return workflowLegacyWrites.has(access)
}
/** A workflow invoked by a tool keeps its originating run's authority. A
 * missing managed capability is terminal; only an initially unbound ordinary
 * conversation can obtain the separate renderer-write capability. */
export function captureInvokedWorkflowMemory(run: AgentRunContext, signal: AbortSignal): WorkflowMemoryAccess | null {
  if (workflowRuns.has(run)) {
    const inherited = workflowRuns.get(run)!
    const access = inherited.access
    if (!access || !inherited.current() || signal.aborted) return null
    let valid = true
    const wrapped = { ...access, current: () => valid && !signal.aborted && inherited.current(),
      close() { valid = false } }
    if (legacyWorkflowWrite(access)) workflowLegacyWrites.add(wrapped)
    workflowCapabilities.add(wrapped)
    return wrapped
  }
  const token = run.token, conversation = run.conversationId, abort = run.abortSignal, continuation = run.continuation
  let valid = true
  const currentRun = () => {
    if (!valid || !conversation || !abort || !continuation || signal.aborted || abort.aborted ||
        run.token !== token || run.conversationId !== conversation || run.abortSignal !== abort || run.continuation !== continuation ||
        !isAgentRunOpen(token) || useChatStore.getState().activeConversationId !== conversation ||
        useModelStore.getState().activeModel !== continuation.model) { valid = false; return false }
    try { continuation.check(); return true } catch { valid = false; return false }
  }
  if (!currentRun()) return null
  if (Object.prototype.hasOwnProperty.call(useMemoryBindings.getState().rooms, conversation!)) {
    const access = runMemoryAccess(run)
    if (!access) return null
    // Closing a workflow must not close the parent's managed capability. The
    // original run owns it; every write still checks the exact live map entry.
    const wrapped = { ...access, current: () => currentRun() && runMemoryAccess(run) === access && access.current(),
      close() { valid = false } }
    workflowCapabilities.add(wrapped)
    return wrapped
  }
  const access = captureWorkflowMemory(conversation!, signal)
  if (!access || !legacyWorkflowWrite(access)) { access?.close(); return null }
  const wrapped = { ...access, current: () => currentRun() && access.current(),
    close() { valid = false; access.close() } }
  workflowLegacyWrites.add(wrapped)
  workflowCapabilities.add(wrapped)
  return wrapped
}
export function saveWorkflowMemory(access: WorkflowMemoryAccess | null, draft: Draft): {id: string; pendingReview: boolean} {
  if (!access?.current() || !safeMemoryRecord(draft)) return {id:'',pendingReview:true}
  if (!legacyWorkflowWrite(access)) return {id:savePendingMemory(access,draft),pendingReview:true}
  const id = useMemoryStore.getState().addMemory({...draft,scope:access.scope,source:access.conversation},{auto:true})
  return {id,pendingReview:false}
}
