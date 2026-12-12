import type { MemoryFile } from '../types/agent-mode'

type RendererOrigin = Pick<MemoryFile, 'managedLocal' | 'rendererOrigin' | 'tags'>

export function rendererMemoryClass(entry: RendererOrigin): 'legacy' | 'managed' | 'unknown' {
  if (entry.managedLocal === true && (entry.rendererOrigin === 'managed-write' || entry.rendererOrigin === 'scoped-import')) return 'managed'
  if (entry.managedLocal === undefined && (entry.rendererOrigin === 'legacy-write' || entry.rendererOrigin === 'reviewed-import')) return 'legacy'
  return 'unknown'
}

export function legacyRecordEligible(entry: RendererOrigin): boolean {
  return rendererMemoryClass(entry) === 'legacy' && !entry.tags.includes('needs-review')
}

/** Detection is deliberately conservative. No matched input is logged. */
const credentialPatterns = [
  /\b(?:sk|pk|rk)-[A-Za-z0-9_-]{16,}|\b(?:hf_|github_pat_|gh[pousr]_|xox[baprs]-)[\w-]{12,}|\bAKIA[0-9A-Z]{16}|\bAIza[\w-]{30,}/i,
  /-----BEGIN [^-\n]*PRIVATE KEY-----/i,
  /\beyJ[\w-]{8,}\.[\w-]+\.[\w-]+/,
  /\b(?:authorization|proxy-authorization|cookie|set-cookie)\s*:/i,
  /\b(?:Bearer|Basic)\s+[\w+/.=-]{8,}/i,
  /\b(?:api[ _-]?key|access[ _-]?token|refresh[ _-]?token|session[ _-]?(?:cookie|id)|password|passwort|kennwort|pin|token|secret)\b["']?\s*[:=]\s*\S+/i,
]
export function looksLikeSecret(value: string): boolean {
  return credentialPatterns.some(pattern => pattern.test(value.normalize('NFKC')))
}
export function safeMemoryFields(values: readonly unknown[]): boolean {
  return values.every(v => v === undefined || (typeof v === 'string' && v.length <= 32000 && !looksLikeSecret(v)))
}
export function safeMemoryRecord(record: {title?: string; description?: string; content?: string; tags?: string[]; scope?: string; source?: string}): boolean {
  return !!record && Array.isArray(record.tags ?? []) && (record.tags?.length ?? 0) <= 50 && safeMemoryFields([record.title, record.description, record.content, record.scope, record.source, ...(record.tags ?? [])])
}
/** Reject the entire field before extraction, persistence or diagnostic rendering. */
export function redactMemoryField(text: string): string {
  return safeMemoryFields([text]) ? text : '[redacted]'
}
export function evidenceText(text: string): string {
  const clean = redactMemoryField(text).replace(/[\s\S]/g, char => {
    const code = char.charCodeAt(0)
    return code <= 0x1f || code === 0x7f ? ' ' : char
  })
  return clean.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
}
