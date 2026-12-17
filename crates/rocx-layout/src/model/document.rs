use super::{
    Arc, BTreeMap, BookmarkPageLocation, CollectedCaptionEntry, CollectedIndexEntry,
    CollectedTocEntry, CompatibilityModeClass, DocumentViewMode, LayoutHasher,
    LayoutQueryIndexData, MarkupFilter, MarkupViewMode, NodeId, OnceLock, PageBackground,
    PageLayout, ParagraphComposerMode, build_layout_query_index, hash_page_background,
};

/// Complete laid-out document produced by full or incremental layout passes.
#[derive(Debug, Clone, PartialEq)]
pub struct DocumentLayout {
    /// Ordered laid-out pages (`Arc<PageLayout>` for pointer-identity reuse in Task 9).
    pub pages: Arc<[Arc<PageLayout>]>,
    /// Resolved bookmark locations (page index, formatted page number, and heading text).
    pub bookmarks: BTreeMap<String, BookmarkPageLocation>,
    /// Total section count in the document.
    pub section_count: usize,
    /// Style/theme/compatibility digest from `StyleCascade::cache_token()`.
    pub style_cache_token: [u8; 32],
    /// Compatibility mode generation for this layout pass.
    pub compat_mode_class: CompatibilityModeClass,
    /// Collected TOC entries (from headings, outline levels, and `TC` fields).
    pub toc_entries: Arc<[CollectedTocEntry]>,
    /// Collected caption entries (from paragraphs containing `SEQ <label>` fields).
    pub caption_entries: Arc<[CollectedCaptionEntry]>,
    /// Collected index entries (from `XE` fields).
    pub index_entries: Arc<[CollectedIndexEntry]>,
    /// Distinct cited source tags in document reading order (used by IEEE bibliographies).
    pub cited_tags: Arc<[String]>,
    /// Markup view mode active when this document layout was computed.
    pub markup_mode: MarkupViewMode,
    /// Reviewer and markup category visibility filter active for this document layout.
    pub markup_filter: MarkupFilter,
    /// Document canvas view mode active when this document layout was computed.
    pub view_mode: DocumentViewMode,
    /// Quantized viewport width in points (`240..=4096`) when laid out in [`DocumentViewMode::WebLayout`].
    pub viewport_width_pt: Option<u32>,
    /// Effective paragraph line-breaking composer active when this document layout was computed.
    pub paragraph_composer: ParagraphComposerMode,
    /// Optional document background (`<w:background>` / `<v:background>`).
    pub page_background: Option<PageBackground>,
    /// True when a `SKIPIF` mail-merge field evaluated to true for the active preview record.
    pub mail_merge_skipped: bool,
    /// Lazy memoized paragraph-to-page and table-presence query index derived solely from `pages`.
    #[doc(hidden)]
    pub query_index: LayoutQueryIndex,
}

/// Lazy thread-safe query index built on first lookup from [`DocumentLayout::pages`].
#[derive(Clone, Default)]
pub struct LayoutQueryIndex {
    pub(super) built: Arc<OnceLock<LayoutQueryIndexData>>,
}

impl std::fmt::Debug for LayoutQueryIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LayoutQueryIndex")
            .field("initialized", &self.built.get().is_some())
            .finish()
    }
}

impl PartialEq for LayoutQueryIndex {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl DocumentLayout {
    /// Returns total page count.
    #[must_use]
    pub fn total_pages(&self) -> usize {
        self.pages.len()
    }

    pub(super) fn query_index_data(&self) -> &LayoutQueryIndexData {
        self.query_index
            .built
            .get_or_init(|| build_layout_query_index(&self.pages))
    }

    /// Returns the sorted unique page indices containing `para_id`.
    #[must_use]
    pub fn page_indices_for_paragraph(&self, para_id: NodeId) -> &[usize] {
        self.query_index_data()
            .para_pages
            .get(&para_id)
            .map_or(&[], Vec::as_slice)
    }

    /// Returns `true` if any page in this layout contains at least one table.
    #[must_use]
    pub fn has_tables(&self) -> bool {
        self.query_index_data().has_tables
    }

    /// Computes a deterministic 64-bit hash over the entire document layout.
    #[must_use]
    pub fn layout_hash(&self) -> u64 {
        let mut h = LayoutHasher::new();
        h.write_u64(self.pages.len() as u64);
        for page in self.pages.iter() {
            h.write_u64(page.content_hash());
        }
        h.write_u64(self.section_count as u64);
        h.write_bytes(&self.style_cache_token);
        h.write_u8(self.compat_mode_class as u8);
        h.write_u8(self.markup_mode as u8);
        h.write_u64(self.markup_filter.fingerprint());
        h.write_u8(self.view_mode as u8);
        match self.viewport_width_pt {
            Some(width_pt) => {
                h.write_u8(1);
                h.write_u32(width_pt);
            }
            None => h.write_u8(0),
        }
        if self.paragraph_composer != ParagraphComposerMode::Greedy {
            h.write_u8(self.paragraph_composer as u8);
        }
        h.write_u64(self.bookmarks.len() as u64);
        for (name, loc) in &self.bookmarks {
            h.write_str(name);
            h.write_str(loc.part_id.as_str());
            h.write_u64(loc.paragraph_id.0);
            h.write_u64(loc.page_index as u64);
            h.write_str(&loc.display_page_number);
            h.write_u64(loc.end_page_index as u64);
            h.write_str(&loc.end_display_page_number);
            h.write_str(&loc.text);
        }
        h.write_u64(self.toc_entries.len() as u64);
        for toc in self.toc_entries.iter() {
            h.write_u8(toc.level);
            h.write_str(toc.number_prefix.as_deref().unwrap_or(""));
            h.write_str(&toc.title);
            h.write_str(toc.bookmark.as_deref().unwrap_or(""));
            h.write_u64(toc.page_index as u64);
            h.write_str(&toc.page_number);
            h.write_u64(toc.target_paragraph_id.0);
            h.write_str(toc.tc_identifier.as_deref().unwrap_or(""));
        }
        h.write_u64(self.caption_entries.len() as u64);
        for cap in self.caption_entries.iter() {
            h.write_str(&cap.label);
            h.write_u32(cap.seq_value);
            h.write_str(&cap.text);
            h.write_str(cap.bookmark.as_deref().unwrap_or(""));
            h.write_u64(cap.page_index as u64);
            h.write_str(&cap.page_number);
            h.write_u64(cap.paragraph_id.0);
        }
        h.write_u64(self.index_entries.len() as u64);
        for idx in self.index_entries.iter() {
            h.write_str(&idx.text);
            h.write_str(&idx.main_entry);
            h.write_str(idx.sub_entry.as_deref().unwrap_or(""));
            h.write_str(idx.sub_sub_entry.as_deref().unwrap_or(""));
            h.write_str(idx.cross_ref_text.as_deref().unwrap_or(""));
            h.write_str(idx.range_bookmark.as_deref().unwrap_or(""));
            h.write_u8(u8::from(idx.bold_page));
            h.write_u8(u8::from(idx.italic_page));
            h.write_str(idx.entry_type.as_deref().unwrap_or(""));
            h.write_u64(idx.page_index as u64);
            h.write_str(&idx.page_number);
            h.write_u64(idx.paragraph_id.0);
        }
        h.write_u64(self.cited_tags.len() as u64);
        for tag in self.cited_tags.iter() {
            h.write_u64(tag.len() as u64);
            h.write_str(tag);
        }
        if let Some(bg) = &self.page_background {
            h.write_u8(0xE7);
            hash_page_background(&mut h, bg);
        }
        h.finish()
    }
}
