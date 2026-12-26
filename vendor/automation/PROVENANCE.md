Unmodified Apache-2.0 Grapheme snapshot, EntasisLabs/grapheme
`28a8609849f4b3adec8ba0854d8bcac90a50863f` (isolated RFC0 source, not a Cargo pin).
`src/lib.rs` and `packages/*.json` from `crates/grapheme-automation/`;
`samsara.gr` from `crates/grapheme-lsp/src/`; `proof/source/.samsara/ci.gr`
from `crates/grapheme-automation/tests/ci.gr`. Compare byte-for-byte when updating.
The module uses existing serde, serde_json and sha2 dependencies. Keep the
editor and planner catalog in lockstep; the pinned compiler remains unchanged.
