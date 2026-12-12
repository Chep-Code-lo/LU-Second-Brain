/** Policy for application-owned operations. Never construct a Context or Grant from model arguments. */
export type MemoryOperation = 'read' | 'search' | 'retrieve' | 'write' | 'update' | 'delete' |
  'extract' | 'inject' | 'import' | 'export' | 'sync' | 'embed' | 'consolidate' | 'index' | 'graph'
export type Scope = { kind: 'global' } | { kind: 'project'; project: string } |
  { kind: 'persona'; persona: string; project?: string } |
  { kind: 'conversation'; conversation: string; project?: string; persona?: string }
export interface MemoryContext {
  owner: string
  conversation: string
  project?: string
  persona?: string
  privateMemory: boolean
}
export interface MemoryResource { owner: string; scope: Scope; sensitive?: boolean }
export interface MemoryDestination {
  kind: 'device' | 'local-file' | 'model' | 'embedding' | 'sync' | 'export'
  url?: string
  /** Set only by the LU-owned transport at its configured loopback address. */
  managedLocal?: boolean
}
export interface MemoryGrant { owner: string; conversation: string; operation: MemoryOperation; url: string }
const localStore: MemoryDestination = { kind: 'device' }
const reads: readonly MemoryOperation[] = ['read', 'search', 'retrieve', 'inject', 'embed']
const allOperations: readonly MemoryOperation[] = [...reads, 'write', 'update', 'delete', 'extract', 'import', 'export', 'sync', 'consolidate', 'index', 'graph']
const validId = (v: unknown): v is string => typeof v === 'string' && !!v.trim() && v === v.trim() && v.length <= 256
const prefix = 'lu-private-scope-v1:'

export function scopeKey(scope: Scope): string | undefined {
  if (scope.kind === 'global') return undefined
  if (scope.kind === 'project') return scope.project
  return prefix + JSON.stringify(scope.kind === 'persona' ? ['p', scope.project ?? null, scope.persona]
    : ['c', scope.project ?? null, scope.persona ?? null, scope.conversation])
}

export function decodeScope(value: unknown): Scope | null {
  if (value === undefined) return { kind: 'global' }
  if (typeof value !== 'string' || value.length > 1024) return null
  if (!value.startsWith(prefix)) return validId(value) ? { kind: 'project', project: value } : null
  try {
    const a: unknown = JSON.parse(value.slice(prefix.length))
    if (!Array.isArray(a) || (a[1] !== null && !validId(a[1]))) return null
    const project = a[1] ?? undefined
    if (a[0] === 'p' && a.length === 3 && validId(a[2])) return { kind: 'persona', project, persona: a[2] }
    if (a[0] === 'c' && a.length === 4 && (a[2] === null || validId(a[2])) && validId(a[3]))
      return { kind: 'conversation', project, persona: a[2] ?? undefined, conversation: a[3] }
  } catch { /* invalid stored namespace */ }
  return null
}

export function writeScope(c: MemoryContext): Scope {
  if (c.persona) return { kind: 'persona', persona: c.persona, project: c.project }
  return c.project ? { kind: 'project', project: c.project } : { kind: 'conversation', conversation: c.conversation }
}

export function permitsMemory(c: MemoryContext | null, op: MemoryOperation, r: MemoryResource,
  dest: MemoryDestination = localStore, grants: readonly MemoryGrant[] = []): boolean {
  if (!r || !dest || !c || c.privateMemory !== false || !validId(c.owner) || !validId(c.conversation) ||
    c.owner !== r.owner || !allOperations.includes(op)) return false
  const s = r.scope
  if (!s || !['global','project','persona','conversation'].includes(s.kind)) return false
  if ('project' in s && s.project !== undefined && (!validId(s.project) || s.project !== c.project)) return false
  if (s.kind === 'project' && !validId(s.project)) return false
  if ('persona' in s && s.persona !== undefined && (!validId(s.persona) || s.persona !== c.persona)) return false
  if (s.kind === 'persona' && (!validId(s.persona) || s.project !== c.project)) return false
  if (s.kind === 'conversation' && (s.conversation !== c.conversation || s.project !== c.project || s.persona !== c.persona)) return false
  if (!reads.includes(op) && scopeKey(s) !== scopeKey(writeScope(c))) return false
  if (r.sensitive && (op !== 'delete' && op !== 'update')) return false
  const required = op === 'extract' || op === 'inject' || op === 'consolidate' ? 'model'
    : op === 'embed' ? 'embedding' : op === 'sync' ? 'sync' : op === 'export' ? 'export' : 'device'
  if (op === 'export' && dest.kind === 'local-file' && !dest.url) return true
  if (dest.kind !== required) return false
  if (required === 'device') return true
  if (!dest.url) return false
  try {
    const url = new URL(dest.url)
    if (url.username || url.password || url.hash || url.search) return false
    if (dest.managedLocal && (required === 'model' || required === 'embedding') && url.protocol === 'http:' &&
      url.hostname === '127.0.0.1' && !!url.port) return true
    return url.protocol === 'https:' && grants.some(g => g.owner === c.owner && g.conversation === c.conversation &&
      g.operation === op && g.url === url.href)
  } catch { return false }
}
