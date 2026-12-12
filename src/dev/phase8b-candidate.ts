/** Explicit build contract. Only the isolated Phase 8B build sets this shell
 * variable. It suppresses legacy automation; native authorization stays native. */
export function phase8bCandidateDefine(env: Record<string, string | undefined>) {
  const value = env.LU_PHASE8B_MANUAL_FIRST
  if (value !== undefined && value !== '0' && value !== '1') throw new Error('LU_PHASE8B_MANUAL_FIRST must be 0 or 1')
  if (value === '1' && env.VITE_LU_BUILD_TARGET === 'mobile') throw new Error('The Phase 8B candidate is desktop only')
  return { __LU_PHASE8B_MANUAL_FIRST__: JSON.stringify(value === '1') }
}
