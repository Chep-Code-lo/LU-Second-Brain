import { describe, it, expect } from 'vitest'
import { readFileSync } from 'node:fs'
import ts from 'typescript'
import { selectRelevantTools, applyMaxTools } from '../tool-selection'
import { COMPACT_MAX_TOOLS, COMPACT_PREFER } from '../agent-profile'
import { TOOL_SEARCH_DEF, clearUnlockedTools, runToolSearch, withToolSearch } from '../tool-search'
import type { MCPToolDefinition, PermissionMap, ToolCategory } from '../../api/mcp/types'

// Exercise the ACTUAL expression in useCodex, not a copied replacement.
function actualCompactExpression() {
  const text = readFileSync(new URL('../../hooks/useCodex.ts', import.meta.url), 'utf8')
  const file = ts.createSourceFile('useCodex.ts', text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS)
  let expression = ''
  function visit(n: ts.Node) {
    if (ts.isConditionalExpression(n) && n.condition.getText(file) === 'compactRun'
      && ts.isCallExpression(n.whenTrue) && n.whenTrue.expression.getText(file) === 'applyMaxTools') {
      expression = n.whenTrue.getText(file)
    }
    ts.forEachChild(n, visit)
  }
  visit(file)
  if (!expression) throw new Error('Production compact routing expression not found')
  return new Function('selectRelevantTools','applyMaxTools','COMPACT_MAX_TOOLS','COMPACT_PREFER','lastUserMsg','codexTools','permissions','reaText', `return (${expression})`) as (...args: unknown[]) => MCPToolDefinition[]
}
const tool = (name: string, category: ToolCategory, external = false): MCPToolDefinition => ({
  name, category, source: external ? 'external' : 'builtin',
  ...(external ? { serverId: 'htb-server', serverName: 'HTB WSL Guarded' } : {}),
  description: `${name} tool`, inputSchema: { type: 'object', properties: {}, required: [] },
})
const catalog = [
  ...['file_read','file_write','file_edit'].map(n => tool(n,'filesystem')),
  tool('todo_write','system'), tool('file_list','filesystem'), tool('file_search','filesystem'),
  tool('shell_execute','terminal'), tool('web_search','web'), tool('web_fetch','web'),
  ...['delegate_task','check_tasks','message_agent'].map(n => tool(n,'system')),
  ...['lab_status','tcp_connect_scan','elf_headers'].map(n => tool(n,'mcp',true)),
]
const permissions = Object.fromEntries(['filesystem','terminal','desktop','web','system','image','video','workflow','mcp'].map(n => [n,'confirm'])) as PermissionMap
const instruction = 'Bạn đang ở Agent Mode và có MCP server tên HTB WSL Guarded. Hãy gọi công cụ MCP lab_status đúng một lần. Không gọi file_read, terminal, shell, web hoặc công cụ khác.'
const route = (text=instruction, perms=permissions) => actualCompactExpression()(selectRelevantTools,applyMaxTools,COMPACT_MAX_TOOLS,COMPACT_PREFER,text,catalog.filter(t => perms[t.category] !== 'blocked'),perms,text)

describe('Coding Agent compact cap preserves explicitly named MCP tools', () => {
  it('does not drop lab_status from the actual production expression', () => {
    expect(route().map(t=>t.name)).toContain('lab_status')
  })
  it('keeps explicit MCP names case-insensitively', () => {
    expect(route(instruction.replaceAll('lab_status','LAB_STATUS')).map(t=>t.name)).toContain('lab_status')
  })
  it('does not offer blocked MCP tools', () => {
    expect(route(instruction,{...permissions,mcp:'blocked'}).map(t=>t.name)).not.toContain('lab_status')
  })
  it('tool_search remains a working recovery path without disabling the cap', () => {
    const conv='regression-htb';clearUnlockedTools(conv)
    const initial=catalog.filter(t=>t.source==='builtin')
    const result=runToolSearch(conv,{query:'lab_status'},catalog,new Set(initial.map(t=>t.name)))
    expect(result).toContain('Added to your tool list for the next step:')
    const recovered=withToolSearch(initial,catalog,conv,TOOL_SEARCH_DEF)
    expect(recovered.find(t=>t.name==='lab_status')?.inputSchema).toEqual({type:'object',properties:{},required:[]})
    clearUnlockedTools(conv)
  })
})
