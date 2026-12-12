//! Bounded synthetic rehearsal of the existing v3 importer, not a production
//! migration endpoint. No IndexedDB, profile, filesystem import or owner remap.
//! The persisted shape is MemoryFile / memoryStore.ts::partialize: local
//! `state.entries`, separate `accountCollections`, and partitioned forget marks.
#![cfg(test)]

use crate::{migration::Report,sql::R,Caller,Host,Lease,Purpose};
use serde_json::{json,Value};

const MAX_FIXTURE_ROWS:usize=128;
const MAX_FIXTURE_BYTES:usize=256*1024;

struct SyntheticV3 {
    envelope:Value,
}
impl SyntheticV3 {
    fn checked(envelope:Value)->R<Self> {
        if envelope["version"]!=3 {return Err("synthetic v3 fixture required".into())}
        let state=envelope["state"].as_object().ok_or("invalid synthetic state")?;
        let entries=state.get("entries").and_then(Value::as_array).ok_or("missing local fixture collection")?;
        let collections=state.get("accountCollections").and_then(Value::as_object).ok_or("missing fixture account collections")?;
        let mut rows=entries.len();
        for value in collections.values(){
            rows=rows.checked_add(value.as_array().ok_or("invalid fixture collection")?.len()).ok_or("oversized fixture")?;
            if rows>MAX_FIXTURE_ROWS {return Err("oversized fixture".into())}
        }
        let marks=state.get("forgotten").and_then(Value::as_array).ok_or("missing fixture deletion ledger")?;
        if rows>MAX_FIXTURE_ROWS || marks.len()>MAX_FIXTURE_ROWS ||
            serde_json::to_vec(&envelope).map_err(|_|"invalid fixture JSON")?.len()>MAX_FIXTURE_BYTES {
            return Err("oversized fixture".into())
        }
        Ok(Self{envelope})
    }
    fn rehearse(&self,h:&Host,c:&Caller,l:&Lease)->R<Report> {
        // A string in the input cannot choose an owner/partition. Inspect the
        // existing native capability before delegating to the real transaction.
        // Random local-profile identities have no proven legacy ownership map.
        // Fail closed instead of relabeling local/global data as a new account.
        h.auth.guard(c,l,Purpose::Migrate,|b|{
            if b.owner!="device" && !b.owner.strip_prefix("account/").is_some_and(|id|!id.is_empty()) {
                return Err("legacy ownership mapping unavailable".into())
            }
            b.scope.key()?;Ok(())
        })?;
        h.migrate(c,l,&self.envelope)
    }
}

mod tests {
    use super::*;
    use crate::{tests::{binding,caller,dir,issue,project},Scope};

    fn entry(id:&str,scope:Option<&str>)->Value {
        let mut row=json!({"id":id,"type":"reference","title":format!("Synthetic {id}"),
            "description":"Synthetic migration fixture","content":format!("Synthetic imported fact {id}"),
            "tags":["rehearsal"],"source":format!("message/{id}"),"sourceKind":"chat","createdAt":1,"updatedAt":2});
        if let Some(scope)=scope {row["scope"]=json!(scope);}
        row
    }
    fn snapshot()->Value {
        let mut stable=entry("stable",Some("alpha"));
        stable["embedding"]=json!({"model":"untrusted-legacy-encoder","dimension":2,"values":[0.1,0.2]});
        let mut sensitive=entry("sensitive",Some("alpha"));sensitive["sensitive"]=json!(true);
        let mut before=entry("before",Some("alpha"));before["supersededBy"]=json!("after");
        let mut after=entry("after",Some("alpha"));after["supersedesId"]=json!("before");
        let mut foreign=entry("forged-owner",Some("alpha"));foreign["owner"]=json!("account/b");
        json!({"version":3,"state":{
            "entries":[entry("unowned-local-global",None)],
            "accountCollections":{
                "a":[stable,sensitive,before,after,entry("global",None),entry("other-project",Some("beta")),foreign,entry("deleted",Some("alpha"))],
                "b":[entry("foreign-account",Some("alpha"))]},
            "forgotten":[{"partition":"[\"a\",\"alpha\"]","id":"deleted","title":"","content":"","at":3}]
        }})
    }
    fn setup()->(Host,Caller,Lease) {
        let h=Host::open_research(&dir()).unwrap();let c=caller();
        let l=issue(&h,binding("account/a",project("alpha")));(h,c,l)
    }

    #[test]
    fn native_bound_rehearsal_preserves_ids_provenance_restrictions_and_deletion() {
        let(h,c,l)=setup();let fixture=SyntheticV3::checked(snapshot()).unwrap();
        let report=fixture.rehearse(&h,&c,&l).unwrap();
        assert_eq!((report.imported,report.other_scope,report.rejected,report.blocked,report.marks,report.discarded_vectors),(4,2,1,1,1,1));
        assert!(h.list(&c,&l,20).unwrap().is_empty());
        h.transaction(&c,&l,Purpose::Read,false,|db,_|{
            assert_eq!(db.rows("SELECT id,status,sensitive FROM memories ORDER BY id",&[])?,vec![
                vec!["after".to_owned(),"pending".to_owned(),"0".to_owned()],
                vec!["before".to_owned(),"superseded".to_owned(),"0".to_owned()],
                vec!["sensitive".to_owned(),"pending".to_owned(),"1".to_owned()],
                vec!["stable".to_owned(),"pending".to_owned(),"0".to_owned()]]);
            assert_eq!(db.rows("SELECT first,second,relation FROM relationships",&[])?,vec![vec!["before".to_owned(),"after".to_owned(),"superseded-by".to_owned()]]);
            assert!(db.rows("SELECT evidence,actor FROM sources WHERE id='stable'",&[])?.iter().any(|r|r[0]=="[\"chat\",\"message/stable\"]"&&r[1]=="legacy"));
            assert_eq!(db.scalar("SELECT count(*) FROM embeddings",&[])?,"0");
            assert_eq!(db.scalar("SELECT count(*) FROM tombstones WHERE kind='id' AND digest='deleted'",&[])?,"1");
            Ok(())
        }).unwrap();
        assert_eq!(fixture.rehearse(&h,&c,&l).unwrap(),report);
        h.review(&c,&l,"stable",1,"synthetic/manual-review","verified",None).unwrap();
        h.delete(&c,&l,"stable",2).unwrap();h.rebuild(&c,&l).unwrap();
        // Exact checkpoint replay and a changed source envelope both respect the
        // native tombstone, including after lexical index reconstruction.
        assert_eq!(fixture.rehearse(&h,&c,&l).unwrap(),report);
        let mut changed=snapshot();changed["state"]["accountCollections"]["a"][0]["source"]=json!("message/stable-replayed");
        assert_eq!(SyntheticV3::checked(changed).unwrap().rehearse(&h,&c,&l).unwrap().blocked,2);
        assert!(h.get(&c,&l,"stable").is_err());assert!(h.search(&c,&l,"imported",20).unwrap().is_empty());
    }

    #[test]
    fn native_owner_scope_purpose_and_revocation_prevent_legacy_rebinding() {
        let(h,c,l)=setup();let fixture=SyntheticV3::checked(snapshot()).unwrap();
        let wrong_caller=Caller{webview:"other-window".into(),..c.clone()};
        assert!(fixture.rehearse(&h,&wrong_caller,&l).is_err());
        let mut read_only=binding("account/a",project("alpha"));read_only.purposes=vec![Purpose::Read];
        let limited=issue(&h,read_only);assert!(fixture.rehearse(&h,&c,&limited).is_err());
        assert!(fixture.rehearse(&h,&c,&l).is_err());
        let unsupported=issue(&h,binding("local-profile/11111111-1111-4111-8111-111111111111",Scope{kind:"global".into(),project:None,persona:None,room:None}));
        assert_eq!(fixture.rehearse(&h,&c,&unsupported).unwrap_err(),"legacy ownership mapping unavailable");
        let missing=issue(&h,binding("account/missing",project("alpha")));assert!(fixture.rehearse(&h,&c,&missing).is_err());
        let other=issue(&h,binding("account/b",project("alpha")));
        assert_eq!(fixture.rehearse(&h,&c,&other).unwrap().imported,1);
        h.transaction(&c,&other,Purpose::Read,false,|db,_|{
            assert_eq!(db.rows("SELECT id FROM memories",&[])?,vec![vec!["foreign-account".to_owned()]]);Ok(())
        }).unwrap();
        let global=Scope{kind:"global".into(),project:None,persona:None,room:None};
        let account_global=issue(&h,binding("account/a",global.clone()));
        assert_eq!(fixture.rehearse(&h,&c,&account_global).unwrap().imported,1);
        h.transaction(&c,&account_global,Purpose::Read,false,|db,_|{
            assert_eq!(db.rows("SELECT id FROM memories",&[])?,vec![vec!["global".to_owned()]]);Ok(())
        }).unwrap();
        // The legacy local collection requires its separate native device grant.
        let local=issue(&h,binding("device",global));
        assert_eq!(fixture.rehearse(&h,&c,&local).unwrap().imported,1);
        h.auth.revoke();assert!(fixture.rehearse(&h,&c,&local).is_err());
    }

    #[test]
    fn interrupted_rehearsal_rolls_back_rows_tombstones_checkpoint_and_retries() {
        let(h,c,l)=setup();let fixture=SyntheticV3::checked(snapshot()).unwrap();
        // Inject a real SQLite failure after ledger + earlier rows were written;
        // rollback is performed by Host::transaction, not a fake repository.
        h.transaction(&c,&l,Purpose::Migrate,true,|db,_|db.script(
            "CREATE TEMP TRIGGER stop_synthetic_import BEFORE INSERT ON memories WHEN new.id='after'
             BEGIN SELECT RAISE(ABORT,'synthetic migration interruption'); END;")).unwrap();
        assert!(fixture.rehearse(&h,&c,&l).is_err());
        h.transaction(&c,&l,Purpose::Read,false,|db,_|{
            for table in ["memories","tombstones","migration_checkpoints","migration_conflicts"]{
                assert_eq!(db.scalar(&format!("SELECT count(*) FROM {table}"),&[])?,"0");
            }
            db.script("DROP TRIGGER stop_synthetic_import")
        }).unwrap();
        assert_eq!(fixture.rehearse(&h,&c,&l).unwrap().imported,4);
        let mut conflict=snapshot();conflict["state"]["accountCollections"]["a"][0]["content"]=json!("Conflicting synthetic source revision");
        assert_eq!(SyntheticV3::checked(conflict).unwrap().rehearse(&h,&c,&l).unwrap().id_conflicts,1);
        h.transaction(&c,&l,Purpose::Read,false,|db,_|{
            assert_eq!(db.scalar("SELECT content FROM memories WHERE id='stable'",&[])?,"Synthetic imported fact stable");
            assert_eq!(db.scalar("SELECT count(*) FROM migration_conflicts WHERE id='stable'",&[])?,"1");Ok(())
        }).unwrap();
    }

    #[test]
    fn malformed_or_oversized_fixtures_are_rejected_without_a_live_data_path() {
        let mut unknown=snapshot();unknown["version"]=json!(2);assert!(SyntheticV3::checked(unknown).is_err());
        let mut bad=snapshot();bad["state"]["accountCollections"]["a"]=json!("not a collection");assert!(SyntheticV3::checked(bad).is_err());
        let mut large=snapshot();large["state"]["entries"]=json!((0..=MAX_FIXTURE_ROWS).map(|i|entry(&format!("oversize-{i}"),None)).collect::<Vec<_>>());
        assert!(SyntheticV3::checked(large).is_err());
        let mut bytes=snapshot();bytes["state"]["entries"][0]["content"]=json!("x".repeat(MAX_FIXTURE_BYTES));
        assert!(SyntheticV3::checked(bytes).is_err());
        let(h,c,l)=setup();let mut ledger=snapshot();ledger["state"]["forgotten"][0]["partition"]=Value::Null;
        assert!(SyntheticV3::checked(ledger).unwrap().rehearse(&h,&c,&l).is_err());
        h.transaction(&c,&l,Purpose::Read,false,|db,_|{
            assert_eq!(db.scalar("SELECT count(*) FROM memories",&[])?,"0");Ok(())
        }).unwrap();
    }
}
