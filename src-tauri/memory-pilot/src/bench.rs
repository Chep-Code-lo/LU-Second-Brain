//! Explicit offline measurement fixture. Compiled only by cargo test with benchmark-fixture.
use super::tests::*;
use super::*;
use serde_json::{json, Value};
use std::{fs, time::Instant};
fn percentiles(values: &[f64]) -> Value {
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    json!({"n":v.len(),"p50":v[(v.len() as f64*0.5).ceil() as
            usize-1],"p95":v[(v.len() as f64*0.95).ceil() as usize-1],"p99":if
            v.len()>=100{Some(v[(v.len() as f64*0.99).ceil() as
                usize-1])}else{None}})
}
fn ms(t: Instant) -> f64 { t.elapsed().as_secs_f64() * 1000.0 }
#[test]
fn compare_native_fts_100k() {
    const N: usize = 100000;
    let path = dir();
    let host = Host::open_research(&path).unwrap();
    let c = caller();
    let start = Instant::now();
    let mut counts = vec![];
    for shard in 0..9 {
        let l =
            issue(&host,
                binding("account/bench", project(&format!("p{shard}"))));
        let mut batch = vec![];
        let mut count = 0;
        for i in 0..N {
            let j = if i % 10 < 8 { 0 } else { 1 + (i / 10 + i % 2) % 8 };
            if shard != j { continue }
            count += 1;
            batch.push(Entry {
                    id: format!("m-{i}"),
                    title: format!("Ghi chú nghiên cứu {i}"),
                    content: format!("Offline journal bộ nhớ dự án. Experiment {i} covers topic{} and evidence group{}.",i%211,i%19),
                    evidence: format!("fixture/{i}"),
                    kind: "semantic".into(),
                    tags: vec!["lab".into()],
                    keywords: vec!["ghi chú".into()],
                    confidence: 0.0,
                    pinned: false,
                    sensitive: false,
                });
            if batch.len() == 256 {
                host.batch(&c, &l, &batch).unwrap();
                batch.clear()
            }
        }
        if !batch.is_empty() { host.batch(&c, &l, &batch).unwrap() }
        counts.push(count);
    }
    let load = ms(start);
    let l = issue(&host, binding("account/bench", project("p0")));
    let mut mixed = vec![];
    let mut common = vec![];
    let mut selective = vec![];
    for i in 0..100 {
        let q =
            if i % 2 == 0 {
                "bo nho".to_owned()
            } else { format!("topic{}",i%211) };
        let t = Instant::now();
        let records = host.search(&c, &l, &q, 10).unwrap();
        let duration = ms(t);
        assert_eq!(records.len(),10);
        mixed.push(duration);
        if i % 2 == 0 {
            common.push(duration)
        } else { selective.push(duration) }
    }
    // Independent diagnostic queries run after measuring the public API. Both are scoped at native entry.
    let diagnostics =
        host.transaction(&c, &l, Purpose::Read, false,
                // rank is a pure BM25 control. Equal-score rows are allowed to differ in this diagnostic.
                |db, _|
                    {
                        let classic = crate::repository::SEARCH;
                        let narrow =
                            "WITH winners AS MATERIALIZED (SELECT m.rowid rid,bm25(lexical,5,1,3,2) score,m.pinned pin,(m.status='verified') ver,m.updated ts,m.id id FROM lexical JOIN memories m ON m.rowid=lexical.rowid WHERE lexical MATCH ? AND m.status IN ('active','verified') AND m.sensitive=0 ORDER BY score,pin DESC,ver DESC,ts DESC,m.id LIMIT ?) SELECT winners.id FROM winners ORDER BY score,pin DESC,ver DESC,ts DESC,id";
                        let mut ref_ms = vec![];
                        let mut variant_ms = vec![];
                        let mut rank_agreement = 0;
                        for i in 0..100 {
                            let q =
                                if i % 2 == 0 {
                                    "\"bo\" AND \"nho\"".into()
                                } else { format!("\"topic{}\"",i%211) };
                            let t = Instant::now();
                            let a = db.rows(classic, &[&q, "10"])?;
                            ref_ms.push(ms(t));
                            let t = Instant::now();
                            let b = db.rows(narrow, &[&q, "10"])?;
                            variant_ms.push(ms(t));
                            assert!(a.iter().map(|r|&r[0]).eq(b.iter().map(|r|&r[0])));
                            let ranked =
                                db.rows("SELECT m.id FROM lexical JOIN memories m ON m.rowid=lexical.rowid WHERE lexical MATCH ? AND rank MATCH 'bm25(5,1,3,2)' AND m.status IN ('active','verified') AND m.sensitive=0 ORDER BY rank LIMIT 10",
                                        &[&q])?;
                            if a.iter().map(|r| &r[0]).eq(ranked.iter().map(|r| &r[0]))
                                {
                                rank_agreement += 1
                            }
                        }
                        Ok(json!({"classic_full_rows_sql_ms":percentiles(&ref_ms),"narrow_ids_only_ms":percentiles(&variant_ms),"narrow_same_ids_and_order":100,"rank_only_same_order":rank_agreement,
                                    "plan":db.rows(&format!("EXPLAIN QUERY PLAN {classic}"),&["\"bo\" AND \"nho\"","10"])?,
                                    "common_matches":db.scalar("SELECT count(*) FROM lexical WHERE lexical MATCH ?",&["\"bo\" AND \"nho\""])?,
                                    "topic1_matches":db.scalar("SELECT count(*) FROM lexical WHERE lexical MATCH ?",&["\"topic1\""])?}))
                    }).unwrap();
    let mut audit_ms = Vec::new();
    let mut read_ms = Vec::new();
    for _ in 0..40 {
        let start = Instant::now();
        host.transaction(&c, &l, Purpose::Read, false, |db, _| {
            db.scalar("SELECT count(*) FROM retrieval_audit", &[])
        }).unwrap();
        read_ms.push(ms(start));
        let start = Instant::now();
        host.transaction(&c, &l, Purpose::Read, false, |db, _| {
            db.rows("INSERT INTO retrieval_audit(count,at) VALUES(10,?)", &[&now().to_string()])?;
            db.script("DELETE FROM retrieval_audit WHERE seq<=(SELECT max(seq)-256 FROM retrieval_audit)")
        }).unwrap();
        audit_ms.push(ms(start));
    }
    drop(host);
    let mut cold_ms = Vec::new();
    for _ in 0..20 {
        let start = Instant::now();
        let fresh=Host::open_research(&path).unwrap();
        let lease=issue(&fresh,binding("account/bench",project("p0")));
        assert_eq!(fresh.search(&c,&lease,"topic1",10).unwrap().len(),10);
        cold_ms.push(ms(start));
    }
    let size: u64 =
        fs::read_dir(path.join("partitions")).unwrap().map(|v|
                    v.unwrap().metadata().unwrap().len()).sum();
    let report =
        json!({"n":N,"scopes":counts,"sqlite":crate::sql::version(),"load_ms":load,"db_bytes":size,"mixed_ms":percentiles(&mixed),"common_ms":percentiles(&common),"selective_ms":percentiles(&selective),"diagnostics":diagnostics,"reopen_selective_ms":percentiles(&cold_ms),"authorized_read_tx_ms":percentiles(&read_ms),"authorized_audit_tx_ms":percentiles(&audit_ms),"peak_process_ram_mib":peak_mib(),"approximate_limit":false,"profile":"cargo test debug"});
    fs::write(artifacts().join("native-benchmark.json"),
            serde_json::to_vec_pretty(&report).unwrap()).unwrap();
}

pub(crate) fn peak_mib() -> f64 {
    #[repr(C)]
    struct Counters { size:u32, faults:u32, peak:usize, rest:[usize;7] }
    #[link(name="kernel32")]
    extern "system" {
        fn GetCurrentProcess()->*mut std::ffi::c_void;
        fn K32GetProcessMemoryInfo(process:*mut std::ffi::c_void,info:*mut Counters,size:u32)->i32;
    }
    let size=std::mem::size_of::<Counters>() as u32;
    let mut info=Counters{size,faults:0,peak:0,rest:[0;7]};
    assert_ne!(unsafe{K32GetProcessMemoryInfo(GetCurrentProcess(),&mut info,size)},0);
    info.peak as f64/1048576.0
}
