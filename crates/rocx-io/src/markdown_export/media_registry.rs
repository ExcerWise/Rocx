use super::{
    Arc, BTreeMap, ExportedMedia, IoError, OoxmlElement, OoxmlPackage, PartId, REL_TYPE_IMAGE,
    ResourceLimits, TargetMode, build_data_uri, classify_media_type, compute_sha256_hex,
    part_name_key, sanitize_media_prefix,
};

// ---------------------------------------------------------------------------
// Media Extraction & SHA-256 Registry
// ---------------------------------------------------------------------------

pub(super) struct MediaRegistry {
    pub(super) prefix: String,
    /// Emit media as inline `data:` URIs instead of sidecar files.
    pub(super) embed: bool,
    pub(super) by_part_key: BTreeMap<String, String>,
    pub(super) exported_by_path: BTreeMap<String, ExportedMedia>,
    pub(super) total_bytes: usize,
    pub(super) next_index: usize,
}

impl MediaRegistry {
    pub(super) fn new(raw_prefix: &str, embed: bool) -> Self {
        Self {
            prefix: sanitize_media_prefix(raw_prefix),
            embed,
            by_part_key: BTreeMap::new(),
            exported_by_path: BTreeMap::new(),
            total_bytes: 0,
            next_index: 1,
        }
    }

    pub(super) fn resolve_image_rel(
        &mut self,
        session_pkg: &OoxmlPackage,
        owner_part: &PartId,
        rel_id: &str,
        extract_media: bool,
        limits: &ResourceLimits,
    ) -> Result<Result<String, &'static str>, IoError> {
        let Some(rel) = session_pkg
            .relationships()
            .find_by_id(Some(owner_part), rel_id)
        else {
            return Ok(Err("image relationship not found"));
        };
        if rel.rel_type != REL_TYPE_IMAGE {
            return Ok(Err("drawing relationship is not an image"));
        }
        if rel.target_mode != TargetMode::Internal {
            return Ok(Err("external image link cannot be extracted"));
        }
        let Some(target) = &rel.resolved_target else {
            return Ok(Err("unresolved internal image target"));
        };

        let key = part_name_key(target.as_str());
        if let Some(existing_path) = self.by_part_key.get(&key) {
            return Ok(Ok(existing_path.clone()));
        }

        if !extract_media {
            return Ok(Err("image omitted because extract_media is false"));
        }

        let Some(bytes) = session_pkg.raw_part(target) else {
            return Ok(Err("referenced image part missing from package"));
        };
        let Some((ext, mime_type)) = classify_media_type(session_pkg, target, bytes) else {
            return Ok(Err("unsupported non-raster/non-SVG image format"));
        };

        if bytes.len() > limits.max_part_bytes {
            return Err(IoError::LimitExceeded(format!(
                "media part `{}` ({} bytes) exceeds max_part_bytes {}",
                target.as_str(),
                bytes.len(),
                limits.max_part_bytes
            )));
        }
        let next_total = self.total_bytes.saturating_add(bytes.len());
        if next_total > limits.max_memory_bytes || next_total > limits.max_package_bytes {
            return Err(IoError::LimitExceeded(format!(
                "extracted media total {next_total} bytes exceeds memory/package limit"
            )));
        }

        self.total_bytes = next_total;
        let reference = if self.embed {
            build_data_uri(mime_type, bytes)
        } else {
            self.register_sidecar(ext, mime_type, bytes)
        };
        self.by_part_key.insert(key, reference.clone());
        Ok(Ok(reference))
    }

    /// Records `bytes` as a sidecar media file and returns its relative output path.
    pub(super) fn register_sidecar(&mut self, ext: &str, mime_type: &str, bytes: &[u8]) -> String {
        let idx = self.next_index;
        self.next_index = self.next_index.saturating_add(1);
        let file_name = format!("img-{idx:03}.{ext}");
        let rel_path = if self.prefix.is_empty() {
            file_name
        } else {
            format!("{}/{file_name}", self.prefix)
        };

        let sha256_hex = compute_sha256_hex(bytes);
        self.exported_by_path.insert(
            rel_path.clone(),
            ExportedMedia {
                path: rel_path.clone(),
                mime_type: mime_type.to_owned(),
                bytes: Arc::from(bytes),
                sha256_hex,
            },
        );
        rel_path
    }

    pub(super) fn into_sorted_media(self) -> Vec<ExportedMedia> {
        self.exported_by_path.into_values().collect()
    }
}

// ---------------------------------------------------------------------------
// Footnotes & Endnotes Catalog and Tracker
// ---------------------------------------------------------------------------

pub(super) struct NoteEntry<'a> {
    pub(super) part_id: PartId,
    pub(super) element: &'a OoxmlElement,
}
