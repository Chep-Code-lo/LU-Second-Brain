import { useCloudAuthStore } from '../stores/cloudAuthStore'
import type { MemoryContext } from './memory-policy'

// Authority is device-local and is never deserialized from an imported chat.
// Missing, corrupt, or non-durable state makes a transcript ineligible for reuse.
const prefix = 'lu-transcript-origin-v1/'
export const lineageNotice = 'This chat includes protected or unverified source material. Start a new text-only chat to continue safely.'
interface Sources { memory: string[]; chunks: string[]; attachments: string[] }
const originVersions = new Map<string, number>()
const originListeners = new Set<() => void>()
function originChanged(room: string): void {
  originVersions.set(room, (originVersions.get(room) ?? 0) + 1)
  originListeners.forEach(changed => changed())
}
export function onTranscriptOriginChange(changed: () => void): () => void {
  originListeners.add(changed)
  return () => { originListeners.delete(changed) }
}
type Origin = { kind: 'clean'; owner: string } | { kind: 'restricted'; context?: MemoryContext; sources?: Sources }
function save(room: string, origin: Origin): boolean {
  try {
    const data = JSON.stringify(origin)
    localStorage.setItem(prefix + room, data)
    const durable = localStorage.getItem(prefix + room) === data
    originChanged(room)
    return durable
  } catch { return false }
}
function transcriptOwner(): string | null {
  const { status, user } = useCloudAuthStore.getState()
  if (status === 'probing' && !user) return 'unresolved'
  if (status === 'signed-out' && !user) return 'device'
  return status === 'signed-in' && user?.id ? 'account/' + user.id : null
}
export function registerNewTranscript(room: string): void {
  const owner = transcriptOwner()
  try {
    if (owner && localStorage.getItem(prefix + room) === null) save(room, {kind:'clean', owner})
  } catch { /* missing record denies */ }
}
/** An import replaces ordinary chat content, so it must not inherit a prior local owner receipt. */
export function clearTranscriptOrigin(room: string): void {
  try { localStorage.removeItem(prefix + room); originChanged(room) } catch { /* legacy transcript remains usable without a receipt */ }
}
export function restrictTranscript(room: string, context?: MemoryContext, sources?: Sources): boolean {
  return save(room, {kind:'restricted', context, sources})
}
interface ReceiptCall { status: string; result?: string; diff?: string }

interface EvidenceFields {
  role?: string
  files?: readonly unknown[]
  images?: readonly unknown[]
  media?: readonly unknown[]
  sources?: readonly unknown[]
  artifacts?: readonly unknown[]
  tool_calls?: readonly unknown[]
  tool_call_id?: string
  toolCallSummary?: string
  agentBlocks?: readonly { toolCall?: ReceiptCall; toolCalls?: readonly ReceiptCall[] }[]
}

// Pending approval can change into a refusal without ever obtaining a tool result.
export function hasRecordedToolOutput(blocks: EvidenceFields['agentBlocks']): boolean {
  return !!blocks?.some(block => (block.toolCalls ?? (block.toolCall ? [block.toolCall] : [])).some(call =>
    !!call.result || !!call.diff || !['pending_approval','running','rejected'].includes(call.status)))
}
export function hasTranscriptEvidence(m: EvidenceFields): boolean {
  return Boolean(m.role === 'tool' || m.tool_call_id || m.toolCallSummary || m.tool_calls?.length ||
    m.files?.length || m.images?.length || m.media?.length || m.sources?.length || m.artifacts?.length ||
    m.agentBlocks?.some(block => block.toolCall || block.toolCalls?.length))
}

interface TranscriptForReuse {
  id: string
  protectedTranscript?: boolean
  messages: readonly (EvidenceFields & {content: string})[]
}
// Receipts are created by the executor. Hydration and import cannot recreate this capability.
const executorReceipts = new WeakSet<object>()
export function recordRejectionReceipt<T extends object>(message: T): T {
  executorReceipts.add(message)
  return message
}

function reusable(c: TranscriptForReuse): boolean {
  try {
    if (c.protectedTranscript || !Array.isArray(c.messages)) return false

    // LU's existing local chat history predates this sidecar. Its absence is
    // legacy provenance, not authority to read Second Brain data. Protected
    // Second Brain content is never stored in ordinary chat history; the
    // production adapter must enforce that at its native window/command
    // boundary. Keep explicit restricted markers fail-closed, and retain the
    // owner check for chats that already have a durable receipt.
    const saved = localStorage.getItem(prefix + c.id)
    if (saved !== null) {
      const origin = JSON.parse(saved) as Origin
      if (origin.kind !== 'clean') return false
      const owner = transcriptOwner()
      if (!owner || origin.owner !== owner) return false
    }

    // Attachments, successful tool results and RAG citations are ordinary LU
    // transcript data. They do not imply that the transcript contains a
    // protected Second Brain record or that a later action is authorized.
    return c.messages.every(message => message && typeof message.content === 'string')
  } catch { return false }
}
export function canReuseTranscript(c: TranscriptForReuse): boolean { return reusable(c) }
// Only the executor-created receipt can make a rejected action history
// resumable. This is transcript eligibility after a visible new instruction;
// it does not authorize a native command or tool execution.
export function canContinueCodexTranscript(c: TranscriptForReuse): boolean {
  return reusable(c) && c.messages.every(message => {
    const calls = message.agentBlocks?.flatMap(block => block.toolCalls ?? (block.toolCall ? [block.toolCall] : [])) ?? []
    return !calls.some(call => call.status === 'rejected') || executorReceipts.has(message)
  })
}
export function requireReusableTranscript(c: TranscriptForReuse): void {
  if (!canReuseTranscript(c)) throw new Error(lineageNotice)
}

/** Indexing old text needs the existing local creation receipt. Ordinary
 * legacy history without a sidecar remains readable, but grants no indexing.
 * The revision also revokes a capture across restriction/clear/recreate. */
export function transcriptRecallOrigin(c: TranscriptForReuse): string | null {
  try {
    if (!reusable(c)) return null
    const raw = localStorage.getItem(prefix + c.id)
    if (!raw) return null
    const origin = JSON.parse(raw) as Origin
    const owner = transcriptOwner()
    if (!owner || owner === 'unresolved' || origin.kind !== 'clean' || origin.owner !== owner) return null
    return JSON.stringify([owner, raw, originVersions.get(c.id) ?? 0])
  } catch { return null }
}
