import { afterEach, beforeEach, expect, test, vi } from 'vitest'
vi.hoisted(() => {
  vi.stubGlobal('__LU_PHASE8B_MANUAL_FIRST__', false)
  vi.stubGlobal('__LU_MANUAL_FIRST_C__', true)
})
import { MANUAL_FIRST_C } from '../manual-first-build'
import { PHASE8B_MANUAL_FIRST } from '../phase8b-build'
import { useMemoryStore, __setMemoryEmbedFn } from '../../stores/memoryStore'
import { manualFirstProductDefine } from '../../dev/manual-first-product'

beforeEach(() => vi.restoreAllMocks())
afterEach(() => { __setMemoryEmbedFn(); vi.restoreAllMocks() })

test('MANUAL_FIRST_C product selection does not disable LU legacy memory or select the Sandbox bootstrap', async () => {
  expect(MANUAL_FIRST_C).toBe(true)
  expect(PHASE8B_MANUAL_FIRST).toBe(false)
  const fetcher = vi.spyOn(globalThis, 'fetch').mockRejectedValue(new Error('Unexpected network request'))
  const embed = vi.fn(async () => [])
  const eligible = vi.fn(() => true)
  __setMemoryEmbedFn(embed)
  const id = useMemoryStore.getState().addMemory({
    type: 'user', title: 'Synthetic legacy preference', description: 'LU legacy store fixture',
    content: 'Synthetic legacy memory remains available to the existing LU memory feature.',
    tags: [], source: 'synthetic-fixture',
  })
  expect(id).toBeTruthy()
  const context = useMemoryStore.getState().getMemoriesForPrompt('legacy memory', 8192, { eligible })
  expect(context).toContain('Synthetic legacy memory remains available')
  expect(eligible).toHaveBeenCalled()
  expect(fetcher).not.toHaveBeenCalled()
})

test('product build accepts only the frozen desktop profile', () => {
  expect(manualFirstProductDefine({ LU_PRODUCT_PROFILE: 'MANUAL_FIRST_C' })).toEqual({ __LU_MANUAL_FIRST_C__: 'true' })
  expect(manualFirstProductDefine({})).toEqual({ __LU_MANUAL_FIRST_C__: 'false' })
  expect(() => manualFirstProductDefine({ LU_PRODUCT_PROFILE: 'AUTOMATIC' })).toThrow('Unsupported')
  expect(() => manualFirstProductDefine({ LU_PRODUCT_PROFILE: 'MANUAL_FIRST_C', VITE_LU_BUILD_TARGET: 'mobile' })).toThrow('desktop only')
})
