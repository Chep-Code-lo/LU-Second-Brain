# Native desktop memory pilot

Windows-only, synthetic developer target. The LU package selects the pilot entry point with the opt-in Cargo feature `synthetic-memory-pilot`. With default features LU keeps its existing entry point. This crate also builds its own debug candidate with `desktop-pilot`. The alternate entry initializes a separate Tauri application and loads only the bundled pilot UI.

The Rust repository links to WinSQLite through the Windows SDK import library. It does not use Python at runtime. The reference comparison runs separately using the unmodified Python lab. A schema or freshness mismatch returns an error before protected results can be returned. Synthetic storage is plaintext.

| Component | Entry |
|---|---|
| Native approval, scope, expiry and rotation | [authority.rs](src/authority.rs) |
| SQLite wrapper and schema | [sql.rs](src/sql.rs) · [001.sql](migrations/001.sql) |
| Authorized CRUD, versioning, search, backup/restore | [repository.rs](src/repository.rs) |
| Scoped v3 import | [migration.rs](src/migration.rs) |
| Tauri commands, bounded worker and native approval dialog | [ipc.rs](src/ipc.rs) |
| Local/remote mock transport and transcript restrictions | [context.rs](src/context.rs) |
| Native tests and normalized Python comparison | [tests.rs](src/tests.rs) · [reference.py](tests/reference.py) |

Use the isolated harness and evidence paths in the Phase 2C handoff. The desktop runtime gate is separate from the source tests. This target is restricted to an approved synthetic profile. It does not provide a production account issuer or encrypted storage.
