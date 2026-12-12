// @vitest-environment jsdom
import { useCloudAuthStore } from '../../stores/cloudAuthStore'
import { registerNewTranscript } from '../transcript-lineage'
import { useChatStore } from '../../stores/chatStore'
/**
 * Chat Export Tests
 * Run: npx vitest run src/lib/__tests__/chat-export.test.ts
 */
import { describe, it, expect } from 'vitest'
import { exportAsMarkdown, exportAsJSON } from '../chat-export'
import type { Conversation } from '../../types/chat'

const mockConversation: Conversation = {
  id: 'test-123',
  title: 'Test Chat',
  model: 'hermes3:8b',
  systemPrompt: 'You are a helpful assistant.',
  createdAt: 1712160000000,
  updatedAt: 1712160000000,
  messages: [
    { id: 'm1', role: 'user', content: 'Hello!', timestamp: 1712160001000 },
    { id: 'm2', role: 'assistant', content: 'Hi there!', timestamp: 1712160002000, thinking: 'User said hello, I should greet back.' },
    { id: 'm3', role: 'user', content: 'What is 2+2?', timestamp: 1712160003000 },
    { id: 'm4', role: 'assistant', content: 'The answer is 4.', timestamp: 1712160004000 },
  ],
}

useCloudAuthStore.setState({status:'signed-out',user:null})
registerNewTranscript('test-123')

describe('exportAsMarkdown', () => {
  it('includes title and model', () => {
    const md = exportAsMarkdown(mockConversation)
    expect(md).toContain('# Test Chat')
    expect(md).toContain('hermes3:8b')
  })

  it('includes system prompt', () => {
    const md = exportAsMarkdown(mockConversation)
    expect(md).toContain('## System Prompt')
    expect(md).toContain('You are a helpful assistant.')
  })

  it('includes all messages with roles', () => {
    const md = exportAsMarkdown(mockConversation)
    expect(md).toContain('### You')
    expect(md).toContain('### Assistant')
    expect(md).toContain('Hello!')
    expect(md).toContain('Hi there!')
    expect(md).toContain('The answer is 4.')
  })

  it('includes thinking blocks', () => {
    const md = exportAsMarkdown(mockConversation)
    expect(md).toContain('Thinking')
    expect(md).toContain('User said hello')
  })

  it('withholds a transcript containing tool output from both portable formats', () => {
    const derived = {...mockConversation, messages:mockConversation.messages.map(m => ({...m, toolCallSummary:'fixture result'}))}
    expect(() => exportAsJSON(derived)).toThrow(/protected/)
    expect(() => exportAsMarkdown(derived)).toThrow(/protected/)
  })

  it('includes tool call summaries', () => {
    useCloudAuthStore.setState({ status: 'signed-out', user: null })
    const chat = useChatStore.getState()
    const id = chat.createConversation('hermes3:8b', '')
    chat.addMessage(id, { id: 'ordinary-tool-answer', role: 'assistant', content: 'The answer is 4.', timestamp: 1712160004000, toolCallSummary: 'calculator(2+2) = 4' })
    const conversation = useChatStore.getState().conversations.find(c => c.id === id)!
    expect(exportAsMarkdown(conversation)).toContain('calculator(2+2) = 4')
    expect(JSON.parse(exportAsJSON(conversation)).messages[0].toolCallSummary).toBe('calculator(2+2) = 4')
  })

  it('includes RAG sources', () => {
    useCloudAuthStore.setState({ status: 'signed-out', user: null })
    const chat = useChatStore.getState()
    const id = chat.createConversation('hermes3:8b', '')
    chat.addMessage(id, { id: 'ordinary-document-answer', role: 'assistant', content: 'The answer is 4.', timestamp: 1712160004000, sources: [{ documentName: 'math.pdf', chunkIndex: 0, preview: 'Synthetic ordinary document passage' }] })
    const conversation = useChatStore.getState().conversations.find(c => c.id === id)!
    expect(exportAsMarkdown(conversation)).toContain('math.pdf')
    expect(JSON.parse(exportAsJSON(conversation)).messages[0].sources).toEqual([{ documentName: 'math.pdf', chunkIndex: 0, preview: 'Synthetic ordinary document passage' }])
  })

  it('holds exports with RAG citations back at both format entry points', () => {
    const derived = {...mockConversation, messages:mockConversation.messages.map(m => ({...m, sources:[{documentName:'math.pdf',chunkIndex:0,preview:'Synthetic'}]}))}
    expect(() => exportAsMarkdown(derived)).toThrow(/protected/)
    expect(() => exportAsJSON(derived)).toThrow(/protected/)
  })

  it('handles conversation without system prompt', () => {
    const conv = { ...mockConversation, systemPrompt: '' }
    const md = exportAsMarkdown(conv)
    expect(md).not.toContain('## System Prompt')
  })
})

describe('exportAsJSON', () => {
  it('returns valid JSON', () => {
    const json = exportAsJSON(mockConversation)
    const parsed = JSON.parse(json)
    expect(parsed.id).toBe('test-123')
    expect(parsed.messages).toHaveLength(4)
  })

  it('preserves all fields', () => {
    const json = exportAsJSON(mockConversation)
    const parsed = JSON.parse(json)
    expect(parsed.title).toBe('Test Chat')
    expect(parsed.model).toBe('hermes3:8b')
    expect(parsed.messages[1].thinking).toBe('User said hello, I should greet back.')
    expect(parsed.messages[3].content).toBe('The answer is 4.')
  })
})

// 3.0.5: a chat that has no model names none in its export.
describe('a chat without a model', () => {
  const bare: Conversation = {
    ...mockConversation,
    model: '',
    messages: [{ id: 'm1', role: 'user', content: 'Hello!', timestamp: 1712160001000 }],
  }

  it('Markdown: the header keeps the date and drops the model', () => {
    const header = exportAsMarkdown(bare).split('\n')[1]
    expect(header).not.toContain('Model')
    expect(header).toBe(`_${new Date(bare.createdAt).toLocaleString()}_`)
  })

  it('JSON: no model field, everything else as it was', () => {
    const parsed = JSON.parse(exportAsJSON(bare))
    expect('model' in parsed).toBe(false)
    expect(parsed.id).toBe('test-123')
    expect(parsed.messages).toHaveLength(1)
  })

  it('NEGATIVE CONTROL: a chat with a model still names it in both', () => {
    expect(exportAsMarkdown(mockConversation).split('\n')[1]).toContain('_Model: hermes3:8b | ')
    expect(JSON.parse(exportAsJSON(mockConversation)).model).toBe('hermes3:8b')
  })
})
