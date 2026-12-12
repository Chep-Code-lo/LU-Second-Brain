use crate::{
    cross_chat::{Room, Retriever},
    learning::*, learning_tests::{input, key, grant, submit},
    tests::{caller, dir, artifacts},
    *,
};
use serde_json::{Value, json};
use std::{time::Instant, fs};
fn ms(start: Instant) -> f64 { start.elapsed().as_secs_f64() * 1000.0 }
fn distribution(mut x: Vec<f64>) -> Value {
    x.sort_by(f64::total_cmp);
    let n = x.len();
    json!({"n":n,"p50_ms":x[n.div_ceil(2)-1],"p95_ms":x[(n*95).div_ceil(100)-1]})
}
fn metric(ranks: &[usize]) -> Value {
    let n = ranks.len() as f64;
    let top = ranks.iter().filter(|&&i| i == 1).count() as f64 / n;
    json!({"n":n,"precision_at_1":top,"recall_at_1":top,"mrr":ranks.iter().map(|&p|if
            p==0{0.0}else{1.0/p as f64}).sum::<f64>()/n})
}
#[test]
fn offline_learning_quality() {
    if let Some(root) = std::env::var_os("LU_LEARNING_BENCH_CHILD") {
        let root = std::path::PathBuf::from(root);
        assert_eq!(root.parent(),Some(std::path::Path::new(&std::env::var_os("LU_PILOT_TEST_ROOT").unwrap())));
        let host = Host::open_research(&root).unwrap();
        let lease = grant(&host, Room::AlphaB);
        assert_eq!(Retriever::default().search(&host,&caller(),&lease,"cobalt",4096,0).unwrap().evidence.len(),1);
        return
    }
    let mut results = Vec::new();
    for count in [1000, 10000, 100000] {
        let path = dir();
        let h = Host::open_research(&path).unwrap();
        let l = grant(&h, Room::AlphaA);
        let c = caller();
        h.learning_mode(&c, &l, Mode::Review).unwrap();
        h.room_tx(&c, &l, Purpose::Learn, true,
                |db, _, _|
                    {
                        let mut ins =
                            db.prepare("INSERT INTO memories(id,revision,kind,title,content,tags,keywords,confidence,pinned,sensitive,status,created,updated,fingerprint) VALUES(?,1,'semantic','Notes',?,'[]','[]',0,0,0,'verified',1,1,?)")?;
                        let mut source =
                            db.prepare("INSERT INTO sources VALUES(?,1,?,'fixture',1)")?;
                        for i in 0..count {
                            let id = format!("ref-{i}");
                            let body =
                                format!("Synthetic local notes. Ghi chú của dự án {i}");
                            ins.run(&[&id, &body,
                                                &sha(normalized(&body)?.as_bytes())])?;
                            source.run(&[&id, &format!("source/{i}")])?;
                        }
                        Ok(())
                    }).unwrap();
        let e = Retriever::default();
        let mut gold = vec![];
        let mut ingest = vec![];
        let mut validation = vec![];
        let mut duplicates = vec![];
        let mut persistence = vec![];
        for i in 0..16 {
            let term =
                if i % 2 == 0 {
                    format!("palette{i}")
                } else { format!("mực{i}") };
            let unseen = format!("alias{i}");
            let mut targets = vec![];
            // User labels alternate A/B independently of SQLite's ID order and ranking.
            for opt in ["A", "B"] {
                let value =
                    input(Kind::Decision, &format!("group{i} option {opt}"),
                        &format!("{term} {unseen} option {opt}"));
                let k = key();
                let t = Instant::now();
                value.validate().unwrap();
                validation.push(ms(t));
                let t = Instant::now();
                let id = h.submit_learning(&c, &l, &k, &value).unwrap();
                ingest.push(ms(t));
                let t = Instant::now();
                assert_eq!(h.submit_learning(&c,&l,&k,&value).unwrap(),id);
                duplicates.push(ms(t));
                let t = Instant::now();
                h.review_learning(&c, &l, &id, 1, true).unwrap();
                persistence.push(ms(t));
                let m =
                    h.room_tx(&c, &l, Purpose::Learn, false,
                            |db, _, _|
                                db.scalar("SELECT memory FROM learning_events WHERE id=?",
                                    &[&id])).unwrap();
                targets.push(Target { id: m, revision: 2 });
            }
            gold.push((term, unseen, targets[i % 2].clone()));
        }
        let mut baseline = vec![];
        let mut adaptive = vec![];
        let mut holdout_before = vec![];
        let mut holdout_after = vec![];
        let mut feedback = vec![];
        let mut base_ms = vec![];
        let mut adapt_ms = vec![];
        let rank =
            |items: &crate::cross_chat::SearchReport, id: &str|
                items.evidence.iter().position(|x|
                            x.id == id).map_or(0, |i| i + 1);
        for (q, unseen, t) in &gold {
            e.cancel();
            let timer = Instant::now();
            let r = e.search(&h, &c, &l, q, 4096, e.ticket()).unwrap();
            base_ms.push(ms(timer));
            baseline.push(rank(&r, &t.id));
            holdout_before.push(rank(&e.search(&h, &c, &l, unseen, 4096,
                                e.ticket()).unwrap(), &t.id));
            let mut f =
                input(Kind::Feedback, "query relevance",
                    "Relevant to this fixture");
            f.reaction = Some(Reaction::UsefulRetrieval);
            f.query = Some(q.clone());
            f.target = Some(t.clone());
            let timer = Instant::now();
            submit(&h, &l, &f);
            feedback.push(ms(timer));
            let timer = Instant::now();
            let r = e.search(&h, &c, &l, q, 4096, e.ticket()).unwrap();
            assert!(!r.cached);
            adapt_ms.push(ms(timer));
            adaptive.push(rank(&r, &t.id));
            holdout_after.push(rank(&e.search(&h, &c, &l, unseen, 4096,
                                e.ticket()).unwrap(), &t.id));
        }
        assert_eq!(holdout_after,holdout_before);
        let target = gold[0].2.clone();
        let mut update =
            input(Kind::Correction, "group0 option A",
                "Corrected cobalt selection");
        update.target = Some(target);
        let t = Instant::now();
        let correction = submit(&h, &l, &update);
        let conflict_ms = ms(t);
        h.review_learning(&c, &l, &correction, 1, true).unwrap();
        let t = Instant::now();
        assert_eq!(e.search(&h,&c,&l,"cobalt",4096,e.ticket()).unwrap().evidence.len(),1);
        let corrected = ms(t);
        let b = grant(&h, Room::Beta);
        assert!(e.search(&h,&c,&b,&gold[0].0,4096,e.ticket()).unwrap().evidence.is_empty());
        drop(h);
        let t = Instant::now();
        let h = Host::open_research(&path).unwrap();
        let b = grant(&h, Room::AlphaB);
        assert_eq!(e.search(&h,&c,&b,"cobalt",4096,e.ticket()).unwrap().evidence.len(),1);
        let reopen = ms(t);
        drop(h);
        let timer = Instant::now();
        let child =
            std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact",
                                    "learning_bench::offline_learning_quality",
                                    "--quiet"]).env("LU_LEARNING_BENCH_CHILD",
                        &path).output().unwrap();
        assert!(child.status.success());
        let process = ms(timer);
        let results_row =
            json!({"background_records":count,"labelled_pairs":16,"baseline":metric(&baseline),"adaptive":metric(&adaptive),
                    "unseen_baseline":metric(&holdout_before),"unseen_adaptive":metric(&holdout_after),"target_ids":gold.iter().map(|x|&x.2.id).collect::<Vec<_>>(),
                    "baseline_ranks":baseline,"adaptive_ranks":adaptive,"structural_validation":distribution(validation),"ingest_transaction":distribution(ingest),
                    "idempotent_retry":distribution(duplicates),"confirm_persist":distribution(persistence),"feedback":distribution(feedback),
                    "cold_baseline":distribution(base_ms),"post_feedback_cache_miss":distribution(adapt_ms),"stage_conflict_ms":conflict_ms,"corrected_search_ms":corrected,
                    "host_reopen_approve_search_ms":reopen,"process_restart_read_ms":process,"peak_process_mib":crate::bench::peak_mib(),"cross_project_results":0});
        results.push(results_row);
        fs::write(artifacts().join("learning-benchmark.json"),
                serde_json::to_vec_pretty(&results).unwrap()).unwrap();
    }
}
