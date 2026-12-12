/** Compile-time isolation for the development candidate. This cannot grant
 * native access and is never read from browser storage or renderer settings. */
declare const __LU_PHASE8B_MANUAL_FIRST__: boolean | undefined
export const PHASE8B_MANUAL_FIRST = typeof __LU_PHASE8B_MANUAL_FIRST__ !== 'undefined' && __LU_PHASE8B_MANUAL_FIRST__ === true
