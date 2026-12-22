//! Privacy metadata inspection, lossless JPEG/PNG metadata scrubbing, and package scrub primitive.

use std::collections::BTreeSet;
use std::sync::Arc;

use memchr::memchr;
use rocx_contracts::{PartId, PrivacyAuditReport, PrivacyScrubOptions, PrivacyScrubReport};

use crate::errors::{StoreError, StoreRejection};
use crate::namespaces::{APP_PROPS_NS, DC_NS, W16CEX_NS, W16SE_NS, XmlNamespace};
use crate::opc::{
    REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_COMMENTS_EXTENSIBLE,
    REL_TYPE_COMMENTS_IDS, REL_TYPE_CORE_PROPERTIES, REL_TYPE_CUSTOM_PROPERTIES,
    REL_TYPE_EXTENDED_PROPERTIES, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE, REL_TYPE_PEOPLE,
    REL_TYPE_PRINTER_SETTINGS, TargetMode,
};
use crate::opc_names::{part_name_key, rels_part_for};
use crate::ops::comments::{collect_active_package_authors, sync_people_part};
use crate::ops::lifecycle::{LifecycleSummary, read_app_properties_summary, read_core_properties};
use crate::ops::review::accept_all_revisions_in_part;
use crate::ops::text::is_run_like;
use crate::ops::{is_rpr, push_unique_part};
use crate::package::OoxmlPackage;
use crate::package_edit::{
    ensure_part, remove_empty_rels_part, remove_part, remove_relationship, sync_content_types_bytes,
};
use crate::revision_view::read_tracking_settings;
use crate::store::StoryScope;
use crate::tree::{NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPart, OoxmlText};

const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const MAX_PNG_CHUNK_LEN: usize = 0x7FFF_FFFF;
const MAX_TREE_DEPTH: usize = 256;

const CRC32_TABLE: [u32; 256] = build_crc32_table();

mod scan_jpeg_segments;
pub use self::scan_jpeg_segments::scrub_image_metadata_bytes;
use self::scan_jpeg_segments::{
    build_crc32_table, collect_comment_mailto_rids, collect_comment_part_ids,
    collect_custom_property_part_ids, collect_modeled_non_rels_ids, collect_people_part_ids,
    count_comments_across_package, count_custom_props_in_part, count_people_and_comment_pii,
    count_people_records_in_part, find_any_part_id, find_raw_part_id, image_has_metadata,
    is_comment_marker, is_comment_rel_type, is_counted_revision_local,
    is_extra_revision_marker_local, is_main_comments_part, is_modern_comment_pii_elem_local,
    map_store_err, resolve_root_part_id,
};

mod scrub_printer_author;
pub use self::scrub_printer_author::{audit_privacy_metadata, core_part_has_privacy_metadata};
use self::scrub_printer_author::{
    prune_people_to_active_authors, scrub_app_properties_part, scrub_comments,
    scrub_core_properties_part, scrub_custom_properties, scrub_media_images, scrub_people_parts,
    scrub_printer_and_author_settings, scrub_revisions, scrub_rsids,
};

mod scrub;
pub use self::scrub::apply_scrub_privacy_metadata;
pub(crate) use self::scrub::apply_scrub_privacy_metadata_with_summary;

#[derive(Default)]
struct PartAuditStats {
    revisions: usize,
    rsids: usize,
    has_printer_or_xslt: bool,
}

#[cfg(test)]
mod tests;
