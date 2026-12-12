// Invoked only for hash-approved PDF/DOCX bytes, in the isolated pilot process.
'use strict';
const fs=require('node:fs');
const {pathToFileURL}=require('node:url');
const {createHash}=require('node:crypto');
const catalog=require('./catalog.json');
async function main() {
  const name=process.argv[2];
  const spec=catalog.find(s=>s.name===name && s.parsed_digest);
  if (!spec) throw Error('unsupported binary fixture');
  const data=fs.readFileSync(0);
  const digest=b=>createHash('sha256').update(b).digest('hex');
  if(data.length!==spec.size || digest(data)!==spec.digest) throw Error('unapproved fixture');
  let pages,parser;
  if(name==='brief.pdf'){
    const pdfjs=await import(pathToFileURL(require.resolve('pdfjs-dist/legacy/build/pdf.mjs')).href);
    pdfjs.GlobalWorkerOptions.workerSrc=pathToFileURL(require.resolve('pdfjs-dist/legacy/build/pdf.worker.min.mjs')).href;
    const task=pdfjs.getDocument({data:new Uint8Array(data),useSystemFonts:false,useWasm:false,
      disableFontFace:true,isEvalSupported:false,disableAutoFetch:true,disableStream:true,disableRange:true,
      isOffscreenCanvasSupported:false,isImageDecoderSupported:false,verbosity:0});
    const doc=await task.promise;
    try {
      if(doc.numPages!==1) throw Error('page bound');
      const page=await doc.getPage(1);
      const content=await page.getTextContent();
      pages=[content.items.map(x=>x.str||'').join(' ').trim()];
    } finally {await task.destroy();}
    parser='pdfjs/'+pdfjs.version;
  } else {
    const mammoth=require('mammoth');
    pages=[(await mammoth.extractRawText({buffer:data},{externalFileAccess:false})).value.trim()];
    parser='mammoth/'+require('mammoth/package.json').version;
  }
  if(digest(pages.join('\n'))!==spec.parsed_digest)throw Error('unexpected parser result');
  process.stdout.write(JSON.stringify({pages,parser}));
}
main().catch(()=>{process.exitCode=1;});
