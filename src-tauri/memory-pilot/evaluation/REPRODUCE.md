# Reproduce the Phase 8A isolated measurements

Use the Phase 7 Git commit recorded in the recovery manifest and a separate clean checkout. Check the manifest hashes, run `git apply --check` on the tracked patch, apply it and restore the listed untracked source files. Verify each resulting working file against the manifest. Keep every earlier profile and build target intact.

The recovery bundle includes the allowlisted launchers and network-deny fixture. Supply the already verified offline toolchain, packages, synthetic parser fixtures and pinned model files in an isolated `phase-8a-profile`. The archive manifest identifies the source tree. Mirror it in the profile's `source` directory. The native launcher enforces the profile root and uses its own target and writable package cache. The Node launcher checks its fake user profile and denies network. The model worker reads only the fixed encoder/generator directory for its selected identifier and validates every expected file before initialization. Run only one real inference worker at a time. The desktop shell stays closed.

From the isolated profile, use the local Python interpreter with `-B` for the following scripts. For evaluation scripts the path prefix is `source/src-tauri/memory-pilot/evaluation/`.

1. Run `test_contracts.py` and `native.py deterministic test --locked --features mock-ipc --lib -- --test-threads=1`. Run the offline TypeScript, DOM and A/F/G suites using the packaged paths. The native journal crate is tested separately. A/F overlap G.
2. Run `run_models.py e5`, `run_models.py mini`, then `run_models.py qwen 1024`. The English encoder is a separate control. Keep cold-start and batch timings. All judgments live in the checked-in fixtures.
3. Run `run_models.py cancel e5 embedding`, `run_models.py cancel qwen extract`, `run_models.py cancel qwen summarize` and `context_probe.py` sequentially. Report actual prompt and generated token counts. Resource usage varies between runs.
4. Run the two native trials separately via `native.py TRIAL test --locked --features mock-ipc,model-evaluation --lib model_validation::tests::real::NAME -- --exact --test-threads=1`. The names are `real_encoder_and_phase7_ablation` and `real_cross_chat_and_dream`. Keep the model-produced output even if it fails the declared quality rules.
5. Run `score.py`. Compare the hybrid and Phase 7 lexical-plus-graph rows on held-out labels with the exact same budget. Rejected output, abstention, and passing software regression are distinct outcomes.

Prefer a fresh isolated profile for replay. The generation runner checkpoints each case and replaces its result file on a new run. Archive prior measurements first. Synthetic fixtures may be removed by retiring the isolated profile. Models may be reused only at the pinned identity. Reproducibility of scores across platforms or unrelated software versions has not been established.
