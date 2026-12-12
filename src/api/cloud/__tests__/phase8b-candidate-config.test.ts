import { createHash } from 'node:crypto'
import { afterEach, expect, test, vi } from 'vitest'

const variables = ['VITE_LU_CLOUD_URL', 'VITE_LU_SUPABASE_URL', 'VITE_LU_SUPABASE_ANON_KEY'] as const
const baselineHashes = {
  "CLOUD_BASE": "0806446f6c168c09005761b476fd3bb655b78204888e4607f97e59d7fdebd478",
  "SUPABASE_URL": "1ce2ef6280c3ce9f3285f671126956966d832dd61efe33ab6219de29b1bf6598",
  "SUPABASE_ANON_KEY": "0a042709d22d4631f81ffbf9d9afb039149175004e74b1ef7b74fd15c22e068b"
}
const digest = (value: string) => createHash('sha256').update(value).digest('hex')

afterEach(() => { vi.unstubAllEnvs(); vi.unstubAllGlobals(); vi.resetModules() })

async function load(candidate: boolean | undefined, overrides: readonly (string | undefined)[] = []) {
  vi.resetModules()
  vi.stubGlobal('__LU_PHASE8B_MANUAL_FIRST__', candidate)
  variables.forEach((name, index) => vi.stubEnv(name, overrides[index]))
  return import('../config')
}

const values = (config: Awaited<ReturnType<typeof load>>) => [config.CLOUD_BASE, config.SUPABASE_URL, config.SUPABASE_ANON_KEY]
const synthetic = ['https://synthetic-cloud.invalid', 'https://synthetic-project.invalid', 'SYNTHETIC_NOT_A_KEY'] as const

test('candidate has no built-in cloud endpoint or public API token', async () => {
  expect(values(await load(true))).toEqual(['', '', ''])
})

test('candidate ignores cloud endpoints and keys supplied as build environment overrides', async () => {
  expect(values(await load(true, synthetic))).toEqual(['', '', ''])
})

test('normal build keeps the exact existing built-in configuration', async () => {
  const config = await load(false)
  for (const name of ['CLOUD_BASE', 'SUPABASE_URL', 'SUPABASE_ANON_KEY'] as const) {
    expect(digest(config[name])).toBe(baselineHashes[name])
  }
})

test('normal build keeps environment overrides', async () => {
  expect(values(await load(false, synthetic))).toEqual([...synthetic])
})

test('an absent candidate compile flag keeps the existing normal defaults', async () => {
  const config = await load(undefined)
  for (const name of ['CLOUD_BASE', 'SUPABASE_URL', 'SUPABASE_ANON_KEY'] as const) {
    expect(digest(config[name])).toBe(baselineHashes[name])
  }
})

test('normal build preserves intentional empty overrides instead of falling back', async () => {
  expect(values(await load(false, ['', '', '']))).toEqual(['', '', ''])
})
