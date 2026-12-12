use super::*;use crate::{
    learning::{Kind, Mode as LearningMode},
    learning_tests::{confirmed, input, submit},
    tests::{artifacts, caller, dir},
    cross_chat::Retriever,
};
use std::path::Path;
fn ms(t: Instant) -> f64 { t.elapsed().as_secs_f64() * 1000.0 }
fn stats(mut samples: Vec<f64>) -> Value {
    samples.sort_by(f64::total_cmp);
    let n = samples.len();
    json!({"n":n,"p50_ms":samples[n.div_ceil(2)-1],"p95_ms":samples[(95*n).div_ceil(100)-1]})
}
fn size(path: &Path) -> u64 {
    std::fs::read_dir(path).unwrap().flatten().map(|e|
                {
                    let p = e.path();
                    if p.is_dir() {
                        size(&p)
                    } else { e.metadata().unwrap().len() }
                }).sum()
}
fn usage() -> (f64, f64) {
    type Handle = *mut std::ffi::c_void;
    #[link(name="kernel32")]
    extern "system" {
        fn GetCurrentProcess()
        -> Handle;
        fn GetProcessTimes(process: Handle, created: *mut u64,
        ended: *mut u64, kernel: *mut u64, user: *mut u64)
        -> i32;
    }
    let (mut created, mut ended, mut kernel, mut user) = (0, 0, 0, 0);
    assert_ne!(unsafe{GetProcessTimes(GetCurrentProcess(),&mut created,&mut
        ended,&mut kernel,&mut user)},0);
    (crate::bench::peak_mib(), (user + kernel) as f64 / 10_000.0)
}
fn grant(h: &Host) -> Lease {
    let c = caller();
    let room = Room::AlphaA;
    let t = h.begin_room(&c, room).unwrap();
    h.finish_room_options(t, c.clone(), room, true, true, true, || Ok(true),
            || Ok(c)).unwrap()
}
#[test]
fn offline_dreaming_performance() {
    let c = caller();
    let mut output = vec![];
    for n in [1000, 10_000, 100_000] {
        let root = dir();
        let h = Host::open_research(&root).unwrap();
        let l = grant(&h);
        h.learning_mode(&c, &l, LearningMode::Review).unwrap();
        h.room_tx(&c, &l, Purpose::Learn, true,
                // Two independent fixture sources for each even-numbered canonical memory.
                |db, _, _|
                    {
                        let mut insert =
                            db.prepare("INSERT INTO memories(id,revision,kind,title,content,tags,keywords,confidence,pinned,sensitive,status,created,updated,fingerprint) VALUES(?,1,'semantic','Notes',?,'[]','[]',1,0,0,'verified',1,1,?)")?;
                        let mut source =
                            db.prepare("INSERT INTO sources VALUES(?,1,?,'fixture',1)")?;
                        let mut message =
                            db.prepare("INSERT INTO chat_messages VALUES('alpha-a',?,1,1,1,'user',?,?,0)")?;
                        let mut event =
                            db.prepare("INSERT INTO learning_events(id,room,msg,src_rev,digest,fingerprint,topic,kind,state,verification,stamp,memory) VALUES(?,'alpha-a',?,1,?,?,?,'knowledge','confirmed','user-confirmed',1,?)")?;
                        for i in 0..n {
                            let id = format!("ref-{i}");
                            let body = format!("Synthetic bilingual note Ghi chú {i}");
                            insert.run(&[&id, &body,
                                                &sha(normalized(&body)?.as_bytes())])?;
                            source.run(&[&id, "fixture/bench"])?;
                            let canonical = i - i % 2;
                            let claim =
                                format!("Synthetic bilingual note Ghi chú {canonical}");
                            let topic = format!("fixture group {}",i/4);
                            let dto = input(Kind::Knowledge, &topic, &claim);
                            let serialized = serde_json::to_string(&dto).unwrap();
                            let digest = sha(serialized.as_bytes());
                            let msg = format!("fixture-msg-{i}");
                            message.run(&[&msg, &digest, &serialized])?;
                            event.run(&[&format!("fixture-event-{i}"), &msg, &digest,
                                                &sha(normalized(&claim)?.as_bytes()), &topic,
                                                &format!("ref-{canonical}")])?;
                        }
                        Ok(())
                    }).unwrap();
        for i in 0..12 {
            let v =
                input(Kind::Preference, &format!("result {i}"),
                    &format!("Dream fixture cobalt {i}"));
            confirmed(&h, &l, &v);
            submit(&h, &l, &v);
        }
        let logical_size = |host: &Host, lease: &Lease| {
            host.room_tx(&c, lease, Purpose::Dream, false, |db, _, _| {
                Ok(number(&db.scalar("PRAGMA page_count", &[])?)? *
                   number(&db.scalar("PRAGMA page_size", &[])?)?)
            }).unwrap()
        };
        let database_before = logical_size(&h,&l);
        let before = size(&root);
        let cpu = usage().1;
        let workload =
            |i: usize|
                {
                    let start = Instant::now();
                    let q = format!("Dream fixture cobalt {}",i%12);
                    let e = Retriever::default();
                    assert!(!e.search(&h,&c,&l,&q,4096,e.ticket()).unwrap().evidence.is_empty());
                    ms(start)
                };
        h.dream_settings(&c, &l, Mode::Off, Task::Summary, 60000).unwrap();
        let off = stats((0..12).map(workload).collect());
        h.dream_settings(&c, &l, Mode::Manual, Task::Summary, 60000).unwrap();
        let (mut enqueue, mut claim_time, mut duplicates, mut read,
                mut consolidate, mut conflict, mut summary, mut complete,
                mut cancel) =
            (vec![], vec![], vec![], vec![], vec![], vec![], vec![], vec![],
                vec![]);
        for _ in 0..6 {
            let k = uuid();
            let t = Instant::now();
            let id = h.dream_enqueue(&c, &l, Task::Summary, &k).unwrap();
            enqueue.push(ms(t));
            let t = Instant::now();
            assert_eq!(h.dream_enqueue(&c,&l,Task::Summary,&k).unwrap(),id);
            duplicates.push(ms(t));
            let t = Instant::now();
            let claim = h.claim_job(&c, &l).unwrap().unwrap();
            claim_time.push(ms(t));
            let t = Instant::now();
            let data =
                h.room_tx(&c, &l, Purpose::Dream, false,
                        |db, room, _|
                            {
                                db.rows("SELECT event FROM dream_inputs WHERE job=? ORDER BY event",
                                                    &[&id])?.iter().map(|r|
                                            read_evidence(db, room, &id, &r[0])).collect::<R<Vec<_>>>()
                            }).unwrap();
            read.push(ms(t));
            for (task, v) in
                [(Task::Consolidation, &mut consolidate),
                        (Task::Conflict, &mut conflict),
                        (Task::Summary, &mut summary)] {
                let t = Instant::now();
                let _ =
                    generate(task, &data, now(),
                            ||
                                h.auth.guard(&c, &l, Purpose::Dream, |_| Ok(()))).unwrap();
                v.push(ms(t));
            }
            let proposals =
                generate(Task::Summary, &data, now(), || Ok(())).unwrap();
            let t = Instant::now();
            h.complete(&c, &l, &claim, &data, &proposals).unwrap();
            complete.push(ms(t));
            let j = h.dream_enqueue(&c, &l, Task::Summary, &uuid()).unwrap();
            let t = Instant::now();
            h.dream_control(&c, &l, &j, 1, Control::Cancel).unwrap();
            cancel.push(ms(t));
        }
        let mut decision = vec![];
        let panel = h.dream_panel(&c, &l).unwrap();
        for p in panel["proposals"].as_array().unwrap().iter().take(6) {
            let t = Instant::now();
            h.dream_review(&c, &l, p["id"].as_str().unwrap(), 1,
                    false).unwrap();
            decision.push(ms(t));
        }
        let mut busy = vec![];
        let mut paused = vec![];
        for i in 0..12 {
            let id = h.dream_enqueue(&c, &l, Task::Summary, &uuid()).unwrap();
            let current = h.claim_job(&c, &l).unwrap().unwrap();
            assert_eq!(current.id,id);
            let gate = std::sync::Barrier::new(2);
            std::thread::scope(|s|
                    {
                        let join =
                            s.spawn(||
                                    { gate.wait(); h.execute_claim(&c, &l, &current) });
                        gate.wait();
                        busy.push(workload(i));
                        join.join().unwrap().unwrap();
                    });
        }
        for i in 0..12 {
            h.dream_enqueue(&c, &l, Task::Summary, &uuid()).unwrap();
            let current = h.claim_job(&c, &l).unwrap().unwrap();
            let foreground = h.dreaming.foreground();
            assert!(h.execute_claim(&c,&l,&current).is_err());
            paused.push(workload(i));
            drop(foreground);
            h.dream_control(&c, &l, &current.id, current.rev + 1,
                    Control::Cancel).unwrap();
        }
        h.dream_settings(&c, &l, Mode::Scheduled, Task::Summary,
                60000).unwrap();
        let clock = now();
        let mut scheduling = vec![];
        for i in 1..=6 {
            h.dreaming.set_time(clock + i * 61000);
            let t = Instant::now();
            let j = h.dream_trigger(&c, &l).unwrap().unwrap();
            scheduling.push(ms(t));
            h.dream_control(&c, &l, &j, 1, Control::Cancel).unwrap();
        }
        h.dream_settings(&c, &l, Mode::Manual, Task::Summary, 60000).unwrap();
        let j = h.dream_enqueue(&c, &l, Task::Summary, &uuid()).unwrap();
        let _ = h.claim_job(&c, &l).unwrap().unwrap();
        drop(h);
        let t = Instant::now();
        let recovered = Host::open_research(&root).unwrap();
        let lease = grant(&recovered);
        let p = recovered.dream_panel(&c, &lease).unwrap();
        assert!(p["jobs"].as_array().unwrap().iter().any(|v|v["id"]==j&&v["state"]=="blocked-authorization"));
        let reopen = ms(t);
        let (peak, final_cpu) = usage();
        let after = size(&root);
        let database_after = logical_size(&recovered,&lease);
        output.push(json!({"background_memories":n,"eligible_learning_events":n+24,"enqueue":stats(enqueue),"claim":stats(claim_time),"duplicate_prevention":stats(duplicates),"batch_read":stats(read),"consolidation":stats(consolidate),"conflict":stats(conflict),"summary":stats(summary),"commit_proposals":stats(complete),"review_decision":stats(decision),"cancel":stats(cancel),"scheduling":stats(scheduling),"foreground_off":off,"foreground_concurrent":stats(busy),"foreground_paused":stats(paused),"recover_host_ms":reopen,"bytes_before":before,"bytes_after":after,"partition_bytes_before":database_before,"partition_bytes_after":database_after,"peak_working_set_mib":peak,"process_cpu_ms":final_cpu-cpu}));
    }
    std::fs::write(artifacts().join("dreaming-benchmark.json"),
            serde_json::to_vec_pretty(&output).unwrap()).unwrap();
}
