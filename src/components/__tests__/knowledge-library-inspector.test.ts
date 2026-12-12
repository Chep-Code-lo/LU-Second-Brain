// @vitest-environment jsdom
import { beforeEach, afterEach, test, expect, vi } from 'vitest'
import template from '../../../src-tauri/memory-pilot/ui/inspector.html?raw'
import { bindInspector } from '../../../src-tauri/memory-pilot/ui/inspector.js'

const field=(id:string)=>document.getElementById(id) as HTMLInputElement
async function settle(){for(let i=0;i<16;i++)await Promise.resolve()}
async function click(id:string){field(id).click();await settle()}
async function choose(label:string){Array.from(field('libraryRecords').querySelectorAll('button')).find(b=>b.textContent===label)!.click();await settle()}
const documentRow={id:'doc1',name:'Atlas',revision:2,status:'indexed',chunks:1}
const list={owner:'pilot',room:'alpha-a',scope:'project',bytes:100,documents:[documentRow]}
const citation={document:'doc1',name:'Atlas',revision:2,chunk:'c2',start:0,end:10,hash:'fixture-digest',text:'<b>untrusted</b>'}
let close:(()=>Promise<unknown>)|undefined
beforeEach(()=>{document.body.innerHTML=new DOMParser().parseFromString(template,'text/html').body.innerHTML})
afterEach(async()=>{await close?.()})
async function open(invoke:(command:string,args:Record<string,unknown>)=>Promise<unknown>){close=bindInspector(document,invoke);field('index').checked=true;field('libOpt').checked=true;await click('approve')}
test('grant, source preview and revision-bound review',async()=>{
  const invoke=vi.fn(async (cmd:string,_args:unknown)=>({chat_open:{generation:2},library_files:['atlas.md'],library_list:list,library_detail:{...documentRow,chunks:[citation],candidates:[['ref','node','Atlas','topic','pending','4']]}}[cmd]))
  await open(invoke);expect(invoke).toHaveBeenCalledWith('chat_open',expect.objectContaining({library:true,index:true}))
  await choose('Inspect document');expect(field('libraryRecords').textContent).toContain('<b>untrusted</b>');expect(field('libraryRecords').querySelector('b')).toBeNull()
  await choose('Review source');expect(invoke).toHaveBeenCalledWith('graph_change',expect.objectContaining({action:{op:'review-source',id:'ref',revision:4,accept:true}}))
  await click('libImport');expect(invoke).toHaveBeenCalledWith('library_import',expect.objectContaining({file:'atlas.md',expected:2}))
})
test('graph filters, bounded neighbors and relationship review use the selected node',async()=>{
  const invoke=vi.fn(async(cmd:string,_args:unknown)=>({chat_open:{generation:1},library_files:[],library_list:list,graph_search:[['n','Java','technology','language']],graph_node:{id:'n',label:'Java',kind:'technology',verification:'reviewed-evidence',sources:[citation],edges:[['edge','n','target','DEPENDS_ON','pending','3','c2','']]},graph_walk:{edges:[],nodes:[{id:'n',label:'Java',kind:'technology'}]}}[cmd]))
  await open(invoke);field('libKind').value='technology';field('libRelation').value='DEPENDS_ON';field('libQuery').value='Java';await click('libGraph')
  expect(invoke).toHaveBeenCalledWith('graph_search',expect.objectContaining({query:'Java',kind:'technology'}))
  await choose('Java · technology · language');await choose('Reject relationship')
  expect(invoke).toHaveBeenCalledWith('graph_change',expect.objectContaining({action:{op:'review-edge',id:'edge',revision:3,accept:false}}))
  await choose('Expand neighbors');expect(invoke).toHaveBeenCalledWith('graph_walk',expect.objectContaining({id:'n',limits:{depth:1},relation:'DEPENDS_ON'}))
})
test('late responses cannot repopulate a locked or switched library',async()=>{
  let release:((v:unknown)=>void)|undefined
  const invoke=vi.fn(async(cmd:string,_args:unknown)=>cmd==='chat_open'?{generation:1}:cmd==='library_files'?['atlas.md']:cmd==='library_list'?new Promise(resolve=>{release=resolve}):undefined)
  await open(invoke);field('room').dispatchEvent(new Event('change'));release?.(list);await settle()
  expect(field('library').hidden).toBe(true);expect(field('libraryRecords').textContent).toBe('');expect(field('libraryNotice').textContent).toBe('')
})
