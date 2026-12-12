use super::*;
use std::{fs::{File, OpenOptions}, io::Read, os::windows::{fs::OpenOptionsExt,io::AsRawHandle,process::CommandExt},path::{Path,PathBuf},process::{Command,Stdio},time::{Duration,Instant}};
#[path="parser_io.rs"]
mod parser_io;
#[derive(Deserialize)]
pub(super) struct Spec {pub name:String,pub slot:String,pub mime:String,pub size:usize,pub digest:String,pub parsed_digest:Option<String>}
pub(super) fn catalog()->Vec<Spec>{serde_json::from_str(include_str!("../../fixtures/catalog.json")).expect("checked synthetic catalogue")}
const MAX_FILE:usize=128*1024;
pub(super) const MAX_EXTRACT:usize=64*1024;
pub(super) fn root(dir:&Path)->R<&Path>{
    let profile=dir.parent().ok_or("isolated profile required")?;
    if profile.file_name().and_then(|n|n.to_str())!=Some("phase-8b-profile") || dir.file_name().and_then(|n|n.to_str())!=Some("synthetic-documents"){return Err("isolated fixture directory required".into())}
    crate::repository::safe(dir)?;Ok(profile)
}
// Validate the actual opened object before reading any bytes. Deny reparse points and hard links.
fn opened(path:&Path)->R<File>{
    use std::os::windows::ffi::OsStringExt;
    #[repr(C)] struct Info{attrs:u32,times:[u32;6],volume:u32,size:[u32;2],links:u32,index:[u32;2]}
    #[link(name="kernel32")] extern "system"{
        fn GetFinalPathNameByHandleW(handle:*mut std::ffi::c_void,out:*mut u16,size:u32,flags:u32)->u32;
        fn GetFileInformationByHandle(handle:*mut std::ffi::c_void,info:*mut Info)->i32;
    }
    crate::repository::safe(path)?;
    let f=OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(path).map_err(|_|"fixture unavailable")?;
    let mut info=Info{attrs:0,times:[0;6],volume:0,size:[0;2],links:0,index:[0;2]};
    let mut buf=vec![0u16;32768];let handle=f.as_raw_handle();
    if unsafe{GetFileInformationByHandle(handle,&mut info)}==0 || info.attrs&(0x400|0x10)!=0 || info.links!=1{return Err("indirect fixture denied".into())}
    let n=unsafe{GetFinalPathNameByHandleW(handle,buf.as_mut_ptr(),buf.len() as u32,0)} as usize;
    if n==0||n>=buf.len(){return Err("fixture identity unavailable".into())}
    let final_path=PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
    let normalized:PathBuf=path.components().collect();
    let expected=PathBuf::from(format!(r"\\?\{}",normalized.display()));
    if final_path!=expected{return Err("fixture containment failed".into())}
    Ok(f)
}
fn bytes(path:&Path,limit:usize)->R<Vec<u8>>{
    let f=opened(path)?;if f.metadata().map_err(|_|"fixture unavailable")?.len()>limit as u64{return Err("fixture size limit".into())}
    let mut data=vec![];f.take(limit as u64+1).read_to_end(&mut data).map_err(|_|"fixture read error")?;
    if data.len()>limit{return Err("fixture size limit".into())}Ok(data)
}
#[derive(Deserialize)]
struct Parsed{pages:Vec<String>,parser:String}
fn binary(dir:&Path,s:&Spec,raw:&[u8],check:&impl Fn()->R<()>)->R<Parsed>{
    let base=root(dir)?;let helper=base.join("node/source/src-tauri/memory-pilot/fixtures/parse.cjs");
    let node=base.join("parser-runtime/node.exe");let guard=base.join("fixtures/network-deny-attributed.cjs");
    // Hold the executable open without write/delete sharing through process creation.
    let mut executable=opened(&node)?;let mut hasher=Sha256::new();let mut buf=[0u8;65536];
    loop{let n=executable.read(&mut buf).map_err(|_|"parser identity unavailable")?;if n==0{break}hasher.update(&buf[..n]);check()?;}
    if format!("{:x}",hasher.finalize())!="247e9693d316da9857e44990e5e11709f596f18112251b8026ec6eed80bdf38a" ||
        bytes(&helper,16384)?!=include_bytes!("../../fixtures/parse.cjs") || bytes(&helper.with_file_name("catalog.json"),8192)?!=include_bytes!("../../fixtures/catalog.json") ||
        sha(&bytes(&guard,8192)?)!="0f31117e4743f0a7a4276caef9a26a7c425b41942796c974f87c3049c086537a"{return Err("untrusted parser bundle".into())}
    let mut cmd=Command::new(node);
    cmd.env_clear().env("SystemRoot",std::env::var_os("SystemRoot").ok_or("missing system root")?)
       .env("TEMP",base.join("temp")).env("TMP",base.join("temp")).env("USERPROFILE",base.join("home"))
       .env("LOCALAPPDATA",base.join("local")).env("APPDATA",base.join("appdata")).env("LU_NETWORK_DENIALS",base.join("results/network-denials.txt"))
       .current_dir(base.join("temp")).creation_flags(0x08000000).args(["--max-old-space-size=96","--require"]).arg(guard).arg(helper).arg(&s.name)
       .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    check()?;
    let deadline=Instant::now()+Duration::from_secs(8);
    let child=cmd.spawn().map_err(|_|"isolated parser unavailable")?;
    let out=parser_io::exchange(child,raw,deadline,check)?;
    check()?;
    // PDF.js can write environment warnings before the single JSON result.
    let value:Parsed=serde_json::from_slice(out.rsplit(|b|*b==b'\n').next().ok_or("missing parser result")?).map_err(|_|"invalid parser result")?;
    if value.pages.len()!=1 || Some(sha(value.pages.join("\n").as_bytes()))!=s.parsed_digest{return Err("unverified parser result".into())}
    Ok(value)
}
pub(super) struct Chunk{pub start:usize,pub end:usize,pub section:String,pub page:Option<usize>,pub text:String}
pub(super) struct Document{pub spec:Spec,pub parser:String,pub chunks:Vec<Chunk>}
pub(super) fn parse(dir:&Path,name:&str,size:usize,overlap:usize,check:impl Fn()->R<()>)->R<Document>{
    root(dir)?;let spec=catalog().into_iter().find(|v|v.name==name).ok_or("unknown synthetic fixture")?;
    if !(128..=2048).contains(&size)||overlap>size/4{return Err("invalid chunk limits".into())}
    let data=bytes(&dir.join(&spec.name),MAX_FILE)?;
    if data.len()!=spec.size||sha(&data)!=spec.digest{return Err("fixture bytes or type changed".into())}
    check()?;
    let paged=name.ends_with(".pdf");
    let parsed=if spec.parsed_digest.is_some(){binary(dir,&spec,&data,&check)?}else{
        let s=std::str::from_utf8(&data).map_err(|_|"invalid UTF-8")?;
        if s.starts_with("%PDF-")||s.starts_with("PK\x03\x04")||s.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t')){return Err("text MIME mismatch".into())}
        Parsed{pages:vec![s.to_owned()],parser:"utf8/1".into()}
    };
    chunk(spec,parsed,size,overlap,paged,check)
}
pub(super) fn selected_text(spec:Spec,raw:&[u8],size:usize,overlap:usize,check:impl Fn()->R<()>)->R<Document>{
    if !(128..=2048).contains(&size)||overlap>size/4{return Err("invalid chunk limits".into())}
    if raw.len()>MAX_FILE||spec.size!=raw.len()||spec.digest!=sha(raw){return Err("selected source changed".into())}
    if !matches!(spec.mime.as_str(),"text/plain"|"text/markdown"|"text/x-rust"){return Err("selected format unavailable".into())}
    let body=std::str::from_utf8(raw).map_err(|_|"selected file is not UTF-8")?;
    if body.starts_with("%PDF-")||body.starts_with("PK\x03\x04")||body.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t')){return Err("selected text MIME mismatch".into())}
    text(body,MAX_EXTRACT)?;check()?;
    chunk(spec,Parsed{pages:vec![body.into()],parser:"selected-utf8/1".into()},size,overlap,false,check)
}
fn chunk(spec:Spec,parsed:Parsed,size:usize,overlap:usize,paged:bool,check:impl Fn()->R<()>)->R<Document>{
    let mut chunks=vec![];let mut base=0;
    for (page,body) in parsed.pages.iter().enumerate(){
        text(body,MAX_EXTRACT)?;let mut start=0;let mut section=String::new();
        while start<body.len(){
            check()?;let mut end=(start+size).min(body.len());while !body.is_char_boundary(end){end-=1;}
            if end<body.len(){let slice=&body[start..end];if let Some(n)=slice.rfind('\n').filter(|n|*n>overlap){end=start+n+1;}}
            let value=&body[start..end];let heading=value.lines().find(|s|s.starts_with('#')||s.starts_with("fn "));
            if let Some(line)=heading{section=line.trim_start_matches('#').trim().chars().take(96).collect();}
            chunks.push(Chunk{start:base+start,end:base+end,section:section.clone(),page:if paged{Some(page+1)}else{None},text:value.into()});
            if chunks.len()>128{return Err("chunk bound".into())}
            if end==body.len(){break}
            let mut next=end-overlap;while next<end&&!body.is_char_boundary(next){next+=1}start=next.max(start+1);
        }base+=body.len()+1;
    }Ok(Document{spec,parser:parsed.parser,chunks})
}
