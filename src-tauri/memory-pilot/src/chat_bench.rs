use crate::{
    cross_chat::*, tests::{caller, dir, artifacts},
    *,
};
use std::{fs, time::Instant, sync::Arc};
use serde_json::{Value, json};
fn ms(t: Instant) -> f64 { t.elapsed().as_secs_f64() * 1000.0 }
fn dist(mut v: Vec<f64>) -> Value {
    v.sort_by(f64::total_cmp);
    json!({"samples":v.len(),"p50_ms":v[v.len().div_ceil(2)-1],"p95_ms":v[(v.len()*95).div_ceil(100)-1]})
}
fn open(h: &Host, r: Room) -> Lease {
    h.approve_room(caller(), r, true, || Ok(true), || Ok(caller())).unwrap()
}
#[test]
fn bilingual_cross_chat_sizes() {
    let mut data = vec![];
    for n in [1000, 10000, 100000] {
        let path = dir();
        let h = Host::open_research(&path).unwrap();
        let c = caller();
        let a = open(&h, Room::AlphaA);
        // Bulk generator seeds the ranking corpus only. The measured source and dedup writes use the native indexing APIs.
        let start = Instant::now();
        h.room_tx(&c, &a, Purpose::ChatIndex, true,
                |db, _, _|
                    {
                        let mut add =
                            db.prepare("INSERT INTO memories(id,revision,kind,title,content,tags,keywords,confidence,pinned,sensitive,status,created,updated,fingerprint) VALUES(?,1,'semantic','Ghi chú nghiên cứu',?,'[]','[]',0,0,0,'verified',1,1,?)")?;
                        let mut source =
                            db.prepare("INSERT INTO sources VALUES(?,1,?,'fixture',1)")?;
                        for i in 0..n {
                            let id = format!("fixture-{i}");
                            let body =
                                format!("Ghi chú dự án phục hồi. Local research journal marker{i}.");
                            add.run(&[&id, &body,
                                                &sha(normalized(&body)?.as_bytes())])?;
                            source.run(&[&id, &format!("dataset/{i}")])?;
                        }
                        Ok(())
                    }).unwrap();
        let load = ms(start);
        let stamp = Instant::now();
        let messages =
            (0..32).map(|i|
                        Message::user(Room::AlphaA, format!("pref-{i}"),
                            "preference | editor | Chọn màu ngọc lam".into())).collect::<Vec<_>>();
        assert_eq!(h.index_history(&c,&a,&messages).unwrap(),32);
        let index = ms(stamp);
        let start = Instant::now();
        let mut id = String::new();
        for m in &messages {
            let claim =
                h.extract_chat(&c, &a, &m.id, 1,
                            WriteKind::Explicit).unwrap().unwrap();
            if id.is_empty() {
                id = claim.id
            } else { assert_eq!(id,claim.id) }
        }
        let dedup = ms(start);
        let b = open(&h, Room::AlphaB);
        let engine = Arc::new(Retriever::default());
        let mut lookup=Vec::new();
        let mut ranking=Vec::new();
        let mut assembly=Vec::new();
        let mut mixed = vec![];
        let mut hit = vec![];
        let mut common = vec![];
        let mut selective = vec![];
        let mut correct = 0;
        for i in 0..32 {
            let q =
                if i % 2 == 0 {
                    "phục hồi".into()
                } else { format!("marker{}",(i*29)%n) };
            engine.cancel();
            let t = Instant::now();
            let r =
                engine.search(&h, &c, &b, &q, 2048, engine.ticket()).unwrap();
            let duration = ms(t);
            assert!(!r.cached);
            assert!(!r.evidence.is_empty());
            assert!(r.used<=2048);
            mixed.push(duration);
            let [fts,rank,context]=crate::chat_retrieval::PROFILE_MS.get();
            lookup.push(fts); ranking.push(rank); assembly.push(context);
            if i % 2 == 1 {
                selective.push(duration);
                if r.evidence[0].id == format!("fixture-{}",(i*29)%n) {
                    correct += 1
                }
            } else { common.push(duration) }
            let t = Instant::now();
            assert!(engine.search(&h,&c,&b,&q,2048,engine.ticket()).unwrap().cached);
            hit.push(ms(t));
        }
        assert_eq!(correct,16);
        assert!(engine.search(&h,&c,&b,"absentquartz",2048,engine.ticket()).unwrap().evidence.is_empty());
        let r =
            engine.search(&h, &c, &b, "ngọc lam", 2048,
                    engine.ticket()).unwrap();
        assert_eq!(r.evidence[0].id,id);
        let start = Instant::now();
        h.pin_chat_memory(&c, &b, &id, 1, true).unwrap();
        assert!(!engine.search(&h,&c,&b,"ngọc lam",2048,engine.ticket()).unwrap().cached);
        let invalidation = ms(start);
        let stale = engine.ticket();
        let t = Instant::now();
        engine.cancel();
        assert!(engine.search(&h,&c,&b,"journal",2048,stale).is_err());
        let cancel = ms(t);
        let other = open(&h, Room::Beta);
        let t = Instant::now();
        assert!(engine.search(&h,&c,&other,"journal",2048,engine.ticket()).unwrap().evidence.is_empty());
        let isolation = ms(t);
        drop(h);
        let start = Instant::now();
        let h = Host::open_research(&path).unwrap();
        let b = open(&h, Room::AlphaB);
        let r =
            engine.search(&h, &c, &b, "ngọc lam", 2048,
                    engine.ticket()).unwrap();
        assert_eq!(r.evidence[0].id,id);
        let reopen = ms(start);
        data.push(json!({"records":n,"additional_claims":1,"seed_ms":load,"batch_index_32_ms":index,"extract_and_merge_32_ms":dedup,
                    "mixed":dist(mixed),"broad":dist(common),"selective":dist(selective),"cache_hit":dist(hit),"lookup":dist(lookup),"rerank":dist(ranking),"assembly":dist(assembly),
                    "mutation_and_cold_search_ms":invalidation,"cancel_stale_ticket_ms":cancel,"negative_partition_ms":isolation,"reopen_approve_search_ms":reopen,
                    "peak_process_mib":crate::bench::peak_mib(),"english_expected_top1":correct,"english_queries":16,
                    "vietnamese_expected_top1":r.evidence.first().map(|v|&v.id)==Some(&id),"negative_controls":2}));
        fs::write(artifacts().join("phase3-benchmark.json"),
                serde_json::to_vec_pretty(&data).unwrap()).unwrap();
    }
}
