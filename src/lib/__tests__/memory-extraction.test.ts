import { describe, it, expect } from 'vitest'
import {
  buildExtractionPrompt,
  parseExtractionResponse,
  buildResolutionPrompt,
  parseResolutionResponse,
} from '../memory-extraction'

// ── buildExtractionPrompt ──────────────────────────────────────

describe('buildExtractionPrompt', () => {
  it('returns system + user message array', () => {
    const messages = buildExtractionPrompt('Hello', 'Hi there', '')
    expect(messages).toHaveLength(2)
    expect(messages[0].role).toBe('system')
    expect(messages[1].role).toBe('user')
  })

  it('system prompt contains all 4 memory types', () => {
    const messages = buildExtractionPrompt('test', 'test', '')
    const sys = messages[0].content
    expect(sys).toContain('user')
    expect(sys).toContain('feedback')
    expect(sys).toContain('project')
    expect(sys).toContain('reference')
  })

  it('keeps existing memories in user-role evidence', () => {
    const existing = '- [user] Prefers dark mode\n- [project] Working on v2.0'
    const messages = buildExtractionPrompt('test', 'test', existing)
    expect(messages[0].content).not.toContain('Prefers dark mode')
    expect(messages[1].content).toContain('Prefers dark mode')
    expect(messages[0].content).not.toContain('Working on v2.0')
    expect(messages[1].content).toContain('Working on v2.0')
  })

  it('shows "None yet." when no existing memories', () => {
    const messages = buildExtractionPrompt('test', 'test', '')
    expect(messages[0].content).not.toContain('None yet.')
    expect(messages[1].content).toContain('None yet.')
  })

  it('user prompt contains user message and assistant response', () => {
    const messages = buildExtractionPrompt('What is React?', 'React is a JavaScript library...', '')
    const user = messages[1].content
    expect(user).toContain('What is React?')
    expect(user).toContain('React is a JavaScript library')
  })

  it('truncates long messages to 500 chars', () => {
    const longMsg = 'A'.repeat(1000)
    const messages = buildExtractionPrompt(longMsg, longMsg, '')
    const user = messages[1].content
    // Original was 1000 chars, should be truncated
    expect(user.length).toBeLessThan(1500)
  })
})

// ── parseExtractionResponse ────────────────────────────────────

describe('parseExtractionResponse', () => {
  it('parses valid JSON with shouldSave: true', () => {
    const response = '{"shouldSave": true, "memories": [{"type": "user", "title": "Dev role", "description": "User is a developer", "content": "The user is a software developer", "tags": ["role"]}]}'
    const result = parseExtractionResponse(response)
    expect(result.shouldSave).toBe(true)
    expect(result.memories).toHaveLength(1)
    expect(result.memories[0].type).toBe('user')
    expect(result.memories[0].title).toBe('Dev role')
    expect(result.memories[0].content).toBe('The user is a software developer')
    expect(result.memories[0].tags).toEqual(['role'])
  })

  it('parses shouldSave: false', () => {
    const result = parseExtractionResponse('{"shouldSave": false, "memories": []}')
    expect(result.shouldSave).toBe(false)
    expect(result.memories).toHaveLength(0)
  })

  it('handles JSON wrapped in markdown code block', () => {
    const response = 'Here is the analysis:\n```json\n{"shouldSave": true, "memories": [{"type": "feedback", "title": "No emojis", "content": "User does not want emojis", "tags": []}]}\n```'
    const result = parseExtractionResponse(response)
    expect(result.shouldSave).toBe(true)
    expect(result.memories[0].type).toBe('feedback')
  })

  it('handles JSON with preamble text', () => {
    const response = 'After analysis, I found:\n{"shouldSave": true, "memories": [{"type": "project", "title": "v2 migration", "content": "Working on v2", "tags": ["migration"]}]}'
    const result = parseExtractionResponse(response)
    expect(result.shouldSave).toBe(true)
    expect(result.memories[0].type).toBe('project')
  })

  it('returns fallback for garbage input', () => {
    expect(parseExtractionResponse('this is not json at all')).toEqual({ shouldSave: false, memories: [] })
    expect(parseExtractionResponse('')).toEqual({ shouldSave: false, memories: [] })
    expect(parseExtractionResponse('null')).toEqual({ shouldSave: false, memories: [] })
  })

  it('returns fallback for invalid JSON structure', () => {
    expect(parseExtractionResponse('{"foo": "bar"}')).toEqual({ shouldSave: false, memories: [] })
    expect(parseExtractionResponse('{"shouldSave": "yes"}')).toEqual({ shouldSave: false, memories: [] })
  })

  it('filters out memories with invalid type', () => {
    const response = '{"shouldSave": true, "memories": [{"type": "invalid_type", "title": "Bad", "content": "Bad type"}, {"type": "user", "title": "Good", "content": "Good type", "tags": []}]}'
    const result = parseExtractionResponse(response)
    expect(result.memories).toHaveLength(1)
    expect(result.memories[0].type).toBe('user')
  })

  it('filters out memories without title or content', () => {
    const response = '{"shouldSave": true, "memories": [{"type": "user", "title": "", "content": "No title"}, {"type": "user", "title": "No content", "content": ""}, {"type": "user", "title": "Valid", "content": "Valid content", "tags": []}]}'
    const result = parseExtractionResponse(response)
    expect(result.memories).toHaveLength(1)
    expect(result.memories[0].title).toBe('Valid')
  })

  it('truncates long titles to 60 chars', () => {
    const response = `{"shouldSave": true, "memories": [{"type": "user", "title": "${'A'.repeat(100)}", "content": "Test", "tags": []}]}`
    const result = parseExtractionResponse(response)
    expect(result.memories[0].title.length).toBeLessThanOrEqual(60)
  })

  it('truncates description to 120 chars', () => {
    const response = `{"shouldSave": true, "memories": [{"type": "user", "title": "Test", "description": "${'B'.repeat(200)}", "content": "Test", "tags": []}]}`
    const result = parseExtractionResponse(response)
    expect(result.memories[0].description.length).toBeLessThanOrEqual(120)
  })

  it('uses content as description fallback', () => {
    const response = '{"shouldSave": true, "memories": [{"type": "user", "title": "Test", "content": "Short content here", "tags": []}]}'
    const result = parseExtractionResponse(response)
    expect(result.memories[0].description).toBe('Short content here')
  })

  it('handles missing tags array gracefully', () => {
    const response = '{"shouldSave": true, "memories": [{"type": "user", "title": "Test", "content": "Content"}]}'
    const result = parseExtractionResponse(response)
    expect(result.memories[0].tags).toEqual([])
  })

  it('filters non-string tags', () => {
    const response = '{"shouldSave": true, "memories": [{"type": "user", "title": "Test", "content": "Content", "tags": ["valid", 123, null, "also_valid"]}]}'
    const result = parseExtractionResponse(response)
    expect(result.memories[0].tags).toEqual(['valid', 'also_valid'])
  })

  it('handles multiple valid memories', () => {
    const response = `{"shouldSave": true, "memories": [
      {"type": "user", "title": "Role", "content": "Developer", "tags": []},
      {"type": "feedback", "title": "Style", "content": "Prefers concise", "tags": []},
      {"type": "project", "title": "Goal", "content": "Building v2", "tags": []}
    ]}`
    const result = parseExtractionResponse(response)
    expect(result.memories).toHaveLength(3)
    expect(result.memories.map(m => m.type)).toEqual(['user', 'feedback', 'project'])
  })
})

// ── buildResolutionPrompt (Feature FF) ─────────────────────────

describe('buildResolutionPrompt', () => {
  it('returns system + user message array', () => {
    const messages = buildResolutionPrompt({ title: 'T', content: 'C' }, [])
    expect(messages).toHaveLength(2)
    expect(messages[0].role).toBe('system')
    expect(messages[1].role).toBe('user')
  })

  it('system prompt documents ADD / UPDATE / NOOP', () => {
    const sys = buildResolutionPrompt({ title: 'T', content: 'C' }, [])[0].content
    expect(sys).toContain('ADD')
    expect(sys).toContain('UPDATE')
    expect(sys).toContain('NOOP')
  })

  it('lists existing similar memories with their ids', () => {
    const messages = buildResolutionPrompt(
      { title: 'New', content: 'New content' },
      [
        { id: 'id-aaa', title: 'Old A', content: 'content A' },
        { id: 'id-bbb', title: 'Old B', content: 'content B' },
      ],
    )
    expect(messages[0].content).not.toContain('id-aaa')
    expect(messages[1].content).toContain('id-aaa')
    expect(messages[1].content).toContain('Old A')
    expect(messages[1].content).toContain('id-bbb')
  })

  it('shows "None." when there are no similar memories', () => {
    const evidence = buildResolutionPrompt({ title: 'T', content: 'C' }, [])[1].content
    expect(evidence).toContain('None.')
  })

  it('includes the new fact in the user message', () => {
    const user = buildResolutionPrompt({ title: 'Moved cities', content: 'User moved to Berlin' }, [])[1].content
    expect(user).toContain('Moved cities')
    expect(user).toContain('User moved to Berlin')
  })
})

// ── parseResolutionResponse (Feature FF) ───────────────────────

describe('parseResolutionResponse', () => {
  it('parses a plain ADD', () => {
    expect(parseResolutionResponse('{"action": "ADD"}')).toEqual({ action: 'ADD' })
  })

  it('parses NOOP', () => {
    expect(parseResolutionResponse('{"action": "NOOP"}')).toEqual({ action: 'NOOP' })
  })

  it('parses a valid UPDATE with targetId + mergedContent', () => {
    const r = parseResolutionResponse('{"action": "UPDATE", "targetId": "id-1", "mergedContent": "merged text"}')
    expect(r).toEqual({ action: 'UPDATE', targetId: 'id-1', mergedContent: 'merged text' })
  })

  it('is case-insensitive on the action', () => {
    expect(parseResolutionResponse('{"action": "noop"}').action).toBe('NOOP')
    expect(parseResolutionResponse('{"action": "update", "targetId": "x", "mergedContent": "y"}').action).toBe('UPDATE')
  })

  it('strips markdown code fences', () => {
    const r = parseResolutionResponse('```json\n{"action": "NOOP"}\n```')
    expect(r.action).toBe('NOOP')
  })

  it('handles preamble text before the JSON', () => {
    const r = parseResolutionResponse('Here is my decision:\n{"action": "ADD"}')
    expect(r.action).toBe('ADD')
  })

  it('downgrades UPDATE to ADD when targetId is missing', () => {
    expect(parseResolutionResponse('{"action": "UPDATE", "mergedContent": "x"}')).toEqual({ action: 'ADD' })
  })

  it('downgrades UPDATE to ADD when mergedContent is missing/empty', () => {
    expect(parseResolutionResponse('{"action": "UPDATE", "targetId": "id-1"}')).toEqual({ action: 'ADD' })
    expect(parseResolutionResponse('{"action": "UPDATE", "targetId": "id-1", "mergedContent": "  "}')).toEqual({ action: 'ADD' })
  })

  it('rejects an UPDATE targetId not in the validIds allowlist', () => {
    const r = parseResolutionResponse(
      '{"action": "UPDATE", "targetId": "rogue", "mergedContent": "x"}',
      ['id-1', 'id-2'],
    )
    expect(r).toEqual({ action: 'ADD' })
  })

  it('accepts an UPDATE targetId that IS in the allowlist', () => {
    const r = parseResolutionResponse(
      '{"action": "UPDATE", "targetId": "id-2", "mergedContent": "merged"}',
      ['id-1', 'id-2'],
    )
    expect(r).toEqual({ action: 'UPDATE', targetId: 'id-2', mergedContent: 'merged' })
  })

  it('falls back to ADD on garbage / unknown action', () => {
    expect(parseResolutionResponse('not json')).toEqual({ action: 'ADD' })
    expect(parseResolutionResponse('')).toEqual({ action: 'ADD' })
    expect(parseResolutionResponse('{"action": "DELETE"}')).toEqual({ action: 'ADD' })
    expect(parseResolutionResponse('{"foo": "bar"}')).toEqual({ action: 'ADD' })
  })
})

// ── JSON extraction from chatty model output (2026-07-28) ────────────
//
// The old greedy /\{[\s\S]*\}/ spanned from the FIRST brace to the LAST one,
// so any brace in the surrounding prose swallowed the real object and the
// parse threw. The two callers then failed in opposite, silent ways:
// extraction saved nothing, resolution added a duplicate instead of merging.
describe('parsers survive prose around the JSON', () => {
  it('extracts the object when prose before it contains braces', () => {
    const res = parseExtractionResponse(
      'Here is the analysis {see below}:\n{"shouldSave": true, "memories": [' +
        '{"type": "user", "title": "Runs Arch", "content": "The user runs Arch Linux."}]}',
    )
    expect(res.shouldSave).toBe(true)
    expect(res.memories[0].title).toBe('Runs Arch')
  })

  it('extracts the object when prose follows it', () => {
    const res = parseExtractionResponse(
      '{"shouldSave": true, "memories": [{"type": "project", "title": "LU", "content": "Ships 2.6.0 on Friday."}]}\n' +
        'Let me know if you want {more detail}.',
    )
    expect(res.memories).toHaveLength(1)
    expect(res.memories[0].type).toBe('project')
  })

  it('still resolves UPDATE when the answer is wrapped in prose', () => {
    const decision = parseResolutionResponse(
      'Thinking {step 1}: this is the same fact.\n' +
        '{"action": "UPDATE", "targetId": "m1", "mergedContent": "merged text"}',
      ['m1'],
    )
    expect(decision.action).toBe('UPDATE')
    expect(decision.targetId).toBe('m1')
  })

  it('keeps returning the fallback when there is no JSON at all', () => {
    expect(parseExtractionResponse('nothing to remember here').shouldSave).toBe(false)
    expect(parseResolutionResponse('no idea {really}').action).toBe('ADD')
  })
})

/**
 * R5-25. `extractJsonObject` takes the FIRST balanced object that parses, and
 * `useMemory` never ran the response through the think splitter, so a brace pair
 * the model wrote while thinking out loud could be stored as the user's memory.
 * The three cases are the web's word for word
 * (the web app).
 */
describe('parseExtractionResponse, reasoning models', () => {
  it('strips a leading think block before the JSON', () => {
    const response = '<think>The user mentioned they are a nurse. That is worth saving.</think>\n{"shouldSave": true, "memories": [{"type": "user", "title": "Role", "content": "Works as a nurse", "tags": []}]}'
    const result = parseExtractionResponse(response)
    expect(result.shouldSave).toBe(true)
    expect(result.memories[0].title).toBe('Role')
  })

  it('rejects an unterminated think block (token budget died mid-think)', () => {
    const response = '<think>Let me consider whether {"shouldSave": true} applies here because'
    const result = parseExtractionResponse(response)
    expect(result.shouldSave).toBe(false)
    expect(result.memories).toEqual([])
  })

  it('ignores braces inside the think block', () => {
    const response = '<think>maybe {"shouldSave": true, "memories": []} hmm</think>{"shouldSave": false, "memories": []}'
    const result = parseExtractionResponse(response)
    expect(result.shouldSave).toBe(false)
  })

  it('HAUPTFALL: a memory the model only WEIGHED inside the think block is not saved', () => {
    // The discriminating case. The other three pass on the old code by luck:
    // their think blocks hold no object that survives the shape check, so the
    // first balanced object that parses happens to be the real answer anyway.
    // Here the thought is a complete, well-formed extraction result, so without
    // the strip the model's musing becomes the user's memory.
    const response = '<think>Maybe {"shouldSave": true, "memories": [{"type": "user", "title": "Guess", "description": "Guess", "content": "A stray thought", "tags": []}]} would do.</think>{"shouldSave": false, "memories": []}'
    const result = parseExtractionResponse(response)
    expect(result.shouldSave).toBe(false)
    expect(result.memories).toEqual([])
  })

  it('NEGATIVKONTROLLE: an answer without a think block behaves exactly as before', () => {
    const result = parseExtractionResponse('{"shouldSave": true, "memories": [{"type": "user", "title": "Role", "content": "Works as a nurse", "tags": []}]}')
    expect(result.shouldSave).toBe(true)
    expect(result.memories[0].content).toBe('Works as a nurse')
  })
})

describe('what the extraction is told to leave out', () => {
  it('a failed or denied tool is not a memory, and neither is an instruction about memories', async () => {
    const { buildExtractionPrompt } = await import('../memory-extraction')
    const system = buildExtractionPrompt('Write shopping.txt', 'The file tool failed.', '')[0].content
    // Seen on the box: one denied approval became "The file_write and
    // shell_execute tools are failing in this environment", and every later
    // voice session read that as a fact.
    expect(system).toMatch(/Do NOT save that a tool, a file or the app failed, was denied or is unavailable/)
    expect(system).toMatch(/Do NOT save instructions about what to remember/)
  })
})
