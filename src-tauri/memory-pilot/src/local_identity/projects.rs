//! Native-owned local project registry. Only random IDs and tombstones persist;
//! renderer project labels/owners/conversation IDs are never ownership evidence.
use super::*;
use std::collections::BTreeMap;
pub(super) struct Projects { entries: BTreeMap<String, bool>, active:String }
impl Projects {
    pub(super) fn open(host:&Host, initial:&str) -> R<Self> {
        let rows=host.native_projects(initial)?;
        let mut entries=BTreeMap::new();let mut active=None;
        for row in rows {
            if row.len()!=3 || !uuid::Uuid::parse_str(&row[0]).is_ok_and(|id| id.get_version_num()==4 && id.to_string()==row[0])
                || !matches!(row[1].as_str(),"0"|"1") || !matches!(row[2].as_str(),"0"|"1") {return Err("native project registry invalid".into());}
            if row[2]=="1" {if active.replace(row[0].clone()).is_some() || row[1]!="0" {return Err("quarantine: native active project invalid".into());}}
            entries.insert(row[0].clone(),row[1]=="1");
        }
        if !entries.contains_key(initial) || entries.len()>32 || entries.values().all(|deleted|*deleted) {return Err("native project registry limit".into());}
        Ok(Self {entries,active:active.ok_or("quarantine: native active project missing")?})
    }
    pub(super) fn resolve(&self, id: Option<&str>) -> R<String> {
        match id { Some(id) if self.entries.get(id)==Some(&false)=>Ok(id.into()), Some(_)=>Err("native project unavailable".into()),
            None=>self.resolve(Some(&self.active)) }
    }
    fn list(&self) -> Vec<String> { self.entries.iter().filter(|(_,deleted)|!**deleted).map(|(id,_)|id.clone()).collect() }
    fn append(&mut self, host:&Host, id:&str, deleted:bool, approved:impl Fn()->R<()>) -> R<()> {
        if !deleted && self.entries.len()>=32 {return Err("native project registry limit".into());}
        if deleted {self.resolve(Some(id))?;if self.list().len()<2{return Err("last local project cannot be removed".into());}}
        else if self.entries.contains_key(id) {return Err("native project already exists".into());}
        self.active=host.native_project_change(id,if deleted{"delete"}else{"create"}, approved)?;
        self.entries.insert(id.into(),deleted);Ok(())
    }

}
#[derive(Clone, Debug)]
pub(crate) enum ProjectAction { Create, Switch(String), Delete(String) }
pub(crate) struct ProjectApproval { pub profile: String, pub project: String, pub action: &'static str, pub prompt_lifetime: NativePromptLifetime }
impl LocalIdentity {
    pub(crate) fn projects(&self, window:&NativeWindow, lease:&Lease)->R<Vec<String>> {
        self.access(window,lease,Purpose::Read,|_,_| Ok(self.registry.projects.lock().map_err(|_|"native project registry unavailable")?.as_ref().ok_or("native project registry unavailable")?.list()))
    }
    /// IPC IDs select a registered local scope; only this native confirmation
    /// changes it. Every action ends locked and cannot issue memory authority.
    pub(crate) fn change_project(&self, window:&NativeWindow, lease:&Lease, action:ProjectAction,
        prompt:impl FnOnce(&ProjectApproval)->R<bool>, current:impl FnOnce()->R<NativeWindow>)->R<()> {
        let native_cancellation=self.native_cancellation.load(Ordering::Acquire);
        let operation=self.begin_operation(window,lease,Purpose::Read)?;
        let until=operation.until.min(Instant::now()+Duration::from_secs(120));
        let project=match &action { ProjectAction::Create=>Uuid::new_v4().to_string(), ProjectAction::Switch(id)|ProjectAction::Delete(id)=>{
            self.registry.projects.lock().map_err(|_|"native project registry unavailable")?.as_ref().ok_or("native project registry unavailable")?.resolve(Some(id))? }};
        let nonce=Uuid::new_v4();
        let (epoch, state_cancellation)={let mut state=self.state.lock().map_err(|_|"local identity unavailable")?;
            Self::window(&state,window)?; if state.epoch!=operation.epoch || operation.cancelled() {return Err("native project action expired".into());}
            self.lock_host()?;Self::advance(&mut state)?;state.pending=Some(nonce);(state.epoch,Arc::clone(&state.cancellation))};
        let prompt_lifetime=self.bind_production_prompt(NativePromptLifetime::generation(Arc::clone(&self.native_cancellation),native_cancellation)
            .also_generation(state_cancellation,epoch).deadline(until));
        let description=ProjectApproval {profile:self.registry.profile.profile.clone(),project:project.clone(),action:match action {ProjectAction::Create=>"Create isolated local project",ProjectAction::Switch(_)=>"Switch isolated local project",ProjectAction::Delete(_)=>"Remove local project access permanently"},
            prompt_lifetime:prompt_lifetime.also_generation(Arc::clone(&window.lifetime),operation.window_cancellation)};
        let approved=prompt(&description).unwrap_or(false);
        let same=current().as_ref()==Ok(window);
        self.require_runtime()?;
        let mut state=self.state.lock().map_err(|_|"local identity unavailable")?;
        let window_commit=window.commit_gate.write().map_err(|_|"native window commit gate unavailable")?;
        if window.lifetime.load(Ordering::Acquire)!=operation.window_cancellation {
            return Err("native project window invalidated before commit".into());
        }
        // Serialize the final project mutation against native-window
        // invalidation. The gate is acquired only after the user dialog ends.
        let approval=self.approval_gate.lock().map_err(|_|"native approval lifecycle unavailable")?;
        if self.native_cancellation.load(Ordering::Acquire)!=native_cancellation {
            return Err("native project approval expired or revoked".into());
        }
        Self::window(&state,window)?;
        if state.epoch!=epoch || state.pending!=Some(nonce) {return Err("native project action superseded".into());}
        if !approved || !same || Instant::now()>=until || description.prompt_lifetime.check().is_err() {
            Self::advance(&mut state)?;
            return Err("native project approval declined or expired".into());
        }
        let mut projects=self.registry.projects.lock().map_err(|_|"native project registry unavailable")?;
        let projects=projects.as_mut().ok_or("native project registry unavailable")?;
        // Registry lives in the independent encrypted witness, outside any partition snapshot.
        if self.host.is_encrypted_storage() {self.host.unlock_profile()?;}
        // Release short approval serialization before witness I/O. A revoke
        // can now publish its epoch even while this transaction retains state.
        drop(approval);
        drop(window_commit);
        let approved = || {
            if Instant::now() >= until || self.native_cancellation.load(Ordering::Acquire) != native_cancellation
                || window.lifetime.load(Ordering::Acquire)!=operation.window_cancellation {
                return Err("native project approval expired or revoked before commit".into());
            }
            // Do not call require_runtime here: its cleanup acquires `state`,
            // which this approved project transaction already retains.
            if let Some(runtime) = &self.production { runtime.revalidate()?; }
            Ok(())
        };
        let result:R<()>=(|| {match action {
            ProjectAction::Create=>{projects.append(&self.host,&project,false, approved)?;state.project=Some(project);},
            ProjectAction::Switch(_)=>{projects.resolve(Some(&project))?;projects.active=self.host.native_project_change(&project,"switch", approved)?;state.project=Some(project);},
            ProjectAction::Delete(_)=>{projects.append(&self.host,&project,true, approved)?;state.project=Some(projects.resolve(None)?);},
        } Ok(())})();
        let locked=self.lock_host();let advanced=Self::advance(&mut state);result?;locked?;advanced?;Ok(())
    }
}
