import { describe, expect, it } from 'vitest'
import type { Connect } from 'vite'
import { createLocalApiGuard } from '../guard'
import { registerRemoteStubs } from '../remote-stubs'
import { anfrage, sammleRouten } from './echte-anfrage'

const routes = sammleRouten(registerRemoteStubs)
const error = 'This needs the installed desktop app. The plain vite dev server has no Rust backend.'
const body = { error, devModeOnly: true }
const headers = { 'Content-Type': 'application/json', 'x-locally-uncensored': 'true' }
const cases = [
  ['read_document_journal', '/local-api/read-document-journal'],
  ['replace_document_journal', '/local-api/replace-document-journal'],
] as const

function guarded(path: string): Connect.NextHandleFunction {
  const handler = routes.get(path)
  if (!handler) throw new Error(`Missing journal dev route: ${path}`)
  const guard = createLocalApiGuard(5273)
  return (req, res, next) => guard(req, res, () => handler(req, res, next))
}

describe.each(cases)('%s stays native-only in browser development', (_command, path) => {
  it('answers HTTP 501 JSON over the real dev handler instead of 404 or an empty journal', async () => {
    const response = await anfrage(guarded(path), {
      method: 'POST', headers,
      body: JSON.stringify({ scope: '["device",null,null,"synthetic-room"]', generation: 1, expected: null, data: '{}' }),
    })
    expect(response.status).toBe(501)
    expect(response.headers['content-type']).toBe('application/json')
    expect(response.json()).toEqual(body)
  })

  it('cannot establish journal authority from a body or query, including malformed JSON', async () => {
    for (const payload of [
      '{',
      JSON.stringify({ scope: 'synthetic-room', generation: 1, caller: 'main', owner: 'synthetic-owner',
        proof: 'renderer-supplied', head: 'renderer-supplied', path: 'synthetic-journal.json', expected: null, data: 'synthetic-document' }),
    ]) {
      const response = await anfrage(guarded(path), { method: 'POST', headers,
        url: '/?scope=synthetic-room&generation=1&caller=main', body: payload })
      expect(response.status).toBe(501)
      expect(response.json()).toEqual(body)
      expect(response.text).not.toContain('synthetic-document')
    }
  })

  it('keeps the existing CSRF and origin guard in front of the desktop-only refusal', async () => {
    const missingMarker = await anfrage(guarded(path), { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{}' })
    expect(missingMarker.status).toBe(403)
    const invalidOrigin = await anfrage(guarded(path), { method: 'POST', headers: { ...headers, Origin: 'https://example.invalid' }, body: '{}' })
    expect(invalidOrigin.status).toBe(403)
  })

})
