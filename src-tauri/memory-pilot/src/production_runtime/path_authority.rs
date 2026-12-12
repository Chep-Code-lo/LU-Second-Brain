//! Object-bound filesystem authority; never a repository-activation receipt.
//!
//! Every path component is opened relative to an already held native directory
//! handle. Denying write/delete sharing retains the verified directory objects
//! and prevents their substitution while operations use them. SQLite currently
//! reopens filenames itself, so this capability must not yet enable production
//! storage or be replaced with a validated-path string passed to SQLite.
use super::{direct_local, same_path};
use crate::sql::R;
use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::{AsRawHandle, FromRawHandle}},
    path::{Path, PathBuf},
};

type Handle = *mut c_void;
const SYNCHRONIZE: u32 = 0x0010_0000;
const READ_ATTRIBUTES: u32 = 0x80;
const READ_CONTROL:u32=0x0002_0000;
const DIRECTORY_ACCESS: u32 = SYNCHRONIZE | READ_ATTRIBUTES | READ_CONTROL | 0x1 | 0x20;
const FILE_READ_ACCESS: u32 = SYNCHRONIZE | READ_ATTRIBUTES | READ_CONTROL | 0x1;
const FILE_READ_WRITE_ACCESS: u32 = FILE_READ_ACCESS | 0x2 | 0x4;
const SHARE_READ: u32 = 0x1;
const OPEN: u32 = 0x1;
const CREATE: u32 = 0x2;

#[derive(Clone, Copy)]
pub(super) enum DatabaseDisposition {
    Existing,
    CreateNew,
    RecoverSidecar,
}
const DIRECTORY_FILE: u32 = 0x1;
const NON_DIRECTORY_FILE: u32 = 0x40;
const SYNCHRONOUS_NONALERT: u32 = 0x20;
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const BACKUP_SEMANTICS: u32 = 0x0200_0000;
const ATTR_DIRECTORY: u32 = 0x10;
const ATTR_REPARSE_POINT: u32 = 0x400;
const OBJ_CASE_INSENSITIVE: u32 = 0x40;
const OBJ_DONT_REPARSE: u32 = 0x1000;

#[repr(C)]
struct UnicodeString { length: u16, maximum_length: u16, buffer: *mut u16 }
#[repr(C)]
struct ObjectAttributes {
    length: u32, root: Handle, name: *mut UnicodeString, attributes: u32,
    security_descriptor: Handle, security_qos: Handle,
}
#[repr(C)]
struct IoStatusBlock { status: isize, information: usize }
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ObjectIdentity { volume: u64, id: [u8; 16] }
impl ObjectIdentity {
    fn binding(&self) -> String {
        crate::sha(&[&self.volume.to_le_bytes()[..], &self.id[..]].concat())
    }
}
#[repr(C)]
#[derive(Default)]
struct AttributeTag { attributes: u32, tag: u32 }
#[repr(C)]
#[derive(Default)]
struct FileInfo { attributes: u32, times: [u32; 6], volume: u32,
    size: [u32; 2], links: u32, index: [u32; 2] }

#[link(name = "ntdll")]
extern "system" {
    fn NtCreateFile(file: *mut Handle, access: u32, attributes: *const ObjectAttributes,
        io: *mut IoStatusBlock, allocation: *const i64, file_attributes: u32,
        sharing: u32, disposition: u32, options: u32, ea: *const c_void, ea_len: u32) -> i32;
    fn NtSetInformationFile(file:Handle,io:*mut IoStatusBlock,information:*const c_void,length:u32,class:u32)->i32;
}
#[link(name = "kernel32")]
extern "system" {
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn GetFileInformationByHandleEx(file: Handle, class: u32, info: *mut c_void, size: u32) -> i32;
    fn GetFileInformationByHandle(file: Handle, info: *mut FileInfo) -> i32;
    fn GetFinalPathNameByHandleW(file: Handle, name: *mut u16, length: u32, flags: u32) -> u32;
}

fn leaf_name(name: &str) -> R<Vec<u16>> {
    if name.is_empty() || name.contains(['\\', '/']) {
        return Err("native relative authority requires one direct leaf".into());
    }
    direct_local(Path::new(&format!(r"C:\{name}")))?;
    let units: Vec<u16> = name.encode_utf16().collect();
    if units.len() > 255 { return Err("native relative leaf too long".into()); }
    Ok(units)
}

/// Inspect the DACL on the exact retained object. Same-user processes remain
/// in the Windows account trust boundary; only CurrentUser, SYSTEM and local
/// Administrators may own it or receive effective write/replace permissions.
fn current_token_user()->R<Vec<usize>>{
    #[link(name="advapi32")]extern "system"{fn OpenProcessToken(process:Handle,access:u32,token:*mut Handle)->i32;fn GetTokenInformation(token:Handle,class:u32,info:Handle,length:u32,needed:*mut u32)->i32;}
    #[link(name="kernel32")]extern "system"{fn GetCurrentProcess()->Handle;fn CloseHandle(handle:Handle)->i32;}
    struct Token(Handle);impl Drop for Token{fn drop(&mut self){unsafe{CloseHandle(self.0);}}}
    let mut raw=std::ptr::null_mut();if unsafe{OpenProcessToken(GetCurrentProcess(),8,&mut raw)}==0{return Err("native owner token unavailable".into())}
    let token=Token(raw);let mut needed=0;unsafe{GetTokenInformation(token.0,1,std::ptr::null_mut(),0,&mut needed);}
    if needed==0||needed>16384{return Err("native owner token identity invalid".into())}
    let mut bytes=vec![0usize;(needed as usize+std::mem::size_of::<usize>()-1)/std::mem::size_of::<usize>()];
    if unsafe{GetTokenInformation(token.0,1,bytes.as_mut_ptr().cast(),needed,&mut needed)}==0{return Err("native owner token identity unavailable".into())}Ok(bytes)
}
fn private_acl(file:&File)->R<()> {
    #[repr(C)] struct Acl {revision:u8,pad:u8,size:u16,count:u16,pad2:u16}
    #[repr(C)] struct AceHeader {kind:u8,flags:u8,size:u16}
    #[repr(C)] struct TokenUser {sid:Handle,attributes:u32}
    #[link(name="advapi32")] extern "system" {
        fn GetSecurityInfo(object:Handle,kind:u32,information:u32,owner:*mut Handle,group:*mut Handle,dacl:*mut *mut Acl,sacl:*mut Handle,descriptor:*mut Handle)->u32;
        fn GetAce(acl:*const Acl,index:u32,ace:*mut Handle)->i32;
        fn IsValidAcl(acl:*const Acl)->i32;
        fn EqualSid(a:Handle,b:Handle)->i32;
        fn IsValidSid(sid:Handle)->i32;
        fn CreateWellKnownSid(kind:u32,domain:Handle,sid:Handle,length:*mut u32)->i32;
    }
    #[link(name="kernel32")] extern "system" {fn LocalFree(pointer:Handle)->Handle;}
    struct Security(Handle);impl Drop for Security{fn drop(&mut self){unsafe{LocalFree(self.0);}}}
    let token_bytes=current_token_user()?;
    let current=unsafe{&*token_bytes.as_ptr().cast::<TokenUser>()}.sid;
    let mut system=[0u32;17];let mut admin=[0u32;17];let mut size=68;
    if unsafe{CreateWellKnownSid(22,std::ptr::null_mut(),system.as_mut_ptr().cast(),&mut size)}==0{return Err("native SYSTEM identity unavailable".into())}
    size=68;
    if unsafe{CreateWellKnownSid(26,std::ptr::null_mut(),admin.as_mut_ptr().cast(),&mut size)}==0{return Err("native Administrator identity unavailable".into())}
    let trusted=|sid:Handle|unsafe{IsValidSid(sid)!=0 && (EqualSid(sid,current)!=0||EqualSid(sid,system.as_ptr().cast_mut().cast())!=0||EqualSid(sid,admin.as_ptr().cast_mut().cast())!=0)};
    let mut owner=std::ptr::null_mut();let mut dacl=std::ptr::null_mut();let mut descriptor=std::ptr::null_mut();
    if unsafe{GetSecurityInfo(file.as_raw_handle(),1,5,&mut owner,std::ptr::null_mut(),&mut dacl,std::ptr::null_mut(),&mut descriptor)}!=0 {
        if !descriptor.is_null(){unsafe{LocalFree(descriptor);}}return Err("native object ACL unavailable".into())
    }
    let _security=Security(descriptor);
    if dacl.is_null()||unsafe{IsValidAcl(dacl)}==0||!trusted(owner){return Err("native object owner or unrestricted ACL denied".into())}
    let count=unsafe{(*dacl).count};
    if count>1024{return Err("native object ACL exceeds bound".into())}
    for index in 0..count {
        let mut raw=std::ptr::null_mut();
        if unsafe{GetAce(dacl,index as u32,&mut raw)}==0 || raw.is_null(){return Err("native object ACE unavailable".into())}
        let ace=unsafe{&*raw.cast::<AceHeader>()};
        if ace.flags&8!=0 || ace.kind==1{continue}
        if ace.kind!=0 || ace.size<12{return Err("unsupported native object ACL denied".into())}
        let sid=unsafe{raw.cast::<u8>().add(8).cast()};
        let mask=unsafe{std::ptr::read_unaligned(raw.cast::<u8>().add(4).cast::<u32>())};
        if mask&0x500d0156!=0&&!trusted(sid){return Err("untrusted native object write authority denied".into())}
    }
    Ok(())
}

fn object_identity(file: &File, expected: &Path, directory: bool) -> R<ObjectIdentity> {
    let mut tag = AttributeTag::default();
    let mut identity = ObjectIdentity::default();
    let mut info = FileInfo::default();
    if unsafe { GetFileInformationByHandleEx(file.as_raw_handle(), 9,
        (&mut tag as *mut AttributeTag).cast(), std::mem::size_of::<AttributeTag>() as u32) } == 0
        || unsafe { GetFileInformationByHandleEx(file.as_raw_handle(), 18,
        (&mut identity as *mut ObjectIdentity).cast(), std::mem::size_of::<ObjectIdentity>() as u32) } == 0
        || unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err("native opened object identity unavailable".into());
    }
    if tag.attributes & ATTR_REPARSE_POINT != 0 || tag.tag != 0
        || (tag.attributes & ATTR_DIRECTORY != 0) != directory
        || (!directory && info.links != 1)
        || identity.id == [0; 16] {
        return Err("native indirect or unexpected object denied".into());
    }
    let mut name = [0u16; 32768];
    let n = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), name.as_mut_ptr(), name.len() as u32, 0) } as usize;
    if n == 0 || n >= name.len() { return Err("native opened object name unavailable".into()); }
    let actual = PathBuf::from(std::ffi::OsString::from_wide(&name[..n]));
    if !same_path(&actual, &PathBuf::from(format!(r"\\?\{}", expected.display()))) {
        return Err("native opened object namespace mismatch".into());
    }
    Ok(identity)
}

struct HeldDirectory { file: File, identity: ObjectIdentity, path: PathBuf }
impl HeldDirectory {
    fn verify(&self) -> R<()> {
        if object_identity(&self.file, &self.path, true)? != self.identity {
            return Err("native directory object changed".into());
        }
        Ok(())
    }
    fn duplicate(&self) -> R<Self> {
        self.verify()?;
        let file = self.file.try_clone().map_err(|_| "native directory handle duplication failed")?;
        Ok(Self { file, identity: self.identity, path: self.path.clone() })
    }
}

fn relative_open(parent: &HeldDirectory, name: &str, directory: bool, create: bool) -> R<File> {
    relative_open_mode(parent, name, directory, if create { CREATE } else { OPEN },
        if directory { DIRECTORY_ACCESS } else if create { FILE_READ_WRITE_ACCESS } else { FILE_READ_ACCESS })
}
enum OpenFailure { Native(u32), Policy(String) }
impl From<String> for OpenFailure {fn from(message:String)->Self{Self::Policy(message)}}
impl OpenFailure {fn message(self)->String{match self{Self::Native(status)=>format!("native handle-relative open denied; NTSTATUS={status:#010x}"),Self::Policy(message)=>message}}}
fn relative_open_mode(parent: &HeldDirectory, name: &str, directory: bool, disposition: u32, access: u32) -> R<File> {
    native_relative_open_mode(parent,name,directory,disposition,access).map_err(OpenFailure::message)
}
fn native_relative_open_mode(parent: &HeldDirectory, name: &str, directory: bool, disposition: u32, access: u32) -> Result<File,OpenFailure> {
    native_relative_open_secure(parent,name,directory,disposition,access,std::ptr::null_mut())
}
fn native_relative_open_secure(parent: &HeldDirectory, name: &str, directory: bool, disposition: u32, access: u32, security:Handle) -> Result<File,OpenFailure> {
    parent.verify()?;
    let mut text = leaf_name(name)?;
    let mut unicode = UnicodeString { length: (text.len() * 2) as u16,
        maximum_length: (text.len() * 2) as u16, buffer: text.as_mut_ptr() };
    let attributes = ObjectAttributes { length: std::mem::size_of::<ObjectAttributes>() as u32,
        root: parent.file.as_raw_handle(), name: &mut unicode,
        attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        security_descriptor: security, security_qos: std::ptr::null_mut() };
    let mut raw = std::ptr::null_mut();
    let mut io = IoStatusBlock { status: 0, information: 0 };
    let status = unsafe { NtCreateFile(&mut raw, access, &attributes, &mut io,
        std::ptr::null(), 0, if directory { SHARE_READ } else { 0 }, disposition,
        OPEN_REPARSE_POINT | SYNCHRONOUS_NONALERT | if directory { DIRECTORY_FILE } else { NON_DIRECTORY_FILE },
        std::ptr::null(), 0) };
    if status != 0 || raw.is_null() || raw as isize == -1 {
        // Only a completed synchronous success is admitted. In particular,
        // never treat STATUS_PENDING/informational statuses as an open handle.
        if status >= 0 && !raw.is_null() && raw as isize != -1 {
            drop(unsafe { File::from_raw_handle(raw) });
        }
        return Err(OpenFailure::Native(status as u32));
    }
    // Ownership transfers only for a successful native open. No filename is
    // reopened after checking; all subsequent I/O uses this exact handle.
    let file = unsafe { File::from_raw_handle(raw) };
    parent.verify()?;
    let identity = object_identity(&file, &parent.path.join(name), directory)?;
    if identity.volume != parent.identity.volume { return Err(OpenFailure::Policy("native child crossed volume boundary".into())); }
    Ok(file)
}

/// Private native capability; no serialization, Clone, renderer constructor or
/// path-only accessor. Holding it retains every verified ancestor object.
pub(super) struct DirectoryAuthority { chain: Vec<HeldDirectory> }
impl DirectoryAuthority {
    pub(super) fn open_existing(path: &Path) -> R<Self> {
        direct_local(path)?;
        let text = path.to_str().ok_or("native directory path encoding invalid")?;
        let root = PathBuf::from(&text[..3]);
        let root_wide: Vec<u16> = text[..3].encode_utf16().chain(Some(0)).collect();
        if unsafe { GetDriveTypeW(root_wide.as_ptr()) } != 3 {
            return Err("native production authority requires a fixed local disk".into());
        }
        let file = OpenOptions::new().access_mode(DIRECTORY_ACCESS).share_mode(SHARE_READ)
            .custom_flags(OPEN_REPARSE_POINT | BACKUP_SEMANTICS).open(&root)
            .map_err(|_| "native fixed-volume root cannot be retained")?;
        let identity = object_identity(&file, &root, true)?;
        let mut authority = Self { chain: vec![HeldDirectory { file, identity, path: root }] };
        if text.len() > 3 {
            for name in text[3..].split('\\') { authority.push_directory(name, false)?; }
        }
        authority.verify()?;
        Ok(authority)
    }
    fn last(&self) -> R<&HeldDirectory> { self.chain.last().ok_or("native directory authority unavailable".into()) }
    pub(super) fn verify(&self) -> R<()> {
        for directory in &self.chain { directory.verify()?; }
        Ok(())
    }
    pub(super) fn binding(&self) -> R<String> {
        self.verify()?;
        Ok(crate::sha(self.chain.iter().map(|entry|entry.identity.binding()).collect::<Vec<_>>().join("/").as_bytes()))
    }
    pub(super) fn verify_private(&self)->R<()> {self.verify()?;private_acl(&self.last()?.file)}
    fn push_directory(&mut self, name: &str, create: bool) -> R<()> {
        self.verify()?;
        let parent = self.last()?;
        let file = relative_open(parent, name, true, create)?;
        let path = parent.path.join(name);
        let identity = object_identity(&file, &path, true)?;
        self.chain.push(HeldDirectory { file, identity, path });
        self.verify()
    }
    pub(super) fn path(&self) -> R<&Path> {
        self.verify()?;
        Ok(&self.last()?.path)
    }

    // Empty staging receipts are exclusive and opened relative to the private
    // journal. Only a sharing collision or a concurrently removed name is benign.
    pub(super) fn staging_receipt(&self, name: &str, create: bool) -> R<Option<PinnedDatabaseFile>> {
        self.verify_private()?;
        let parent = self.last()?;
        let file = match native_relative_open_mode(parent, name, false, if create { CREATE } else { OPEN },
            FILE_READ_WRITE_ACCESS | 0x0001_0000) {
            Ok(file) => file,
            Err(OpenFailure::Native(0xc0000043 | 0xc0000034 | 0xc0000056)) if !create => return Ok(None),
            Err(error) => return Err(error.message()),
        };
        let path = parent.path.join(name);
        let identity = object_identity(&file, &path, false)?;
        private_acl(&file)?;
        if file.metadata().map_err(|_| "staging receipt unavailable")?.len() != 0 {
            return Err("unexpected staging receipt content".into());
        }
        Ok(Some(PinnedDatabaseFile { file, identity, path, authority: self.retained()?,
            trace: PinTrace(crate::diagnostics::next_resource_id()) }))
    }

    pub(super) fn retained(&self) -> R<Self> {
        Ok(Self { chain: self.chain.iter().map(HeldDirectory::duplicate).collect::<R<_>>()? })
    }

    fn child_directory(&self, name: &str, create: bool) -> R<Self> {
        self.verify()?;
        let mut child = self.retained()?;
        child.push_directory(name, create)?;
        Ok(child)
    }
    pub(super) fn open_directory(&self, name: &str) -> R<Self> { self.child_directory(name, false) }
    /// Only native NAME_NOT_FOUND admits a fresh transactional publication.
    /// Permission/sharing/reparse errors never select initialization.
    pub(super) fn existing_private_directory(&self,name:&str)->R<Option<Self>>{
        self.verify()?;let parent=self.last()?;
        match native_relative_open_mode(parent,name,true,OPEN,DIRECTORY_ACCESS){
            Ok(file)=>{
                let path=parent.path.join(name);let identity=object_identity(&file,&path,true)?;
                let mut child=self.retained()?;child.chain.push(HeldDirectory{file,identity,path});
                child.verify_private()?;Ok(Some(child))
            },
            Err(OpenFailure::Native(0xc0000034))=>Ok(None),
            Err(error)=>Err(error.message()),
        }
    }
    /// Publish one fully initialized private sibling with a native no-overwrite
    /// rename, followed by same-handle validation. A simple destination leaf
    /// with NULL RootDirectory keeps the source object's exact parent.
    /// Callers must close old path-bound children and compare the persisted
    /// child bindings again after reopening the published name.
    pub(super) fn publish_private_directory(&self,draft:&str,destination:&str,expected:&str)->R<()> {
        self.verify()?;let target=leaf_name(destination)?;let parent=self.last()?;
        let file=relative_open_mode(parent,draft,true,OPEN,DIRECTORY_ACCESS|0x0001_0000)?;
        let path=parent.path.join(draft);let identity=object_identity(&file,&path,true)?;
        let mut held=self.retained()?;held.chain.push(HeldDirectory{file,identity,path});
        held.verify_private()?;
        if held.binding()?!=expected{return Err("native initialization draft object changed".into())}
        // A non-NULL RootDirectory (or a full pathname) makes NT reopen the
        // target parent for write, conflicting with our read-only sharing.
        // FILE_RENAME_INFORMATION's simple-leaf/NULL-root form renames within
        // the exact source parent, whose complete authority remains retained.
        #[repr(C)] struct Rename {replace:u8,root:Handle,length:u32,name:[u16;1]}
        let offset=std::mem::offset_of!(Rename,name);let length=offset+target.len()*2;
        let mut bytes=vec![0usize;(length+std::mem::size_of::<usize>()-1)/std::mem::size_of::<usize>()];
        let rename=bytes.as_mut_ptr().cast::<Rename>();
        unsafe {
            (*rename).replace=0;(*rename).root=std::ptr::null_mut();(*rename).length=(target.len()*2) as u32;
            std::ptr::copy_nonoverlapping(target.as_ptr(),bytes.as_mut_ptr().cast::<u8>().add(offset).cast::<u16>(),target.len());
        }
        let mut status=IoStatusBlock{status:0,information:0};
        let result=unsafe{NtSetInformationFile(held.last()?.file.as_raw_handle(),&mut status,bytes.as_ptr().cast(),length as u32,10)};
        if result!=0{return Err(format!("native no-overwrite initialization publication denied; NTSTATUS={:#010x}",result as u32))}
        held.chain.last_mut().ok_or("native draft authority unavailable")?.path=parent.path.join(destination);
        held.verify_private()?;
        if held.binding()?!=expected{return Err("native initialization publication object changed".into())}
        Ok(())
    }
    pub(super) fn create_directory(&self, name: &str) -> R<Self> { self.child_directory(name, true) }
    pub(super) fn create_private_directory(&self,name:&str)->R<Self>{
        let (directory,fresh)=self.private_directory(name,false)?;
        if !fresh{return Err("private directory already exists".into())}Ok(directory)
    }
    pub(super) fn open_or_create_private_directory(&self,name:&str)->R<(Self,bool)>{self.private_directory(name,true)}
    fn private_directory(&self,name:&str,allow_existing:bool)->R<(Self,bool)>{
        #[link(name="advapi32")] extern "system"{
            fn ConvertStringSecurityDescriptorToSecurityDescriptorW(text:*const u16,revision:u32,out:*mut Handle,size:*mut u32)->i32;
            fn ConvertSidToStringSidW(sid:Handle,out:*mut *mut u16)->i32;
        }
        #[link(name="kernel32")]extern "system"{fn LocalFree(pointer:Handle)->Handle;}
        struct Security(Handle);impl Drop for Security{fn drop(&mut self){unsafe{LocalFree(self.0);}}}
        let token=current_token_user()?;let sid=unsafe{*(token.as_ptr().cast::<Handle>())};
        let mut sidtext=std::ptr::null_mut();
        if unsafe{ConvertSidToStringSidW(sid,&mut sidtext)}==0{return Err("native directory owner SID invalid".into())}
        let _sidtext=Security(sidtext.cast());let mut length=0;while length<256&&unsafe{*sidtext.add(length)}!=0{length+=1;}
        if length==256{return Err("native directory SID exceeds bound".into())}
        let text=String::from_utf16(unsafe{std::slice::from_raw_parts(sidtext,length)}).map_err(|_|"native directory SID encoding invalid")?;
        let sddl:Vec<u16>=format!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{text})").encode_utf16().chain(Some(0)).collect();
        let mut security=std::ptr::null_mut();
        if unsafe{ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(),1,&mut security,std::ptr::null_mut())}==0{return Err("private directory descriptor unavailable".into())}
        let _security=Security(security);self.verify()?;let parent=self.last()?;
        match native_relative_open_secure(parent,name,true,CREATE,DIRECTORY_ACCESS,security){
            Ok(file)=>{let mut child=self.retained()?;let path=parent.path.join(name);let identity=object_identity(&file,&path,true)?;
                child.chain.push(HeldDirectory{file,identity,path});child.verify_private()?;Ok((child,true))},
            Err(OpenFailure::Native(0xc0000035)) if allow_existing=>{let child=self.open_directory(name)?;child.verify_private()?;Ok((child,false))},
            Err(error)=>Err(error.message()),
        }
    }
    /// Only a native name collision selects Existing. Access/sharing/policy
    /// errors never imply absence and never trigger reseeding or adoption.
    pub(super) fn open_or_create_directory(&self,name:&str)->R<(Self,bool)> {
        self.verify()?;let parent=self.last()?;
        match native_relative_open_mode(parent,name,true,CREATE,DIRECTORY_ACCESS) {
            Ok(file)=>{let mut child=self.retained()?;let path=parent.path.join(name);
                let identity=object_identity(&file,&path,true)?;
                child.chain.push(HeldDirectory{file,identity,path});child.verify()?;Ok((child,true))},
            Err(OpenFailure::Native(0xc0000035))=>Ok((self.open_directory(name)?,false)),
            Err(error)=>Err(error.message()),
        }
    }
    pub(super) fn open_file(&self, name: &str) -> R<AuthoritativeFile> { self.file(name, false) }
    pub(super) fn create_file(&self, name: &str) -> R<AuthoritativeFile> { self.file(name, true) }
    /// The SQLite VFS retains this exclusive object, not a checked path, across
    /// engine close/reopen. OPEN_IF is used only for initial admission; a VFS
    /// delete followed by recreate must use CREATE, never adopt a replacement.
    pub(super) fn database_file(&self, name: &str, disposition: DatabaseDisposition) -> R<PinnedDatabaseFile> {
        self.verify()?;
        let parent = self.last()?;
        let file = relative_open_mode(parent, name, false, match disposition {
            DatabaseDisposition::Existing => OPEN,
            DatabaseDisposition::CreateNew => CREATE,
            DatabaseDisposition::RecoverSidecar => 3, // FILE_OPEN_IF
        },
            FILE_READ_WRITE_ACCESS | 0x0001_0000)?; // DELETE, still no sharing
        let path = parent.path.join(name);
        let identity = object_identity(&file, &path, false)?;
        let authority = self.retained()?;
        Ok(PinnedDatabaseFile { file, identity, path, authority, trace: PinTrace(crate::diagnostics::next_resource_id()) })
    }
    fn file(&self, name: &str, create: bool) -> R<AuthoritativeFile> {
        self.verify()?;
        let parent = self.last()?;
        let file = relative_open(parent, name, false, create)?;
        let path = parent.path.join(name);
        let identity = object_identity(&file, &path, false)?;
        Ok(AuthoritativeFile { file, identity, path, authority: self.retained()? })
    }
}

/// Private VFS backing object. All reads/writes/truncation use this exact
/// native file; no Win32 filename-based SQLite VFS is delegated to.
pub(super) struct PinnedDatabaseFile {
    pub(super) file: File, identity: ObjectIdentity, path: PathBuf, authority: DirectoryAuthority,
    // Fields drop in declaration order. Record release after the native handles close.
    trace: PinTrace,
}
struct PinTrace(u64);
impl Drop for PinTrace {
    fn drop(&mut self) {
        crate::diagnostics::current_resource_event(crate::diagnostics::Event::PinReleased, self.0);
    }
}
impl PinnedDatabaseFile {
    pub(super) fn trace_id(&self) -> u64 { self.trace.0 }
    pub(super) fn binding(&self) -> R<String> {
        self.verify()?;
        Ok(self.identity.binding())
    }
    pub(super) fn verify(&self) -> R<()> {
        self.authority.verify()?;
        if object_identity(&self.file, &self.path, false)? != self.identity {
            return Err("native database object identity changed".into());
        }
        Ok(())
    }
    pub(super) fn verify_private(&self)->R<()> {self.verify()?;private_acl(&self.file)}
    pub(super) fn delete(self) -> R<()> {
        self.verify()?;
        #[repr(C)] struct Disposition { delete: u8 }
        #[link(name="kernel32")] extern "system" {
            fn SetFileInformationByHandle(file: Handle, class: u32, data: *const c_void, size: u32) -> i32;
        }
        let disposition = Disposition { delete: 1 };
        if unsafe { SetFileInformationByHandle(self.file.as_raw_handle(), 4,
            (&disposition as *const Disposition).cast(), std::mem::size_of::<Disposition>() as u32) } == 0 {
            return Err("native database handle deletion denied".into());
        }
        // Last exclusive handle closes here. The VFS remembers that the name
        // is absent and permits only CREATE, not adoption, on a later open.
        Ok(())
    }
}

/// I/O cannot outlive the retained directory chain. A verified PathBuf is never
/// returned as an authority to a path-based storage engine.
pub(super) struct AuthoritativeFile {
    file: File, identity: ObjectIdentity, path: PathBuf, authority: DirectoryAuthority,
}
impl AuthoritativeFile {
    pub(super) fn binding(&self) -> R<String> {
        self.verify()?;
        Ok(self.identity.binding())
    }
    pub(super) fn verify_private(&self)->R<()> {self.verify()?;private_acl(&self.file)}
    fn verify(&self) -> R<()> {
        self.authority.verify()?;
        if object_identity(&self.file, &self.path, false)? != self.identity {
            return Err("native file object changed".into());
        }
        Ok(())
    }
    pub(super) fn read_bytes(&mut self, maximum: usize) -> R<Vec<u8>> {
        self.verify()?;
        if self.file.metadata().map_err(|_| "native file metadata unavailable")?.len() > maximum as u64 {
            return Err("native file exceeds read bound".into());
        }
        self.file.seek(SeekFrom::Start(0)).map_err(|_| "native file seek failed")?;
        let mut bytes = Vec::new();
        let mut block = [0u8; 4096];
        loop {
            self.verify()?;
            let n = self.file.read(&mut block).map_err(|_| "native file read failed")?;
            if n == 0 { break; }
            if bytes.len().saturating_add(n) > maximum { return Err("native file exceeds read bound".into()); }
            bytes.extend_from_slice(&block[..n]);
        }
        self.verify()?;
        Ok(bytes)
    }
    pub(super) fn write_new(&mut self, bytes: &[u8]) -> R<()> {
        self.verify()?;
        if self.file.metadata().map_err(|_| "native file metadata unavailable")?.len() != 0 {
            return Err("native write requires a new empty object".into());
        }
        self.file.seek(SeekFrom::Start(0)).map_err(|_| "native file seek failed")?;
        self.file.write_all(bytes).map_err(|_| "native file write failed")?;
        self.file.sync_all().map_err(|_| "native file synchronization failed")?;
        self.verify()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command, sync::{Arc, Barrier}};
    fn fixture() -> PathBuf {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
        let root = workspace.join("phase-8c-profile").join("native-policy-fixtures")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&root).unwrap(); root
    }
    #[test]
    fn private_directory_publication_retains_parent_identity_and_never_overwrites(){
        let root=fixture();let parent=DirectoryAuthority::open_existing(&root).unwrap();
        assert!(parent.existing_private_directory("published").unwrap().is_none());
        let draft=parent.create_private_directory("draft").unwrap();let identity=draft.binding().unwrap();
        let mut data=draft.create_file("canary").unwrap();data.write_new(b"synthetic staged identity").unwrap();drop(data);drop(draft);
        assert!(OpenOptions::new().access_mode(0x2).share_mode(7).custom_flags(OPEN_REPARSE_POINT|BACKUP_SEMANTICS).open(&root).is_err(),"publication parent must retain write-sharing exclusion");
        assert!(fs::rename(&root,root.with_extension("substituted")).is_err(),"publication parent must retain delete-sharing exclusion");
        assert!(parent.publish_private_directory("draft","published","wrong-object").is_err());
        parent.publish_private_directory("draft","published",&identity).unwrap();
        assert!(parent.existing_private_directory("draft").unwrap().is_none());
        let published=parent.existing_private_directory("published").unwrap().unwrap();assert_eq!(published.binding().unwrap(),identity);
        assert_eq!(published.open_file("canary").unwrap().read_bytes(64).unwrap(),b"synthetic staged identity");drop(published);
        let other=parent.create_private_directory("other").unwrap();let other_id=other.binding().unwrap();drop(other);
        assert!(parent.publish_private_directory("other","published",&other_id).is_err(),"destination collision must never overwrite");
        assert!(root.join("other").is_dir());assert_eq!(fs::read(root.join("published/canary")).unwrap(),b"synthetic staged identity");
        drop(parent);fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn private_root_is_created_with_restricted_dacl_and_broad_writer_objects_are_denied(){
        let root=fixture();let authority=DirectoryAuthority::open_existing(&root).unwrap();
        let private=authority.create_private_directory("private").unwrap();private.verify_private().unwrap();
        let (same,fresh)=authority.open_or_create_private_directory("private").unwrap();assert!(!fresh);same.verify_private().unwrap();
        #[link(name="advapi32")]extern "system"{fn ConvertStringSecurityDescriptorToSecurityDescriptorW(text:*const u16,revision:u32,out:*mut Handle,size:*mut u32)->i32;}
        #[link(name="kernel32")]extern "system"{fn LocalFree(pointer:Handle)->Handle;}
        let sddl:Vec<u16>="D:P(A;OICI;FA;;;WD)\0".encode_utf16().collect();let mut descriptor=std::ptr::null_mut();
        assert_ne!(unsafe{ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(),1,&mut descriptor,std::ptr::null_mut())},0);
        let result=native_relative_open_secure(authority.last().unwrap(),"untrusted",true,CREATE,DIRECTORY_ACCESS,descriptor);
        unsafe{LocalFree(descriptor);}
        let file=result.map_err(OpenFailure::message).unwrap();assert!(private_acl(&file).is_err());drop(file);
        assert!(authority.open_or_create_private_directory("untrusted").is_err(),"existing untrusted ACL cannot be silently replaced");
        drop(same);drop(private);drop(authority);fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn retained_relative_handles_create_and_read_exact_synthetic_objects() {
        let root = fixture();
        let authority = DirectoryAuthority::open_existing(&root).unwrap();
        let repository = authority.create_directory("repository").unwrap();
        let mut file = repository.create_file("canary.txt").unwrap();
        file.write_new(b"handle-bound synthetic").unwrap();
        assert!(file.write_new(b"must not overwrite").is_err());
        assert!(repository.create_file("canary.txt").is_err(), "CREATE must never truncate an existing leaf");
        drop(file);
        let mut reopened = repository.open_file("canary.txt").unwrap();
        assert!(reopened.read_bytes(1).is_err());
        let bytes = reopened.read_bytes(128).unwrap();
        assert_eq!(bytes, b"handle-bound synthetic");
        drop(reopened); drop(repository); drop(authority);
        assert_eq!(fs::read(root.join("repository/canary.txt")).unwrap(), b"handle-bound synthetic");
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn relative_authority_denies_indirect_names_wrong_types_and_hardlinks() {
        let root = fixture();
        fs::write(root.join("plain.txt"), b"synthetic").unwrap();
        fs::hard_link(root.join("plain.txt"), root.join("alias.txt")).unwrap();
        let authority = DirectoryAuthority::open_existing(&root).unwrap();
        for name in ["", ".", "..", r"child\other", "child/other", "plain.txt:ads", "CON", "con.txt",
            "COM1.log", "LPT¹.txt", "CONIN$", "CONOUT$", "CLOCK$", "trailing.", "trailing ", r"C:\outside"] {
            assert!(authority.open_file(name).is_err(), "untrusted leaf {name:?}");
            assert!(authority.create_directory(name).is_err(), "untrusted directory leaf {name:?}");
        }
        assert!(authority.open_file("plain.txt").is_err(), "real hardlinks are rejected");
        assert!(authority.open_directory("plain.txt").is_err(), "files are not directory authority");
        assert!(DirectoryAuthority::open_existing(Path::new(r"\\?\C:\outside")).is_err());
        assert!(DirectoryAuthority::open_existing(Path::new(r"\\server\share")).is_err());
        drop(authority); fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn a_junction_cannot_be_admitted_as_a_relative_directory_or_final_file() {
        let root = fixture(); let target = root.join("target"); let junction = root.join("junction");
        fs::create_dir(&target).unwrap(); fs::write(target.join("canary.txt"), b"outside child").unwrap();
        let command = Command::new("cmd.exe").args(["/C", "mklink", "/J"]).arg(&junction).arg(&target).output().unwrap();
        assert!(command.status.success(), "junction setup failed: {}", String::from_utf8_lossy(&command.stderr));
        let authority = DirectoryAuthority::open_existing(&root).unwrap();
        assert!(authority.open_directory("junction").is_err());
        assert!(authority.open_file("junction").is_err());
        assert!(DirectoryAuthority::open_existing(&junction.join("canary.txt")).is_err());
        drop(authority); fs::remove_dir(junction).unwrap(); fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn retained_chain_blocks_directory_substitution_and_keeps_relative_io_on_the_verified_object() {
        let root = fixture(); let storage = root.join("storage"); let moved = root.join("moved");
        fs::create_dir(&storage).unwrap();
        let authority = DirectoryAuthority::open_existing(&storage).unwrap();
        // Deterministic check/use substitution point: the entire chain is held
        // before an attacker attempts a rename and before the child is created.
        assert!(fs::rename(&storage, &moved).is_err(), "held directory must deny rename/substitution");
        assert!(fs::remove_dir(&storage).is_err(), "held directory must deny delete");
        let mut file = authority.create_file("canary.txt").unwrap();
        assert!(fs::rename(&storage, &moved).is_err());
        assert!(fs::rename(storage.join("canary.txt"), storage.join("swapped.txt")).is_err());
        assert!(OpenOptions::new().write(true).open(storage.join("canary.txt")).is_err(), "held file denies a concurrent writer");
        assert!(fs::hard_link(storage.join("canary.txt"), storage.join("alias.txt")).is_err(),
            "held exclusive leaf must deny adding another name to the file object");
        file.write_new(b"original-object").unwrap();
        drop(file); drop(authority);
        assert_eq!(fs::read(storage.join("canary.txt")).unwrap(), b"original-object");
        fs::rename(&storage, &moved).unwrap(); // Positive control: sharing, not ACL failure, blocked substitution.
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn concurrent_substitution_fails_while_relative_children_are_created() {
        let root = fixture(); let storage = root.join("storage"); let moved = root.join("moved");
        fs::create_dir(&storage).unwrap();
        let authority = DirectoryAuthority::open_existing(&storage).unwrap();
        let start = Arc::new(Barrier::new(2)); let thread_start = Arc::clone(&start);
        let thread_storage = storage.clone(); let thread_moved = moved.clone();
        let attacker = std::thread::spawn(move || {
            thread_start.wait();
            for _ in 0..64 {
                assert!(fs::rename(&thread_storage, &thread_moved).is_err(), "rename must never replace a retained component");
                assert!(OpenOptions::new().write(true).share_mode(7)
                    .custom_flags(OPEN_REPARSE_POINT | BACKUP_SEMANTICS).open(&thread_storage).is_err(),
                    "an existing directory handle must deny the write access needed to replace its reparse data");
                std::thread::yield_now();
            }
        });
        start.wait();
        for index in 0..16 {
            let mut file = authority.create_file(&format!("child-{index}.txt")).unwrap();
            file.write_new(b"same-parent-object").unwrap();
        }
        attacker.join().unwrap(); authority.verify().unwrap();
        assert!(!moved.exists());
        drop(authority);
        for index in 0..16 {
            assert_eq!(fs::read(storage.join(format!("child-{index}.txt"))).unwrap(), b"same-parent-object");
        }
        fs::rename(&storage, &moved).unwrap();
        fs::remove_dir_all(root).unwrap();
    }
}
