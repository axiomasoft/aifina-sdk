//! BLAKE3 dimension set canonicalizer re-exported from [`crate::dimensions::blake3_dimension_set`].

pub use crate::dimensions::blake3_dimension_set::{
    CanonicalDimensionSet, InternedDimensionSet, canonicalize_extra_dimensions,
    verify_conflict_bytes_match, verify_dimension_set_bijection,
};
