//! Read-Only Delta Draft Studio adapter over `knowgraph-core::delta_studio`.

use serde_json::Value;

use crate::models::DeltaDraftRequest;
use crate::store::compiled::CompiledStore;

pub use knowgraph_core::delta_studio::{
    validate_and_preview_delta_at, validate_and_preview_delta_with_state, DeltaPreviewTimestamps,
};

pub fn validate_and_preview_delta(draft: &DeltaDraftRequest, store: &CompiledStore) -> Value {
    let target_graph = draft.target_graph.trim();
    let (canonical_state, existing_deltas) = if let Some(sdata) = store.slugs.get(target_graph) {
        (Some(sdata.resolve_canonical_state()), sdata.parsed_deltas.as_slice())
    } else {
        (None, &[][..])
    };
    validate_and_preview_delta_with_state(
        draft,
        store.raw_schema.as_ref(),
        canonical_state.as_deref(),
        existing_deltas,
    )
}
