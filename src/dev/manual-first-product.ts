/** Build presentation/policy only. Native storage and approval stay fail-closed
 * regardless of this value; selecting a profile cannot admit a runtime. */
export function manualFirstProductDefine(env: Record<string, string | undefined>) {
  const profile = env.LU_PRODUCT_PROFILE
  if (profile !== undefined && profile !== 'MANUAL_FIRST_C') throw new Error('Unsupported LU_PRODUCT_PROFILE')
  if (profile && env.VITE_LU_BUILD_TARGET === 'mobile') throw new Error('MANUAL_FIRST_C is desktop only')
  return { __LU_MANUAL_FIRST_C__: JSON.stringify(profile === 'MANUAL_FIRST_C') }
}
