//! Native per-profile random keys, DPAPI CurrentUser wrapping and explicit loss.
//! No raw-key Debug/Serialize/SQL/environment representation is provided.
use crate::sql::R;
use serde::{Deserialize,Serialize};
use std::{fs::{self,File,OpenOptions},io::{Read,Write},path::{Path,PathBuf},os::windows::{fs::OpenOptionsExt,io::AsRawHandle}};

pub(crate) struct KeyMaterial([u8;32]);
fn wipe(bytes:&mut [u8]){for b in bytes{unsafe{std::ptr::write_volatile(b,0)}}std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);}
impl Drop for KeyMaterial{fn drop(&mut self){wipe(&mut self.0)}}
struct Plain(Vec<u8>);
impl Drop for Plain{fn drop(&mut self){wipe(&mut self.0)}}
#[repr(C)]struct Blob{len:u32,data:*mut u8}
#[link(name="bcrypt")]extern "system"{fn BCryptGenRandom(algorithm:*mut std::ffi::c_void,buffer:*mut u8,len:u32,flags:u32)->i32;}
#[link(name="crypt32")]extern "system"{
    fn CryptProtectData(input:*const Blob,description:*const u16,entropy:*const Blob,reserved:*mut std::ffi::c_void,prompt:*mut std::ffi::c_void,flags:u32,output:*mut Blob)->i32;
    fn CryptUnprotectData(input:*const Blob,description:*mut *mut u16,entropy:*const Blob,reserved:*mut std::ffi::c_void,prompt:*mut std::ffi::c_void,flags:u32,output:*mut Blob)->i32;
}
#[link(name="kernel32")]extern "system"{fn LocalFree(p:*mut std::ffi::c_void)->*mut std::ffi::c_void;}
impl KeyMaterial{
    pub(crate) fn generate()->R<Self>{let mut key=Self([0;32]);if unsafe{BCryptGenRandom(std::ptr::null_mut(),key.0.as_mut_ptr(),32,2)}!=0{return Err("native key generation unavailable".into())}Ok(key)}
    pub(crate) fn bytes(&self)->&[u8;32]{&self.0}
    pub(crate) fn wrap(&self,owner:&str)->R<Vec<u8>>{
        let mut plain=Plain(b"LU_PHASE8B_KEY_V1\0".to_vec());plain.0.extend_from_slice(crate::sha(owner.as_bytes()).as_bytes());plain.0.extend_from_slice(&self.0);
        let input=Blob{len:plain.0.len() as u32,data:plain.0.as_mut_ptr()};let mut output=Blob{len:0,data:std::ptr::null_mut()};
        if unsafe{CryptProtectData(&input,std::ptr::null(),std::ptr::null(),std::ptr::null_mut(),std::ptr::null_mut(),1,&mut output)}==0{return Err("CurrentUser key protection unavailable".into())}
        if output.data.is_null() || output.len==0 || output.len>8192{if !output.data.is_null(){unsafe{LocalFree(output.data.cast());}}return Err("CurrentUser key protection output invalid".into())}
        let bytes=unsafe{std::slice::from_raw_parts(output.data,output.len as usize)}.to_vec();unsafe{LocalFree(output.data.cast());}Ok(bytes)
    }
    pub(crate) fn unwrap(blob:&mut [u8],owner:&str)->R<Self>{
        let input=Blob{len:blob.len() as u32,data:blob.as_mut_ptr()};let mut output=Blob{len:0,data:std::ptr::null_mut()};
        if unsafe{CryptUnprotectData(&input,std::ptr::null_mut(),std::ptr::null(),std::ptr::null_mut(),std::ptr::null_mut(),1,&mut output)}==0{return Err("profile key unavailable or corrupt".into())}
        if output.data.is_null() || output.len==0 || output.len>16384{if !output.data.is_null(){unsafe{LocalFree(output.data.cast());}}return Err("protected key payload invalid".into())}
        let bytes=unsafe{std::slice::from_raw_parts_mut(output.data,output.len as usize)};
        let prefix=b"LU_PHASE8B_KEY_V1\0";let n=prefix.len();
        let result=if bytes.len()==n+64+32 && &bytes[..n]==prefix && &bytes[n..n+64]==crate::sha(owner.as_bytes()).as_bytes(){
            let mut key=Self([0;32]);key.0.copy_from_slice(&bytes[n+64..]);Ok(key)
        }else{Err("profile key owner mismatch".into())};
        wipe(bytes);unsafe{LocalFree(output.data.cast());}result
    }
}
#[derive(Serialize,Deserialize)]#[serde(deny_unknown_fields)]struct Wrapped{version:u32,owner_digest:String,dpapi:Vec<u8>}

/// Candidate storage is available only inside the explicitly isolated synthetic namespace.
pub(crate) fn candidate_root(root:&Path,owner:&str)->R<()> {
    let id=owner.strip_prefix("local-profile/").ok_or("native local profile required")?;
    if !uuid::Uuid::parse_str(id).is_ok_and(|u|u.get_version_num()==4 && u.to_string()==id) {
        return Err("native local profile required".into());
    }
    if root.components().any(|part|matches!(part,std::path::Component::Normal(name)
        if name.to_str().is_some_and(|s|s.eq_ignore_ascii_case("LU-Phase8B-Candidate")))) {
        crate::runtime_isolation::native_verified_profile_path(root)?;
        if root!=crate::runtime_isolation::candidate_profile_root()?.join("encrypted-storage") {
            return Err("exact native encrypted guest storage required".into());
        }
        return crate::repository::safe(root);
    }
    let base=PathBuf::from(std::env::var_os("LU_PILOT_TEST_ROOT").ok_or("isolated candidate namespace required")?);
    if !base.is_absolute() || !base.ends_with("phase-8b-profile/data")
        || !root.is_absolute() || !root.starts_with(&base) || root==base
        || root.components().any(|c|matches!(c,std::path::Component::CurDir|std::path::Component::ParentDir)) {
        return Err("isolated encrypted candidate path required".into());
    }
    crate::repository::safe(root)?;Ok(())
}
fn checked(file:&File,path:&Path)->R<()> {
    use std::os::windows::fs::MetadataExt;
    let m=file.metadata().map_err(|_|"profile key unavailable")?;
    if m.file_attributes()&(0x400|0x10)!=0 || m.file_size()>16384 {return Err("indirect or oversized profile key denied".into())}
    #[repr(C)]struct Info{attrs:u32,times:[u32;6],volume:u32,size:[u32;2],links:u32,index:[u32;2]}
    #[link(name="kernel32")]extern "system"{fn GetFileInformationByHandle(h:*mut std::ffi::c_void,i:*mut Info)->i32;fn GetFinalPathNameByHandleW(h:*mut std::ffi::c_void,p:*mut u16,n:u32,f:u32)->u32;}
    let mut i=Info{attrs:0,times:[0;6],volume:0,size:[0;2],links:0,index:[0;2]};let mut p=vec![0u16;32768];
    if unsafe{GetFileInformationByHandle(file.as_raw_handle(),&mut i)}==0 || i.links!=1{return Err("indirect profile key denied".into())}
    let n=unsafe{GetFinalPathNameByHandleW(file.as_raw_handle(),p.as_mut_ptr(),p.len() as u32,0)} as usize;
    if n==0 || n>=p.len() || String::from_utf16_lossy(&p[..n])!=format!(r"\\?\{}",path.display()){return Err("profile key containment failed".into())}Ok(())
}
pub(crate) fn open_or_create(root:&Path,owner:&str)->R<KeyMaterial>{
    candidate_root(root,owner)?;let path=root.join("profile-key.dpapi.json");crate::repository::safe(&path)?;
    if !path.try_exists().map_err(|_|"profile key existence unverifiable")?{
        // Never manufacture a replacement key for existing data/witness/snapshots.
        let witness=root.join("witness.sqlite").try_exists().map_err(|_|"profile witness inventory unverifiable")?;
        let mut occupied=witness;
        for name in ["partitions","snapshots"]{
            match fs::read_dir(root.join(name)){
                Ok(mut entries)=>if let Some(entry)=entries.next(){entry.map_err(|_|"profile data inventory unverifiable")?;occupied=true},
                Err(e)if e.kind()==std::io::ErrorKind::NotFound=>(),
                Err(_)=>return Err("profile data inventory unverifiable".into()),
            }
        }
        if occupied{
            return Err("profile key lost; recovery required, no replacement generated".into())
        }
        let key=KeyMaterial::generate()?;
        let value=Wrapped{version:1,owner_digest:crate::sha(owner.as_bytes()),dpapi:key.wrap(owner)?};
        let mut file=OpenOptions::new().read(true).write(true).create_new(true).share_mode(0).custom_flags(0x00200000).open(&path).map_err(|_|"profile key creation unavailable")?;
        checked(&file,&path)?;let bytes=serde_json::to_vec(&value).map_err(|_|"protected key encoding")?;
        file.write_all(&bytes).and_then(|_|file.sync_all()).map_err(|_|"protected key persistence failed")?;Ok(key)
    }else{
        let mut file=OpenOptions::new().read(true).share_mode(0).custom_flags(0x00200000).open(&path).map_err(|_|"profile key unavailable")?;checked(&file,&path)?;
        let mut bytes=vec![];Read::by_ref(&mut file).take(16385).read_to_end(&mut bytes).map_err(|_|"profile key unreadable")?;
        let mut wrapped:Wrapped=serde_json::from_slice(&bytes).map_err(|_|"protected profile key invalid")?;
        if wrapped.version!=1 || wrapped.owner_digest!=crate::sha(owner.as_bytes()) || wrapped.dpapi.len()>8192{return Err("profile key binding invalid".into())}
        KeyMaterial::unwrap(&mut wrapped.dpapi,owner)
    }
}
