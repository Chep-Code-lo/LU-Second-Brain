// @vitest-environment jsdom
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import template from '../../../src-tauri/memory-pilot/ui/inspector.html?raw'
import { bindInspector } from '../../../src-tauri/memory-pilot/ui/inspector.js'

const input = (id: string) => document.getElementById(id) as HTMLInputElement
const panel = { owner:'synthetic', room:'alpha-a', scope:{project:'pilot'}, mode:'manual', task:'summary', interval:60000, next:0, budget:{workers:1}, jobs:[{id:'job',revision:'2',task:'summary',state:'paused',reason:'foreground-activity'}], proposals:[{id:'proposal',revision:'4',kind:'conflict',reason:'competing-correction',state:'pending'}] }
let close: (()=>Promise<unknown>) | undefined
async function settle() { for (let i=0;i<12;i++) await Promise.resolve() }
async function click(id:string) { input(id).click(); await settle() }
beforeEach(()=>{document.body.innerHTML=new DOMParser().parseFromString(template,'text/html').body.innerHTML})
afterEach(async()=>{await close?.();vi.useRealTimers()})

test('Dream permission is independently requested and locked on a room change', async()=>{
  const grant={generation:3,token:'opaque-fixture'}
  const invoke=vi.fn(async(cmd:string,_args:Record<string,unknown>)=>cmd==='chat_open'?grant:panel)
  close=bindInspector(document,invoke)
  await click('approve');expect(input('dreaming').hidden).toBe(true)
  input('dreamOpt').checked=true;input('index').checked=true;await click('approve')
  expect(invoke).toHaveBeenCalledWith('chat_open',expect.objectContaining({dream:true,learning:false,room:'alpha-a'}))
  expect(input('dreamNotice').textContent).toContain('pilot')
  expect(input('dreamRecords').textContent).toContain('foreground-activity')
  expect(document.body.textContent).not.toContain('opaque-fixture')
  input('room').dispatchEvent(new Event('change'));await settle()
  expect(input('dreaming').disabled).toBe(true);expect(input('dreamRecords').children.length).toBe(0)
})
test('review sends the expected revision and renders source excerpts as inert text', async()=>{
  const invoke=vi.fn(async(cmd:string,_args:Record<string,unknown>)=>cmd==='chat_open'?{generation:1}:cmd==='dream_inspect'?{verification:'proposal-only',loss:'extract',evidence:[{statement:'<em>synthetic</em>',event:'evt'}]}:panel)
  close=bindInspector(document,invoke);input('dreamOpt').checked=true;input('index').checked=true;await click('approve')
  const action=(text:string)=>Array.from(input('dreamRecords').querySelectorAll('button')).find(b=>b.textContent===text)!.click()
  action('Inspect evidence');await settle()
  expect(input('dreamRecords').textContent).toContain('<em>synthetic</em>')
  expect(input('dreamRecords').querySelector('em')).toBeNull()
  action('Reject proposal');await settle()
  expect(invoke).toHaveBeenCalledWith('dream_review',expect.objectContaining({id:'proposal',revision:4,accept:false}))
})
test('discard a delayed panel result and stop synthetic wakes after lock',async()=>{
  vi.useFakeTimers()
  let deliver: ((v:unknown)=>void)|undefined
  const invoke=vi.fn(async(cmd:string,_args:Record<string,unknown>)=>cmd==='chat_open'?{generation:1}:cmd==='dream_panel'?new Promise(resolve=>{deliver=resolve}):null)
  close=bindInspector(document,invoke);input('dreamOpt').checked=true;input('index').checked=true;await click('approve')
  await click('lock');deliver?.({...panel,mode:'scheduled'});await settle()
  await vi.advanceTimersByTimeAsync(15000)
  expect(invoke.mock.calls.filter(([cmd])=>cmd==='dream_pulse')).toHaveLength(0)
  expect(input('dreamNotice').textContent).toBe('')
})
