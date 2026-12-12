//! Bounded, native-observed Windows Sandbox contract for the synthetic candidate.
//! No renderer, environment variable, receipt or claimed previous probe result
//! constructs this authority. It does not attest to a VM against an administrator.
use super::{CANDIDATE_APP_ID,Preflight,StorageRoot};
use crate::sql::R;
use serde::Serialize;
use std::{collections::{BTreeMap,BTreeSet},ffi::c_void,fs::{File,OpenOptions},io::{Read,Seek,SeekFrom},
    os::windows::{ffi::OsStringExt,fs::{OpenOptionsExt,MetadataExt},io::AsRawHandle},
    path::{Path,PathBuf},sync::{Mutex,OnceLock}};
use sha2::{Digest,Sha256};
type H=*mut c_void;
const BUNDLE:&str=r"C:\Phase8B-Candidate";
const IMAGE:&str=r"C:\Phase8B-Candidate\locally-uncensored.exe";
const HOST_BLOB_SHA:&str="6806065cd1788ce3912011cb6bde1b0cd9b4f4f162038b5c95895bcd0c10c93e";
const KILL:u32=0x2000;
const BREAKAWAY:u32=0x1800;

#[derive(Clone,Debug,Serialize)]
pub struct GuestRuntime {pub root:PathBuf,pub profile:PathBuf,pub webview2:PathBuf}
#[derive(Clone,Debug,Serialize)]
pub struct GuestObservation {
 pub account:String,pub sid:String,pub authentication_id:u64,pub session_id:u32,
 pub hypervisor_vendor:String,pub hypervisor_privileges_ebx:u32,pub child_partition_observed:bool,
 pub executable_sha256:String,pub manifest_sha256:String,pub volume_flags:u32,
 pub mapped_create_denied:bool,pub host_synthetic_dpapi_denied:bool,pub guest_dpapi_positive:bool,
 pub native_network_no_uplink:bool,pub nested_job_no_breakaway:bool,pub browser_ready:bool,
 pub known_folders_native_guest_owned:bool,
 pub browser_pid:Option<u32>,pub actual_webview2_udf:Option<PathBuf>,pub browser_image:Option<PathBuf>,pub browser_creation_file_time:Option<u64>,
 pub claim_boundary:&'static str,
}
#[derive(Clone,Debug,PartialEq,Eq)]
struct Identity {account:String,sid:String,auth:u64,session:u32}
struct Handle(usize);
impl Handle{fn raw(&self)->H{self.0 as H}}
impl Drop for Handle{fn drop(&mut self){if self.0!=0{unsafe{CloseHandle(self.raw());}}}}
struct Verified {paths:GuestRuntime,identity:Identity,known:BTreeMap<String,PathBuf>,job:Handle,
 files:Vec<(String,File,String)>,observation:GuestObservation,browser:Option<Handle>}
static VERIFIED:OnceLock<Mutex<Option<Verified>>>=OnceLock::new();
fn state()->&'static Mutex<Option<Verified>>{VERIFIED.get_or_init(||Mutex::new(None))}
fn error(name:&str)->String{format!("{name}; Win32={}",unsafe{GetLastError()})}
fn ok(value:bool,name:&str)->R<()>{if value{Ok(())}else{Err(error(name))}}
fn same(a:&Path,b:&Path)->bool{a.as_os_str().to_string_lossy().eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())}
fn safe(p:&Path)->R<()>{if !p.is_absolute()||p.as_os_str().to_string_lossy().starts_with(r"\\")||p.components().any(|x|matches!(x,std::path::Component::ParentDir|std::path::Component::CurDir)){return Err("native direct local path required".into());}crate::repository::safe(p)}

#[repr(C)]#[derive(Clone,Copy,Default)]struct Ft{lo:u32,hi:u32}
#[repr(C)]#[derive(Clone,Copy,Default)]struct Luid{lo:u32,hi:i32}
#[repr(C)]#[derive(Clone,Copy,Default)]struct Statistics{token:Luid,auth:Luid,expiration:i64,kind:u32,impersonation:u32,dynamic_charged:u32,dynamic_available:u32,groups:u32,privileges:u32,modified:Luid}
#[repr(C)]struct TokenUser{sid:H,attributes:u32}
#[repr(C)]#[derive(Clone,Copy,Default)]struct Guid{a:u32,b:u16,c:u16,d:[u8;8]}
#[repr(C)]struct IfRow{luid:u64,index:u32,guid:Guid,alias:[u16;257],description:[u16;257],physical_len:u32,physical:[u8;32],permanent:[u8;32],mtu:u32,kind:u32,tunnel:u32,media:u32,physical_medium:u32,access:u32,direction:u32,flags:u8,oper:u32,admin:u32,connect:u32,network:Guid,connection:u32,counters:[u64;20]}
#[repr(C)]struct IfTable{count:u32,rows:[IfRow;1]}
#[repr(C)]#[derive(Default)]struct BasicLimits{process_time:i64,job_time:i64,flags:u32,min_ws:usize,max_ws:usize,active:u32,affinity:usize,priority:u32,scheduling:u32}
#[repr(C)]#[derive(Default)]struct Limits{basic:BasicLimits,io:[u64;6],process_memory:usize,job_memory:usize,peak_process:usize,peak_job:usize}
#[repr(C)]struct Blob{len:u32,data:*mut u8}
#[repr(C)]#[derive(Default)]struct FileInfo{attrs:u32,times:[u32;6],volume:u32,size:[u32;2],links:u32,index:[u32;2]}
#[link(name="kernel32")]extern "system"{
 fn GetCurrentProcess()->H;fn GetCurrentProcessId()->u32;fn GetLastError()->u32;fn CloseHandle(h:H)->i32;
 fn OpenProcess(access:u32,inherit:i32,pid:u32)->H;fn WaitForSingleObject(h:H,ms:u32)->u32;
 fn QueryFullProcessImageNameW(h:H,flags:u32,out:*mut u16,len:*mut u32)->i32;
 fn GetProcessTimes(h:H,created:*mut Ft,exit:*mut Ft,kernel:*mut Ft,user:*mut Ft)->i32;
 fn LocalFree(h:H)->H;fn GetFileInformationByHandle(h:H,info:*mut FileInfo)->i32;
 fn GetFinalPathNameByHandleW(h:H,out:*mut u16,len:u32,flags:u32)->u32;
 fn GetVolumeInformationByHandleW(h:H,name:*mut u16,name_len:u32,serial:*mut u32,max_component:*mut u32,flags:*mut u32,fs:*mut u16,fs_len:u32)->i32;
 fn CreateJobObjectW(attributes:H,name:*const u16)->H;fn AssignProcessToJobObject(job:H,process:H)->i32;
 fn IsProcessInJob(process:H,job:H,result:*mut i32)->i32;
 fn SetInformationJobObject(job:H,kind:u32,data:*const c_void,len:u32)->i32;
 fn QueryInformationJobObject(job:H,kind:u32,data:*mut c_void,len:u32,returned:*mut u32)->i32;
}
#[link(name="advapi32")]extern "system"{
 fn OpenProcessToken(process:H,access:u32,token:*mut H)->i32;
 fn GetTokenInformation(token:H,kind:u32,data:*mut c_void,len:u32,needed:*mut u32)->i32;
 fn ConvertSidToStringSidW(sid:H,out:*mut *mut u16)->i32;
 fn GetUserNameW(out:*mut u16,len:*mut u32)->i32;
}
#[link(name="iphlpapi")]extern "system"{fn GetIfTable2(table:*mut *mut IfTable)->u32;fn FreeMibTable(table:*mut c_void);}
#[link(name="crypt32")]extern "system"{
 fn CryptProtectData(input:*const Blob,description:*const u16,entropy:*const Blob,reserved:H,prompt:H,flags:u32,out:*mut Blob)->i32;
 fn CryptUnprotectData(input:*const Blob,description:*mut *mut u16,entropy:*const Blob,reserved:H,prompt:H,flags:u32,out:*mut Blob)->i32;
}
#[link(name="bcrypt")]extern "system"{fn BCryptGenRandom(algorithm:H,out:*mut u8,len:u32,flags:u32)->i32;}

fn identity(process:H)->R<Identity>{
 let mut token=std::ptr::null_mut();ok(unsafe{OpenProcessToken(process,8,&mut token)}!=0,"native token open")?;let token=Handle(token as usize);
 let mut need=0;let mut stats=Statistics::default();ok(unsafe{GetTokenInformation(token.raw(),10,(&mut stats as *mut Statistics).cast(),std::mem::size_of::<Statistics>()as u32,&mut need)}!=0,"native token statistics")?;
 let mut session=0u32;ok(unsafe{GetTokenInformation(token.raw(),12,(&mut session as *mut u32).cast(),4,&mut need)}!=0,"native token session")?;
 unsafe{GetTokenInformation(token.raw(),1,std::ptr::null_mut(),0,&mut need);}
 if need==0||need>4096{return Err("native SID length invalid".into());}let mut data=vec![0u64;(need as usize+7)/8];ok(unsafe{GetTokenInformation(token.raw(),1,data.as_mut_ptr().cast(),need,&mut need)}!=0,"native token SID")?;
 let user=unsafe{&*(data.as_ptr().cast::<TokenUser>())};let mut text=std::ptr::null_mut();ok(unsafe{ConvertSidToStringSidW(user.sid,&mut text)}!=0&&!text.is_null(),"native SID string")?;
 let result:R<String>=(||{let mut n=0;while n<256&&unsafe{*text.add(n)}!=0{n+=1;}if n==256{return Err("native SID limit".into());}Ok(String::from_utf16_lossy(unsafe{std::slice::from_raw_parts(text,n)}))})();unsafe{LocalFree(text.cast());}let sid=result?;
 let mut username=[0u16;256];let mut n=username.len()as u32;ok(unsafe{GetUserNameW(username.as_mut_ptr(),&mut n)}!=0,"native account")?;
 let account=String::from_utf16_lossy(&username[..n.saturating_sub(1)as usize]);
 Ok(Identity{account,sid,auth:((stats.auth.hi as u32 as u64)<<32)|stats.auth.lo as u64,session})
}
fn hypervisor()->R<(String,u32)>{
 #[cfg(target_arch="x86_64")]{
  use std::arch::x86_64::__cpuid;
  let one=__cpuid(1);if one.ecx&(1<<31)==0{return Err("native hypervisor partition not observed".into());}
  let max=__cpuid(0x40000000);let mut vendor=Vec::new();vendor.extend(max.ebx.to_le_bytes());vendor.extend(max.ecx.to_le_bytes());vendor.extend(max.edx.to_le_bytes());
  let vendor=String::from_utf8_lossy(&vendor).into_owned();let interface=__cpuid(0x40000001);
  let privileges=if max.eax>=0x40000003{__cpuid(0x40000003).ebx}else{u32::MAX};
  if !child_partition(vendor.as_str(),interface.eax,privileges){return Err(format!("native Hyper-V child partition required; vendor={vendor}, interface={:08X}, privilegesEBX={privileges:08X}",interface.eax));}
  return Ok((vendor,privileges));
 }
 #[cfg(not(target_arch="x86_64"))]Err("candidate native partition verification requires reviewed x64 runtime".into())
}
fn child_partition(vendor:&str,interface:u32,privileges:u32)->bool{vendor=="Microsoft Hv"&&interface==0x31237648&&privileges&((1<<0)|(1<<12))==0}
fn network()->R<()>{
 let mut table=std::ptr::null_mut();let status=unsafe{GetIfTable2(&mut table)};
 if status!=0||table.is_null(){if !table.is_null(){unsafe{FreeMibTable(table.cast());}}return Err(format!("native network interface query failed status={status}"));}
 let result=(||{let count=unsafe{(*table).count}as usize;if count>4096{return Err("native interface count limit".into());}let first=unsafe{std::ptr::addr_of!((*table).rows).cast::<IfRow>()};
  for n in 0..count{let row=unsafe{&*first.add(n)};if row.kind!=24&&row.oper==1{return Err(format!("native non-loopback uplink present ifIndex={}",row.index));}}Ok(())})();
 unsafe{FreeMibTable(table.cast());}result
}
fn hash_file(file:&mut File)->R<String>{file.seek(SeekFrom::Start(0)).map_err(|_|"artifact seek failed")?;let mut hasher=Sha256::new();let mut data=[0u8;65536];loop{let n=file.read(&mut data).map_err(|_|"artifact read failed")?;if n==0{break;}hasher.update(&data[..n]);}Ok(format!("{:x}",hasher.finalize()))}
fn open_checked(path:&Path,max:u64)->R<File>{safe(path)?;let file=OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(path).map_err(|_|format!("native artifact open failed: {}",path.display()))?;
 let metadata=file.metadata().map_err(|_|"artifact metadata unavailable")?;if metadata.file_attributes()&(0x400|0x10)!=0||metadata.len()>max{return Err("indirect/oversized artifact denied".into());}
 let mut info=FileInfo::default();ok(unsafe{GetFileInformationByHandle(file.as_raw_handle(),&mut info)}!=0&&info.links==1,"native artifact file identity")?;
 let mut buf=[0u16;32768];let n=unsafe{GetFinalPathNameByHandleW(file.as_raw_handle(),buf.as_mut_ptr(),buf.len()as u32,0)}as usize;
 if n==0||n>=buf.len(){return Err("native artifact final path unavailable".into());}
 let final_name=PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));let canonical=std::fs::canonicalize(path).map_err(|_|"native artifact canonical path unavailable")?;
 if !same(&final_name,&canonical){return Err("native artifact handle/path mismatch".into());}Ok(file)
}
fn read_only_mapping()->R<()>{
 let p=Path::new(BUNDLE).join(format!("MUST-NOT-WRITE-{}.txt",uuid::Uuid::new_v4()));
 match OpenOptions::new().write(true).create_new(true).open(&p){Err(e)if matches!(e.raw_os_error(),Some(5)|Some(19))=>Ok(()),Err(e)=>Err(format!("native readonly denial inconclusive: {e}")),Ok(_)=>Err(format!("mapped bundle writable; preserve unexpected file {}",p.display()))}
}
fn bundle()->R<(Vec<(String,File,String)>,String,String,u32)>{
 read_only_mapping()?;let root=Path::new(BUNDLE);let mut manifest_file=open_checked(&root.join("MANIFEST.json"),262144)?;let manifest_hash=hash_file(&mut manifest_file)?;
 manifest_file.rewind().map_err(|_|"manifest seek")?;let mut bytes=Vec::new();manifest_file.read_to_end(&mut bytes).map_err(|_|"manifest read")?;let manifest:serde_json::Value=serde_json::from_slice(&bytes).map_err(|_|"native manifest invalid")?;
 let entries=manifest.get("files").and_then(|v|v.as_array()).ok_or("artifact manifest files required")?;if entries.is_empty()||entries.len()>64{return Err("artifact manifest count invalid".into());}
 let mut allowed:BTreeSet<String>=["MANIFEST.json".into(),"MANIFEST.sha256".into()].into();let mut held=vec![("MANIFEST.json".into(),manifest_file,manifest_hash.clone())];let mut image_sha=None;let mut volume_flags=0;
 for entry in entries{let name=entry.get("path").and_then(|v|v.as_str()).ok_or("artifact leaf required")?;if name.is_empty()||name.starts_with('.')||name.contains(['\\','/',':'])||!allowed.insert(name.into()){return Err("artifact leaf invalid/duplicate".into());}
  let expected=entry.get("sha256").and_then(|v|v.as_str()).ok_or("artifact hash required")?;let length=entry.get("bytes").and_then(|v|v.as_u64()).ok_or("artifact size required")?;
  let mut file=open_checked(&root.join(name),268435456)?;let actual=hash_file(&mut file)?;if expected!=actual||file.metadata().map_err(|_|"artifact metadata")?.len()!=length{return Err(format!("artifact integrity failed: {name}"));}
  if name=="locally-uncensored.exe"{image_sha=Some(actual.clone());let mut serial=0;let mut component=0;let mut fs=[0u16;128];let mut label=[0u16;128];ok(unsafe{GetVolumeInformationByHandleW(file.as_raw_handle(),label.as_mut_ptr(),label.len()as u32,&mut serial,&mut component,&mut volume_flags,fs.as_mut_ptr(),fs.len()as u32)}!=0,"native executable volume metadata")?;}
  if name=="host-synthetic-dpapi.bin"&&actual!=HOST_BLOB_SHA{return Err("unrecognized host synthetic DPAPI witness".into());}
  held.push((name.into(),file,actual));
 }
 if !allowed.contains("host-synthetic-dpapi.bin"){return Err("host synthetic DPAPI witness missing".into());}let image_sha=image_sha.ok_or("candidate artifact identity missing")?;
 let actual=std::fs::read_dir(root).map_err(|_|"bundle inventory failed")?.map(|e|e.map(|e|e.file_name().to_string_lossy().into_owned()).map_err(|_|"bundle member unavailable".to_owned())).collect::<R<BTreeSet<_>>>()?;if actual!=allowed{return Err("unexpected/missing candidate bundle member".into());}
 let mut digest_file=open_checked(&root.join("MANIFEST.sha256"),1024)?;let mut digest=String::new();digest_file.read_to_string(&mut digest).map_err(|_|"manifest digest read")?;
 if digest.split_whitespace().next()!=Some(manifest_hash.as_str()){return Err("manifest digest mismatch".into());}let digest_sha=hash_file(&mut digest_file)?;held.push(("MANIFEST.sha256".into(),digest_file,digest_sha));
 Ok((held,manifest_hash,image_sha,volume_flags))
}
fn wipe(bytes:&mut[u8]){for b in bytes{unsafe{std::ptr::write_volatile(b,0)}}std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);}
fn dpapi_unprotect(input:&mut[u8],entropy:&mut[u8])->Result<Vec<u8>,u32>{
 let data=Blob{len:input.len()as u32,data:input.as_mut_ptr()};let entropy=Blob{len:entropy.len()as u32,data:entropy.as_mut_ptr()};let mut out=Blob{len:0,data:std::ptr::null_mut()};
 if unsafe{CryptUnprotectData(&data,std::ptr::null_mut(),&entropy,std::ptr::null_mut(),std::ptr::null_mut(),1,&mut out)}==0{return Err(unsafe{GetLastError()});}
 if out.data.is_null()||out.len>16384{if !out.data.is_null(){unsafe{LocalFree(out.data.cast());}}return Err(13);}
 let slice=unsafe{std::slice::from_raw_parts_mut(out.data,out.len as usize)};let result=slice.to_vec();wipe(slice);unsafe{LocalFree(out.data.cast());}Ok(result)
}
fn credentials()->R<()>{
 let mut input=std::fs::read(Path::new(BUNDLE).join("host-synthetic-dpapi.bin")).map_err(|_|"synthetic host witness unavailable")?;
 if crate::sha(&input)!=HOST_BLOB_SHA{return Err("host synthetic DPAPI witness hash changed".into());}let mut entropy=b"LU-Phase8B-synthetic-probe-v1".to_vec();
 match dpapi_unprotect(&mut input,&mut entropy){Err(code)if recognized_dpapi_denial(code)=>(),Err(code)=>return Err(format!("host synthetic DPAPI denial inconclusive Win32={code}")),Ok(mut v)=>{wipe(&mut v);return Err("host synthetic DPAPI decrypted; guest credential separation failed".into());}}
 let mut plain=[0u8;32];if unsafe{BCryptGenRandom(std::ptr::null_mut(),plain.as_mut_ptr(),32,2)}!=0{return Err("synthetic guest randomness unavailable".into());}
 let data=Blob{len:32,data:plain.as_mut_ptr()};let eb=Blob{len:entropy.len()as u32,data:entropy.as_mut_ptr()};let mut out=Blob{len:0,data:std::ptr::null_mut()};
 if unsafe{CryptProtectData(&data,std::ptr::null(),&eb,std::ptr::null_mut(),std::ptr::null_mut(),1,&mut out)}==0{wipe(&mut plain);return Err(error("guest synthetic DPAPI protect failed"));}
 if out.data.is_null()||out.len>8192{if !out.data.is_null(){unsafe{LocalFree(out.data.cast());}}wipe(&mut plain);return Err("guest synthetic DPAPI output invalid".into());}
 let mut wrapped=unsafe{std::slice::from_raw_parts(out.data,out.len as usize)}.to_vec();unsafe{LocalFree(out.data.cast());}
 let result=dpapi_unprotect(&mut wrapped,&mut entropy).map_err(|code|format!("guest synthetic DPAPI unprotect failed Win32={code}"));let valid=match result{Ok(mut value)=>{let same=value.as_slice()==plain;wipe(&mut value);same},Err(e)=>{wipe(&mut plain);return Err(e)}};wipe(&mut plain);ok(valid,"guest synthetic DPAPI roundtrip")
}
fn kill_job()->R<Handle>{
 let raw=unsafe{CreateJobObjectW(std::ptr::null_mut(),std::ptr::null())};if raw.is_null(){return Err(error("candidate job creation failed"));}let job=Handle(raw as usize);let mut limits=Limits::default();limits.basic.flags=KILL;
 ok(unsafe{SetInformationJobObject(job.raw(),9,(&limits as *const Limits).cast(),std::mem::size_of::<Limits>()as u32)}!=0,"candidate no-breakaway job policy")?;
 Ok(job)
}
fn job()->R<Handle>{
 let job=kill_job()?;
 ok(unsafe{AssignProcessToJobObject(job.raw(),GetCurrentProcess())}!=0,"candidate nested job assignment; inherited jobs remain unchanged")?;
 if let Err(e)=job_check(&job,unsafe{GetCurrentProcess()}){std::mem::forget(job);return Err(e);}Ok(job)
}
fn recognized_dpapi_denial(code:u32)->bool{matches!(code,13|0x80090005|0x8009000B|0x80090016)}
fn job_check(job:&Handle,process:H)->R<()>{let mut member=0;ok(unsafe{IsProcessInJob(process,job.raw(),&mut member)}!=0&&member!=0,"native candidate job membership")?;let mut limits=Limits::default();ok(unsafe{QueryInformationJobObject(job.raw(),9,(&mut limits as *mut Limits).cast(),std::mem::size_of::<Limits>()as u32,std::ptr::null_mut())}!=0,"native candidate job policy query")?;ok(limits.basic.flags&KILL!=0&&limits.basic.flags&BREAKAWAY==0,"native job lost kill/no-breakaway restriction")}
fn image(process:H)->R<PathBuf>{let mut out=[0u16;32768];let mut n=out.len()as u32;ok(unsafe{QueryFullProcessImageNameW(process,0,out.as_mut_ptr(),&mut n)}!=0,"native process image query")?;Ok(PathBuf::from(std::ffi::OsString::from_wide(&out[..n as usize])))}
fn roots(known:&BTreeMap<String,PathBuf>)->R<GuestRuntime>{let local=known.get("LocalAppData").ok_or("native LocalAppData missing")?;let roaming=known.get("RoamingAppData").ok_or("native RoamingAppData missing")?;let profile=known.get("Profile").ok_or("native Profile missing")?;
 for p in known.values(){safe(p)?;}if !local.starts_with(profile)||!roaming.starts_with(profile)||same(local,profile)||same(roaming,profile){return Err("native appdata paths outside guest Profile".into());}
 let root=local.join("LU-Phase8B-Candidate");let paths=GuestRuntime{profile:root.join("data").join("synthetic-profile"),webview2:root.join("webview2"),root};for p in [&paths.root,&paths.profile,&paths.webview2]{safe(p)?;}Ok(paths)
}
pub(super) fn is_candidate_image_location()->bool{std::env::current_exe().is_ok_and(|p|same(&p,Path::new(IMAGE)))}
fn establish()->R<Verified>{
 if !cfg!(debug_assertions){return Err("synthetic debug candidate only; production acceptance unavailable".into());}
 if !is_candidate_image_location()||!same(&image(unsafe{GetCurrentProcess()})?,Path::new(IMAGE)){return Err("exact native mapped candidate image required".into());}
 let who=identity(unsafe{GetCurrentProcess()})?;if who.account!="WDAGUtilityAccount"{return Err("native guest account interlock failed".into());}
 let (vendor,privileges)=hypervisor()?;let known=super::known_folders()?;let paths=roots(&known)?;
 if std::env::vars_os().any(|(k,_)|k.to_string_lossy().to_ascii_uppercase().starts_with("WEBVIEW2_")){return Err("inherited WebView2 overrides denied".into());}
 network()?;let(files,manifest_sha,exe_sha,volume_flags)=bundle()?;credentials()?;let job=job()?;
 let observation=GuestObservation{account:who.account.clone(),sid:who.sid.clone(),authentication_id:who.auth,session_id:who.session,hypervisor_vendor:vendor,hypervisor_privileges_ebx:privileges,child_partition_observed:true,executable_sha256:exe_sha,manifest_sha256:manifest_sha,volume_flags,mapped_create_denied:true,host_synthetic_dpapi_denied:true,guest_dpapi_positive:true,native_network_no_uplink:true,nested_job_no_breakaway:true,browser_ready:false,known_folders_native_guest_owned:true,browser_pid:None,actual_webview2_udf:None,browser_image:None,browser_creation_file_time:None,claim_boundary:"bounded synthetic Windows Sandbox guest observations; no universal VM/production attestation"};
 Ok(Verified{paths,identity:who,known,job,files,observation,browser:None})
}
fn recheck(v:&mut Verified)->R<()>{
 if identity(unsafe{GetCurrentProcess()})?!=v.identity{return Err("native guest identity/logon/session changed".into());}
 if super::known_folders()?!=v.known{return Err("native guest KnownFolder paths changed".into());}let _=hypervisor()?;network()?;job_check(&v.job,unsafe{GetCurrentProcess()})?;
 if std::env::vars_os().any(|(k,_)|k.to_string_lossy().to_ascii_uppercase().starts_with("WEBVIEW2_")){return Err("WebView2 override appeared".into());}
 for(name,file,expected)in &mut v.files{if hash_file(file)?!=*expected{return Err(format!("native held candidate artifact changed: {name}"));}}
 v.observation.browser_ready=v.browser.as_ref().is_some_and(|h|unsafe{WaitForSingleObject(h.raw(),0)}==258);
 for path in [&v.paths.root,&v.paths.profile,&v.paths.webview2]{safe(path)?;}Ok(())
}
fn with_verified<T>(f:impl FnOnce(&mut Verified)->R<T>)->R<T>{let mut lock=state().lock().map_err(|_|"native guest gate unavailable")?;if lock.is_none(){*lock=Some(establish()?);}let v=lock.as_mut().ok_or("native guest gate unavailable")?;recheck(v)?;f(v)}
pub fn guest_runtime()->R<GuestRuntime>{with_verified(|v|Ok(v.paths.clone()))}
pub fn candidate_profile_root()->R<PathBuf>{Ok(guest_runtime()?.profile)}
pub fn native_verified_profile_path(path:&Path)->R<()>{
 let root=candidate_profile_root()?;safe(path)?;
 let allowed=profile_path(&root,path);if !allowed{return Err("native synthetic candidate profile namespace required".into());}Ok(())
}
fn profile_path(root:&Path,path:&Path)->bool{!path.components().any(|v|matches!(v,std::path::Component::ParentDir|std::path::Component::CurDir))&&(same(root,path)||["identity","encrypted-storage","selected-files"].iter().any(|leaf|path.starts_with(root.join(leaf))))}
pub fn verify_browser_boundary(browser_pid:u32,actual_udf:&Path)->R<()>{with_verified(|v|{
 v.browser=None;v.observation.browser_ready=false;
 if browser_pid==unsafe{GetCurrentProcessId()}||browser_pid==0{return Err("actual browser PID required".into());}safe(actual_udf)?;safe(&v.paths.webview2)?;
 let actual=std::fs::canonicalize(actual_udf).map_err(|_|"actual native WebView2 UDF unavailable")?;let expected=std::fs::canonicalize(&v.paths.webview2).map_err(|_|"expected native WebView2 UDF unavailable")?;if !same(&actual,&expected){return Err("actual WebView2 environment UDF mismatch".into());}
 let raw=unsafe{OpenProcess(0x1000|0x100000,0,browser_pid)};if raw.is_null(){return Err(error("actual browser process unavailable"));}let process=Handle(raw as usize);
 if unsafe{WaitForSingleObject(process.raw(),0)}!=258{return Err("actual browser is not live".into());}if identity(process.raw())?!=v.identity{return Err("browser guest token/logon/session mismatch".into());}
 let image=image(process.raw())?;if image.file_name().is_none_or(|p|!p.to_string_lossy().eq_ignore_ascii_case("msedgewebview2.exe")){return Err("native actual WebView2 browser image mismatch".into());}safe(&image)?;job_check(&v.job,process.raw())?;
 let mut created=Ft::default();let mut exited=Ft::default();let mut kernel=Ft::default();let mut user=Ft::default();ok(unsafe{GetProcessTimes(process.raw(),&mut created,&mut exited,&mut kernel,&mut user)}!=0,"native browser creation identity")?;
 v.observation.browser_pid=Some(browser_pid);v.observation.actual_webview2_udf=Some(expected);v.observation.browser_image=Some(image);v.observation.browser_creation_file_time=Some(((created.hi as u64)<<32)|created.lo as u64);
 v.browser=Some(process);v.observation.browser_ready=true;Ok(())})}
pub fn require_browser_ready()->R<()>{with_verified(|v|{let browser=v.browser.as_ref().ok_or("actual native WebView2 boundary not yet verified")?;if unsafe{WaitForSingleObject(browser.raw(),0)}!=258{return Err("native browser boundary ended".into());}if identity(browser.raw())?!=v.identity{return Err("native browser credential/session boundary changed".into());}job_check(&v.job,browser.raw())})}
pub(super) fn preflight(application_identifier:&str)->R<Preflight>{
 if application_identifier!=CANDIDATE_APP_ID{return Err("candidate application identity required".into());}
 with_verified(|v|{let roots=[("native_root",&v.paths.root),("native_profile",&v.paths.profile),("native_webview2",&v.paths.webview2)].into_iter().map(|(name,path)|StorageRoot{variable:name.into(),path:Some(path.clone()),expected:path.clone(),isolated:true}).collect();
  Ok(Preflight{application_identifier:application_identifier.into(),expected_application_identifier:CANDIDATE_APP_ID,application_identifier_isolated:true,executable:PathBuf::from(IMAGE),executable_in_isolated_target:true,storage_roots:roots,windows_known_folders:v.known.clone(),known_folders_redirected:false,blockers:vec![],launch_allowed:true,native_guest:Some(v.observation.clone())})})
}

#[cfg(test)]mod tests{
 use super::*;
 #[test]fn guest_profile_path_matches_native_verbatim_file_identity(){
  let base=PathBuf::from(std::env::var_os("LU_PILOT_TEST_ROOT").expect("isolated test data root required"));
  assert!(base.is_absolute()&&base.ends_with("phase-8b-profile/data"));
  let profile=base.join(format!("guest-path-{}",uuid::Uuid::new_v4()));
  let known=[("Profile".into(),profile.clone()),("LocalAppData".into(),profile.join("AppData").join("Local")),("RoamingAppData".into(),profile.join("AppData").join("Roaming"))].into();
  let paths=roots(&known).unwrap();
  let directory=paths.profile.join("identity");safe(&directory).unwrap();std::fs::create_dir_all(&directory).unwrap();
  let path=directory.join("native-file-identity-probe.bin");
  let file=OpenOptions::new().read(true).write(true).create_new(true).share_mode(0).custom_flags(0x00200000).open(&path).unwrap();
  let mut buf=[0u16;32768];let n=unsafe{GetFinalPathNameByHandleW(file.as_raw_handle(),buf.as_mut_ptr(),buf.len()as u32,0)}as usize;
  assert!(n>0&&n<buf.len());let actual=PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
  // Match the registry/key guards' exact verbatim-path comparison, without
  // establishing guest authority or opening an application/storage backend.
  assert_eq!(actual,PathBuf::from(format!(r"\\?\{}",path.display())));
  for path in [&paths.root,&paths.profile,&paths.webview2]{assert!(!path.as_os_str().to_string_lossy().contains('/'));}
 }
 #[test]fn native_ffi_structures_match_x64_sdk(){assert_eq!(std::mem::size_of::<IfRow>(),1352);assert_eq!(std::mem::offset_of!(IfTable,rows),8);assert_eq!(std::mem::size_of::<Limits>(),144);assert_eq!(std::mem::size_of::<Statistics>(),56);assert_eq!(std::mem::offset_of!(IfRow,oper),1156);}
 #[test]fn hypervisor_flags_do_not_accept_root_or_name_alone(){assert!(child_partition("Microsoft Hv",0x31237648,0));assert!(!child_partition("Microsoft Hv",0x31237648,1));assert!(!child_partition("Microsoft Hv",0x31237648,1<<12));assert!(!child_partition("Microsoft Hv",0,0));assert!(!child_partition("fake Hv",0x31237648,0));}
 #[test]fn only_bounded_native_profile_children_are_accepted(){let root=Path::new(r"C:\Users\WDAGUtilityAccount\AppData\Local\LU-Phase8B-Candidate\data\synthetic-profile");assert!(profile_path(root,root));for leaf in ["identity","encrypted-storage/partitions/a","selected-files/example.md"]{assert!(profile_path(root,&root.join(leaf)));}assert!(!profile_path(root,&root.join("unrelated")));assert!(!profile_path(root,root.parent().unwrap()));}
 #[test]fn host_environment_and_renderer_cannot_construct_guest_runtime(){assert!(!is_candidate_image_location());assert!(guest_runtime().is_err());assert!(candidate_profile_root().is_err());assert!(require_browser_ready().is_err());assert!(native_verified_profile_path(Path::new(r"C:\fake\encrypted-storage")).is_err());}
 #[test]fn only_recognized_crypto_denials_are_classified_before_guest_positive(){for code in [13,0x80090005,0x8009000B,0x80090016]{assert!(recognized_dpapi_denial(code));}for code in [0,2,5,50,87,126,127]{assert!(!recognized_dpapi_denial(code));}}
}
