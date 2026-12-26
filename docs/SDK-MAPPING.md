# How a run survives interruption

1. **Admission.** The operator supplies a registry outside the workload. [Onboarding](../src/onboarding.rs) resolves the approved commit and workflow from Git, not the working directory. A workflow cannot grant itself another check.
2. **Planning.** The embedded [Grapheme compiler](https://github.com/EntasisLabs/grapheme) parses the workflow using the CI vocabulary. The [planner](../src/bin/native/planner.rs) maps supported checks to argument lists. The scheduler evaluates dependencies, conditions and retry limits.
3. **Coordination.** [Stasis](https://github.com/EntasisLabs/stasis) persists the graph job in SQLite. The [runner](../src/bin/native/graph.rs) records progress as work advances. A worker lease gives temporary authority to publish, not exclusive ownership forever.
4. **Recovery.** After a lost lease, a new consumer can resume from durable progress. Interrupted work can repeat. An expired worker cannot commit over the new owner. Avoid non-idempotent side effects.
5. **Evidence.** In fleet mode the coordinator publishes the accepted evidence. The [store](STORAGE.md) separates attempt records from reusable cache data. A cache hit cannot change a failure into a pass. The dashboard renders snapshots; it does not decide the verdict.

The [manifest](../Cargo.toml) pins Grapheme by Git revision and `stasis-rs` 0.19.0 with SQLite. Build with the committed lockfile. The Stasis source used by the optional Linux workload is a separate input, not the runtime dependency.
