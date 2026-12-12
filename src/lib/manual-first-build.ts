import { PHASE8B_MANUAL_FIRST } from './phase8b-build'

/** Product restrictions are independent of the synthetic runtime entry point.
 * This constant suppresses automation; it cannot create native authority. */
declare const __LU_MANUAL_FIRST_C__: boolean | undefined
export const MANUAL_FIRST_C = PHASE8B_MANUAL_FIRST ||
  (typeof __LU_MANUAL_FIRST_C__ !== 'undefined' && __LU_MANUAL_FIRST_C__ === true)
