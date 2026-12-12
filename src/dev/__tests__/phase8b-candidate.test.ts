import { expect, test } from 'vitest'
import { phase8bCandidateDefine } from '../phase8b-candidate'
import { PHASE8B_MANUAL_FIRST } from '../../lib/phase8b-build'

test('normal builds retain their legacy behavior unless the isolated candidate is explicitly compiled', () => {
  expect(PHASE8B_MANUAL_FIRST).toBe(false)
  expect(phase8bCandidateDefine({})).toEqual({ __LU_PHASE8B_MANUAL_FIRST__: 'false' })
  expect(phase8bCandidateDefine({ LU_PHASE8B_MANUAL_FIRST: '0' })).toEqual({ __LU_PHASE8B_MANUAL_FIRST__: 'false' })
  expect(phase8bCandidateDefine({ LU_PHASE8B_MANUAL_FIRST: '1' })).toEqual({ __LU_PHASE8B_MANUAL_FIRST__: 'true' })
  expect(phase8bCandidateDefine({ VITE_LU_PHASE8B_MANUAL_FIRST: '1' })).toEqual({ __LU_PHASE8B_MANUAL_FIRST__: 'false' })
})

test('malformed switches and mobile candidate builds fail closed', () => {
  expect(() => phase8bCandidateDefine({ LU_PHASE8B_MANUAL_FIRST: 'true' })).toThrow('must be 0 or 1')
  expect(() => phase8bCandidateDefine({ LU_PHASE8B_MANUAL_FIRST: '1', VITE_LU_BUILD_TARGET: 'mobile' })).toThrow('desktop only')
})
