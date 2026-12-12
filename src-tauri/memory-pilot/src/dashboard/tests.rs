use super::*;
use crate::{tests::{dir,caller}, cross_chat::{Message,WriteKind}, learning::{Mode,Kind}, learning_tests::{input,submit}};
fn grant(h:&Host,room:Room,learn:bool,dream:bool,library:bool)->Lease{
    let c=caller();let ticket=h.begin_room(&c,room).unwrap();
    h.finish_room_library(ticket,c.clone(),room,true,learn,dream,library,||Ok(true),||Ok(c)).unwrap()
}
#[test]
fn optional_counts_distinguish_zero_from_denied_and_never_create_extra_schema(){
    let h=Host::open_research(&dir()).unwrap();let c=caller();let l=grant(&h,Room::AlphaA,false,false,false);
    let s=h.dashboard_session(&c,&l).unwrap();assert_eq!(s["schema"],3);assert_eq!(s["purposes"]["library"],false);
    assert!(!s.to_string().contains(&l.token));let totals=h.dashboard_overview(&c,&l).unwrap();
    assert_eq!(totals["memories"],0);assert!(totals["library"].is_null()&&totals["dream"].is_null()&&totals["learning"].is_null());
    let l=grant(&h,Room::AlphaA,true,false,true);h.library_import(&c,&l,"guide.txt",0,512,0).unwrap();let a=h.dashboard_overview(&c,&l).unwrap();
    assert_eq!(a["library"]["documents"],1);assert_eq!(a["library"]["nodes"],0);
    let candidate=h.dashboard_feed(&c,&l,Feed::Review,&Page::default()).unwrap()["rows"][0].clone();
    let rid=candidate["id"].as_str().unwrap();let rev=candidate["revision"].as_u64().unwrap();
    assert_eq!(h.dashboard_library_evidence(&c,&l,rid,rev,false).unwrap()["proof"]["name"],"guide.txt");
    assert!(h.dashboard_library_evidence(&c,&l,rid,rev+1,false).is_err());
    h.graph_change(&c,&l,crate::library::GraphAction::ReviewSource{id:candidate["id"].as_str().unwrap().into(),revision:candidate["revision"].as_u64().unwrap(),accept:true}).unwrap();
    assert_eq!(h.dashboard_overview(&c,&l).unwrap()["library"]["nodes"],1);
    for r in [Room::AlphaB,Room::Beta,Room::OtherOwner]{let foreign=grant(&h,r,true,true,true);
        assert!(h.dashboard_library_evidence(&c,&foreign,rid,rev,false).is_err());let summary=h.dashboard_overview(&c,&foreign).unwrap();assert_eq!(summary["library"]["documents"],0);assert_eq!(summary["library"]["nodes"],0);
        assert_eq!(h.dashboard_feed(&c,&foreign,Feed::Activity,&Page::default()).unwrap()["rows"],json!([]));}
    assert!(h.dashboard_session(&c,&l).is_err());assert!(h.begin_room(&c,Room::Private).is_err());
}
#[test]
fn memory_correction_history_and_delete_refresh_authorized_projection(){
    let h=Host::open_research(&dir()).unwrap();let c=caller();let l=grant(&h,Room::AlphaA,false,false,false);
    let m=Message::user(Room::AlphaA,"fixture".into(),"decision | colour | Amber paper".into());
    h.index_history(&c,&l,&[m]).unwrap();let first=h.extract_chat(&c,&l,"fixture",1,WriteKind::Explicit).unwrap().unwrap();
    let mut r=h.dashboard_memory(&c,&l,&first.id,first.revision).unwrap();
    if r["status"]!="verified"{h.confirm_chat(&c,&l,&first.id,first.revision).unwrap();r=h.dashboard_memories(&c,&l,&Page::default()).unwrap()["rows"][0].clone();}
    let next=h.correct_chat(&c,&l,&first.id,r["revision"].as_u64().unwrap(),"Blue paper").unwrap();
    let approved=h.confirm_chat(&c,&l,&next.id,next.revision).unwrap();
    assert!(h.confirm_chat(&c,&l,&next.id,next.revision).is_err());
    let d=h.dashboard_memory(&c,&l,&approved.id,approved.revision).unwrap();assert_eq!(d["content"],"Blue paper");assert!(!d["sources"].as_array().unwrap().is_empty());assert!(!d["versions"].as_array().unwrap().is_empty());
    assert_eq!(h.dashboard_overview(&c,&l).unwrap()["memories"],1);
    assert!(h.dashboard_feed(&c,&l,Feed::Activity,&Page::default()).unwrap()["rows"].as_array().unwrap().iter().any(|v|v["action"]=="corrected"));
    let filtered=Page{status:"verified".into(),query:"Blue".into(),..Default::default()};let list=h.dashboard_memories(&c,&l,&filtered).unwrap();assert_eq!(list["rows"].as_array().unwrap().len(),1);
    h.forget_chat_memory(&c,&l,&approved.id,approved.revision).unwrap();assert_eq!(h.dashboard_overview(&c,&l).unwrap()["memories"],0);
    assert_eq!(h.dashboard_memories(&c,&l,&filtered).unwrap()["rows"],json!([]));
    assert!(h.dashboard_memories(&c,&l,&Page{offset:20,head:list["head"].as_str().map(String::from),..Default::default()}).is_err());
}
#[test]
fn feed_reads_only_granted_domains_and_rejects_stale_learning_decisions(){
    let h=Host::open_research(&dir()).unwrap();let c=caller();let l=grant(&h,Room::AlphaA,true,false,false);
    h.learning_mode(&c,&l,Mode::Review).unwrap();let id=submit(&h,&l,&input(Kind::Decision,"scoped","Amber example"));
    let reviews=h.dashboard_feed(&c,&l,Feed::Review,&Page{class:"learning".into(),..Default::default()}).unwrap();
    assert_eq!(reviews["rows"][0]["id"],id);let r=reviews["rows"][0]["revision"].as_u64().unwrap();
    assert_eq!(h.dashboard_learning(&c,&l,&id,r).unwrap()["id"],id);
    h.review_learning(&c,&l,&id,r,true).unwrap();assert!(h.dashboard_learning(&c,&l,&id,r).is_err());assert!(h.review_learning(&c,&l,&id,r,false).is_err());
    let totals=h.dashboard_overview(&c,&l).unwrap();assert_eq!(totals["learning"]["confirmed"],1);assert_eq!(totals["learning"]["recent"][0][0],"scoped");
    assert!(h.dashboard_feed(&c,&l,Feed::Activity,&Page::default()).unwrap()["rows"].as_array().unwrap().iter().any(|v|v["id"]==id));
    let minimal=grant(&h,Room::AlphaA,false,false,false);let timeline=h.dashboard_feed(&c,&minimal,Feed::Activity,&Page{class:"learning".into(),..Default::default()}).unwrap();
    assert_eq!(timeline["rows"],json!([]));assert!(h.dashboard_learning(&c,&minimal,&id,r+1).is_err());
}
#[test]
fn pagination_is_bounded_and_filters_unsupported_private_records(){
    let h=Host::open_research(&dir()).unwrap();let c=caller();let l=grant(&h,Room::AlphaA,false,false,false);
    h.room_tx(&c,&l,Purpose::ChatManage,true,|db,_,_|{for i in 0..25{let id=format!("id{i:02}");db.rows("INSERT INTO memories(id,revision,kind,title,content,tags,keywords,confidence,pinned,sensitive,status,created,updated,fingerprint) VALUES(?,1,'semantic',?,?,'[]','[]',0,0,?,'verified',1,?,?)",&[&id,&id,&id,if i==0{"1"}else{"0"},&i.to_string(),&id])?;}Ok(())}).unwrap();
    let a=h.dashboard_memories(&c,&l,&Page::default()).unwrap();assert_eq!(a["rows"].as_array().unwrap().len(),20);
    let b=h.dashboard_memories(&c,&l,&Page{offset:20,head:a["head"].as_str().map(String::from),..Default::default()}).unwrap();
    assert_eq!(b["rows"].as_array().unwrap().len(),4);assert!(b["next"].is_null());assert!(h.dashboard_memory(&c,&l,"id00",1).is_err());
    assert_eq!(h.dashboard_memories(&c,&l,&Page{since:23,until:24,..Default::default()}).unwrap()["rows"].as_array().unwrap().len(),2);
}

#[test]
fn manual_first_reviewed_library_and_excerpts_are_user_initiated() {
    use crate::{dreaming,model_validation::manual::ManualFirst};
    let h=Host::open_research(&dir()).unwrap();
    let c=caller();let l=grant(&h,Room::AlphaA,true,true,true);
    let pilot=ManualFirst{host:&h};
    h.library_import(&c,&l,"guide.txt",0,512,0).unwrap();
    let queue=h.dashboard_feed(&c,&l,Feed::Review,&Page::default()).unwrap();
    let item=&queue["rows"][0];
    let id=item["id"].as_str().unwrap();let rev=item["revision"].as_u64().unwrap();
    assert_eq!(h.dashboard_library_evidence(&c,&l,id,rev,false).unwrap()["proof"]["name"],"guide.txt");
    h.graph_change(&c,&l,crate::library::GraphAction::ReviewSource{id:id.into(),revision:rev,accept:true}).unwrap();
    h.learning_mode(&c,&l,Mode::Review).unwrap();
    crate::learning_tests::confirmed(&h,&l,&input(Kind::Knowledge,"gauge","The gauge stores two rings."));
    let before=h.dashboard_overview(&c,&l).unwrap();
    assert_eq!(before["library"]["nodes"],1);
    assert_eq!(pilot.text_turn("The gauge stores two rings.").unwrap(),json!({"role":"user","content":"The gauge stores two rings."}));
    assert_eq!(h.dashboard_overview(&c,&l).unwrap(),before);
    h.dream_settings(&c,&l,dreaming::Mode::Manual,dreaming::Task::Summary,60000).unwrap();
    h.dream_enqueue(&c,&l,dreaming::Task::Summary,"08100000-0000-4000-8000-00000000d804").unwrap();
    h.dream_excerpts(&c,&l).unwrap();
    let panel=h.dream_panel(&c,&l).unwrap();
    assert!(panel["proposals"].as_array().unwrap().iter().any(|p|p["state"]=="pending" && p["reason"]=="deterministic-source-excerpts"));
    assert_eq!(h.dashboard_overview(&c,&l).unwrap()["memories"],before["memories"]);
}

// Synthetic SQL fixtures exercise the read projections without starting a parser
// or model. One source per node and a ring of edges make visibility losses exact.
fn projection_fixture(h:&Host,l:&Lease,n:usize) {
    h.room_tx(&caller(),l,Purpose::Library,true,|db,room,_|{
        for i in 0..n {
            let id=format!("{}-{i:02}",room.id());let body=format!("Synthetic node {id}");
            let at=(10+i).to_string();let digest=crate::sha(body.as_bytes());
            db.rows("INSERT INTO lib_docs(id,room,slot,name,mime,hash,size,revision,parser,created,updated,chunk_size,overlap)
                VALUES(?,?,?,?,'text/plain',?,16,1,'dashboard-test/1',?,?,128,0)",
                &[&id,room.id(),&id,&id,&digest,&at,&at])?;
            db.rows("INSERT INTO lib_chunks VALUES(?,?,1,0,?,?,0,16,'fixture',NULL)",&[&id,&id,&body,&digest])?;
            db.rows("INSERT INTO kg_nodes VALUES(?,?,?,?,'concept','synthetic',1,?,?)",&[&id,room.id(),&body,&body,&at,&at])?;
            db.rows("INSERT INTO kg_refs(id,node,chunk,src_rev,digest,start,end,alias,alias_norm,state)
                VALUES(?,?,?,1,?,0,16,'','','reviewed')",&[&id,&id,&id,&digest])?;
            db.rows("INSERT INTO lib_history VALUES(?,?,1,?,'import',?)",&[room.id(),&id,&digest,&at])?;
        }
        for i in 0..n {
            let src=format!("{}-{i:02}",room.id());let dst=format!("{}-{:02}",room.id(),(i+1)%n);
            let id=format!("edge-{src}");let at=(20+i).to_string();
            db.rows("INSERT INTO kg_edges VALUES(?,?,?,?,'RELATED_TO',1,'reviewed',?,NULL,?,?)",&[&id,room.id(),&src,&dst,&src,&at,&at])?;
        }
        Ok(())
    }).unwrap();
}

fn assert_library_projection(h:&Host,l:&Lease) {
    let expected=h.room_tx(&caller(),l,Purpose::Library,false,|db,room,_|{
        let mut expected=[0;3];
        for (i,sql) in ["SELECT count(*) FROM lib_docs WHERE room=? AND archived=0",
            "SELECT count(*) FROM kg_active WHERE room=?",
            "SELECT count(*) FROM kg_visible_edges WHERE room=? AND state='reviewed'"].iter().enumerate(){
            expected[i]=count(db,sql,&[room.id()])?;
        }
        assert_eq!(library_counts(db,room.id())?,expected);
        Ok(expected)
    }).unwrap();
    let actual=h.dashboard_overview(&caller(),l).unwrap();
    for (i,key) in ["documents","nodes","edges"].iter().enumerate(){assert_eq!(actual["library"][key],expected[i]);}
}

#[test]
fn summary_snapshot_matches_live_views_after_source_changes_and_scope_switches() {
    let h=Host::open_research(&dir()).unwrap();let c=caller();let l=grant(&h,Room::AlphaA,false,false,true);
    projection_fixture(&h,&l,32);assert_library_projection(&h,&l);
    let counts=h.dashboard_overview(&c,&l).unwrap();assert_eq!(counts["library"],json!({"documents":32,"nodes":32,"edges":32}));
    for sql in [
        "UPDATE kg_refs SET digest='changed' WHERE node='alpha-a-02'",
        "UPDATE kg_refs SET state='pending' WHERE node='alpha-a-06'",
        "UPDATE lib_docs SET archived=1 WHERE id='alpha-a-10'",
        "UPDATE lib_chunks SET rev=2 WHERE id='alpha-a-14'",
        "UPDATE lib_docs SET revision=2 WHERE id='alpha-a-18'",
        "UPDATE kg_edges SET state='pending' WHERE id='edge-alpha-a-24'",
        "DELETE FROM lib_chunks WHERE id='alpha-a-28'",
    ]{
        h.room_tx(&c,&l,Purpose::Library,true,|db,_,_|db.script(sql)).unwrap();
        assert_library_projection(&h,&l);
    }
    // AlphaB shares the owner/project partition but not the room; Beta and the
    // other owner select separate native partitions. No previous counts survive.
    for room in [Room::AlphaB,Room::Beta,Room::OtherOwner] {
        let other=grant(&h,room,false,false,true);projection_fixture(&h,&other,3);
        assert_library_projection(&h,&other);
        assert_eq!(h.dashboard_overview(&c,&other).unwrap()["library"],json!({"documents":3,"nodes":3,"edges":3}));
    }
    assert!(h.dashboard_overview(&c,&l).is_err());
    let fresh=grant(&h,Room::AlphaA,false,false,true);assert_library_projection(&h,&fresh);
    assert!(h.dashboard_overview(&c,&fresh).unwrap()["library"]["nodes"].as_u64().unwrap()<32);
}

#[test]
fn bounded_feed_merge_matches_unbounded_projection_for_pages_filters_and_grants() {
    let h=Host::open_research(&dir()).unwrap();let c=caller();let l=grant(&h,Room::AlphaA,true,true,true);
    projection_fixture(&h,&l,48);
    h.room_tx(&c,&l,Purpose::ChatManage,true,|db,_,_|{
        for i in 0..75 {
            let id=format!("memory-{i:02}");let at=(i+1).to_string();
            db.rows("INSERT INTO memories(id,revision,kind,title,content,tags,keywords,confidence,pinned,sensitive,status,created,updated,fingerprint)
                VALUES(?,1,'semantic',?,?,'[]','[]',0,0,?,?,?, ?,?)",
                &[&id,&id,&id,if i%9==0{"1"}else{"0"},if i%7==0{"pending"}else{"verified"},&at,&at,&id])?;
        }
        // Invisible high-time history must not consume a branch limit.
        db.script("UPDATE kg_refs SET digest='changed' WHERE node='alpha-a-47';
            UPDATE kg_history SET at=100000 WHERE id='alpha-a-47';
            UPDATE lib_docs SET archived=1 WHERE id='alpha-a-46';")
    }).unwrap();
    for (learn,dream,library) in [(false,false,false),(true,false,false),(true,true,true)] {
        let lease=grant(&h,Room::AlphaA,learn,dream,library);
        h.room_tx(&c,&lease,Purpose::ChatRecall,false,|db,room,b|{
            for kind in [Feed::Activity,Feed::Review] {
                let parts=feed_queries(kind,b,schema(db)?);
                let reference=format!("SELECT * FROM ({}) WHERE (?2='' OR channel=?2) ORDER BY {FEED_ORDER} LIMIT 21 OFFSET ?3",parts.join(" UNION ALL "));
                for channel in ["","memory","document","graph","learning","dream","unsupported"] {
                    for offset in [0,20,40,80,200] {
                        let off=offset.to_string();let bound=(offset+PAGE+1).to_string();
                        let expected=db.rows(&reference,&[room.id(),channel,&off])?;
                        let actual=db.rows(&feed_sql(&parts),&[room.id(),channel,&off,&bound])?;
                        assert_eq!(actual,expected,"channel={channel}, offset={offset}");
                    }
                }
            }
            Ok(())
        }).unwrap();
    }
}

#[test]
fn summary_revalidates_learning_endpoints_and_reviewed_proposal_sources() {
    use crate::{dreaming::{Mode as DreamMode,Task},library::GraphAction,learning_tests::confirmed};
    let h=Host::open_research(&dir()).unwrap();let c=caller();let l=grant(&h,Room::AlphaA,true,true,true);
    projection_fixture(&h,&l,3);h.learning_mode(&c,&l,Mode::Review).unwrap();
    let (_,target)=confirmed(&h,&l,&input(Kind::Decision,"atlas parser","Check source offsets"));
    confirmed(&h,&l,&input(Kind::Decision,"atlas indexing","Keep page citations"));
    h.dream_settings(&c,&l,DreamMode::Manual,Task::Relationship,60000).unwrap();
    h.dream_enqueue(&c,&l,Task::Relationship,&uuid::Uuid::new_v4().to_string()).unwrap();
    assert!(h.dream_work(&c,&l).unwrap().is_some());
    let panel=h.dream_panel(&c,&l).unwrap();
    let proposal=panel["proposals"].as_array().unwrap().iter().find(|v|v["kind"]=="relationship").unwrap();
    let id=proposal["id"].as_str().unwrap();let rev=proposal["revision"].as_str().unwrap().parse().unwrap();
    h.dream_review(&c,&l,id,rev,true).unwrap();
    let edge=h.graph_change(&c,&l,GraphAction::Dream{proposal:id.into()}).unwrap();
    h.graph_change(&c,&l,GraphAction::ReviewEdge{id:edge,revision:1,accept:true}).unwrap();
    assert_library_projection(&h,&l);
    assert_eq!(h.dashboard_overview(&c,&l).unwrap()["library"]["edges"],4);
    h.room_tx(&c,&l,Purpose::Dream,true,|db,_,_|{
        db.rows("UPDATE dream_proposals SET state='pending' WHERE id=?",&[id])?;Ok(())
    }).unwrap();
    assert_library_projection(&h,&l);assert_eq!(h.dashboard_overview(&c,&l).unwrap()["library"]["edges"],3);
    h.room_tx(&c,&l,Purpose::Learn,true,|db,_,_|{
        db.rows("UPDATE memories SET sensitive=1,revision=revision+1 WHERE id=?",&[&target.id])?;Ok(())
    }).unwrap();
    assert_library_projection(&h,&l);assert_eq!(h.dashboard_overview(&c,&l).unwrap()["library"]["nodes"],4);
}

#[test]
fn sparse_summary_sql_work_does_not_expand_all_possible_endpoint_pairs() {
    use std::cell::Cell;
    let mut work=Vec::new();
    for n in [64,512] {
        let h=Host::open_research(&dir()).unwrap();let l=grant(&h,Room::AlphaA,false,false,true);
        projection_fixture(&h,&l,n);
        let ticks=Cell::new(0usize);
        h.room_tx(&caller(),&l,Purpose::Library,false,|db,room,_|{
            db.interruptible(||{ticks.set(ticks.get()+1);false},||{
                assert_eq!(library_counts(db,room.id())?,[n as u64;3]);Ok(())
            })
        }).unwrap();
        work.push(ticks.get());
    }
    // Count SQLite progress quanta, not wall-clock latency. Eight times as many
    // nodes/real edges may do more indexed work, but must not turn into the 64x
    // probe growth of a Cartesian product of candidate endpoint identities.
    assert!(work[0]>0&&work[1]<=24*work[0],"SQLite work quanta: {work:?}");
}

#[test]
fn timeline_first_page_checks_live_prefix_without_sorting_a_whole_timestamp_group() {
    use std::cell::Cell;
    let mut work=Vec::new();
    for n in [64,512] {
        let h=Host::open_research(&dir()).unwrap();let l=grant(&h,Room::AlphaA,false,false,true);
        projection_fixture(&h,&l,n);
        // Batch imports legitimately share a timestamp. A constant channel in
        // the branch sort used to force source validation/sorting of all rows.
        h.room_tx(&caller(),&l,Purpose::Library,true,|db,_,_|db.script("UPDATE kg_history SET at=1")).unwrap();
        let ticks=Cell::new(0usize);
        h.room_tx(&caller(),&l,Purpose::ChatRecall,false,|db,room,b|{
            let sql=feed_sql(&feed_queries(Feed::Activity,b,schema(db)?));
            db.interruptible(||{ticks.set(ticks.get()+1);false},||{
                let rows=db.rows(&sql,&[room.id(),"graph","0","21"])?;
                assert_eq!(rows.len(),21);assert!(rows.iter().all(|r|r[0]=="graph"));Ok(())
            })
        }).unwrap();
        work.push(ticks.get());
    }
    // Fixed page size and indexed visibility probes should not scan an eightfold
    // larger timestamp group. Compare VM work, independent of machine latency.
    assert!(work[0]>0&&work[1]<=3*work[0],"SQLite feed work quanta: {work:?}");
}
