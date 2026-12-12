import type { Scope } from './memory-policy'
import { decodeScope, scopeKey } from './memory-policy'
import { safeMemoryFields } from './memory-ingestion'

const categories = ['user-confirmed-fact','verified-knowledge','user-preference','project-decision','successful-solution',
  'confirmed-error','model-hypothesis','unverified-claim','conflicting','obsolete'] as const
export type LearningCategory = typeof categories[number]
export interface LearningRecord {
  category: LearningCategory
  owner: string
  scope: Scope
  sourceType: 'user' | 'document' | 'code' | 'model' | 'observation'
  sourceId: string
  timestamp: number
  confidence: number
  provenance: { revision: string; locator: string }
  verification: 'pending' | 'user-confirmed' | 'verified' | 'conflict' | 'obsolete'
}
/** review comes from the application evidence/approval event, never the candidate. */
export function validLearningRecord(record: LearningRecord, review?: { actor: 'user' | 'verifier'; owner: string; scope: Scope; sourceId: string; revision: string }): boolean {
  if (!record || !categories.includes(record.category) || !record.provenance || !record.scope ||
    !['global','project','persona','conversation'].includes(record.scope.kind) ||
    decodeScope(scopeKey(record.scope))?.kind !== record.scope.kind || !['user','document','code','model','observation'].includes(record.sourceType)) return false
  const ids = [record.owner, record.sourceId, record.provenance.locator, record.provenance.revision]
  if (!ids.every(v => typeof v === 'string' && v.trim()) || !safeMemoryFields(ids) || !Number.isFinite(record.confidence) ||
    record.confidence < 0 || record.confidence > 1 || !Number.isSafeInteger(record.timestamp) || record.timestamp <= 0) return false
  if (record.category === 'conflicting') return record.verification === 'conflict'
  if (record.category === 'obsolete') return record.verification === 'obsolete'
  if (record.sourceType === 'model' || record.category === 'model-hypothesis' || record.category === 'unverified-claim')
    return (record.category === 'model-hypothesis' || record.category === 'unverified-claim') && record.verification === 'pending'
  if (record.verification === 'pending') return record.category === 'user-preference' || record.category === 'project-decision'
  if (!review || !review.scope || review.owner !== record.owner || scopeKey(review.scope) !== scopeKey(record.scope) || review.sourceId !== record.sourceId || review.revision !== record.provenance.revision) return false
  if (record.category === 'verified-knowledge' || record.category === 'successful-solution' || record.category === 'confirmed-error')
    return record.verification === 'verified' && review.actor === 'verifier'
  return record.verification === 'user-confirmed' && review.actor === 'user'
}
