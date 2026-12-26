use super::{
    Arc, AtomicBool, BTreeMap, BTreeSet, BUNDLED_ASSETS, CachedFaceMeta, DiscoveryMode,
    DrawSettings, FaceRegistration, FontCapabilities, FontData, FontDataEntry, FontError, FontKey,
    FontRef, FontRegistry, FontResolveQuery, FontStyle, FontVariationCoord, FontWeight, GlyphId,
    KurboPen, LocationRef, MAX_CUSTOM_METRIC_TWINS, MAX_EMBEDDED_FONT_BYTES, MAX_FALLBACK_CHAIN,
    MAX_OUTLINE_SIZE_PT, MAX_REGISTERED_FACES, MetadataProvider, Mutex, Ordering, ResolvedFace,
    RwLock, Size, SystemDiscoveryState, SystemFontCache, WordLineMetricsOverride,
    collect_named_instances, collect_opentype_features, collect_variation_axes, deobfuscate_odttf,
    extract_sfnt_metadata, generic_bundled_alias, metric_twin_family, normalize_family,
    run_background_system_registration, select_best_face, word_line_metrics_override,
};

impl FontRegistry {
    /// Creates a new font registry using the requested [`DiscoveryMode`].
    ///
    /// Loads all 26 bundled Word metric-twin faces deterministically into `BTreeMap` indices.
    /// System fonts are discovered via `fontique` only when `mode == DiscoveryMode::BundledAndSystem`.
    #[must_use]
    pub fn new(mode: DiscoveryMode) -> Self {
        let (system_cache, system_discovery) = match mode {
            DiscoveryMode::BundledOnly => (None, None),
            DiscoveryMode::BundledAndSystem => (
                Some(Arc::new(RwLock::new(SystemFontCache::default()))),
                Some(Arc::new(Mutex::new(SystemDiscoveryState::new()))),
            ),
        };
        let mut registry = Self {
            mode,
            font_data: BTreeMap::new(),
            by_family: BTreeMap::new(),
            custom_metric_twins: BTreeMap::new(),
            registration_count: 0,
            system_cache,
            system_discovery,
            math_cache: Arc::new(RwLock::new(BTreeMap::new())),
            bg_registration_started: Arc::new(AtomicBool::new(false)),
            bg_registration_complete: Arc::new(AtomicBool::new(mode == DiscoveryMode::BundledOnly)),
        };

        for asset in BUNDLED_ASSETS {
            let key = FontKey::from_font_bytes(asset.bytes, 0);
            let family: Arc<str> = Arc::from(asset.family);
            let registration = FaceRegistration {
                key,
                family,
                weight: asset.weight,
                style: asset.style,
                bundled: true,
            };
            registry
                .insert_registration(registration, FontData::Static(asset.bytes), 0)
                .expect("bundled assets fit within MAX_REGISTERED_FACES");
        }

        registry
    }

    /// Returns the configured [`DiscoveryMode`].
    #[must_use]
    pub const fn mode(&self) -> DiscoveryMode {
        self.mode
    }

    /// Returns the number of registered and bundled family-face entries held directly in the registry.
    #[must_use]
    pub const fn face_count(&self) -> usize {
        self.registration_count
    }

    /// Creates a registry sharing this instance's cached/discovered system fonts and shaper cache
    /// so document-local embedded fonts can be overlaid without losing pre-registered system fonts.
    #[must_use]
    pub fn clone_sharing_system_fonts(&self) -> Self {
        Self {
            mode: self.mode,
            font_data: self.font_data.clone(),
            by_family: self.by_family.clone(),
            custom_metric_twins: self.custom_metric_twins.clone(),
            registration_count: self.registration_count,
            system_cache: self.system_cache.clone(),
            system_discovery: self.system_discovery.clone(),
            math_cache: Arc::clone(&self.math_cache),
            bg_registration_started: Arc::clone(&self.bg_registration_started),
            bg_registration_complete: Arc::clone(&self.bg_registration_complete),
        }
    }

    /// Returns `true` when background system font registration has completed (or in `BundledOnly`).
    #[must_use]
    pub fn background_registration_complete(&self) -> bool {
        self.bg_registration_complete.load(Ordering::Acquire)
    }

    /// Synchronously resolves and caches `families` against system fonts in priority order.
    ///
    /// No-op returning `0` under [`DiscoveryMode::BundledOnly`].
    pub fn prewarm_families(&self, families: &[String]) -> usize {
        if self.mode != DiscoveryMode::BundledAndSystem {
            return 0;
        }
        let mut seen = BTreeSet::new();
        let mut count = 0usize;
        for raw in families {
            let norm = normalize_family(raw);
            if norm.is_empty() || !seen.insert(norm) {
                continue;
            }
            if self.prewarm_family_variants(raw.trim()) {
                count += 1;
            }
        }
        count
    }

    /// Starts low-priority background system font registration once per shared [`FontRegistry`].
    ///
    /// Registers `priority_families` first, then iterates remaining system font families in the
    /// background, yielding between families so active UI and layout threads stay responsive.
    /// Returns `None` under [`DiscoveryMode::BundledOnly`] or if already started.
    pub fn spawn_background_system_registration(
        self: &Arc<Self>,
        priority_families: Vec<String>,
    ) -> Option<std::thread::JoinHandle<()>> {
        if self.mode != DiscoveryMode::BundledAndSystem {
            return None;
        }
        if self
            .bg_registration_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return None;
        }
        let weak = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("rocx-font-reg".to_owned())
            .spawn(move || {
                run_background_system_registration(weak, priority_families);
            })
            .ok()
    }

    pub(super) fn prewarm_family_variants(&self, family: &str) -> bool {
        let mut resolved_any = false;
        for (weight, italic) in [
            (FontWeight::NORMAL, false),
            (FontWeight::BOLD, false),
            (FontWeight::NORMAL, true),
            (FontWeight::BOLD, true),
        ] {
            if self.resolve_system_family(family, weight, italic).is_some() {
                resolved_any = true;
            }
        }
        resolved_any
    }

    pub(super) fn system_faces_at_capacity(&self) -> bool {
        self.system_cache
            .as_ref()
            .and_then(|cache| {
                cache
                    .read()
                    .ok()
                    .map(|g| g.faces.len() >= MAX_REGISTERED_FACES)
            })
            .unwrap_or(true)
    }

    /// Resolves a font request against embedded, registered, optional system, and bundled
    /// metric-twin faces, bounded by [`MAX_FALLBACK_CHAIN`].
    #[must_use]
    pub fn resolve(&self, query: &FontResolveQuery<'_>) -> Option<ResolvedFace> {
        if let Some(face) = self.resolve_single_family(query.family, query.weight, query.italic) {
            return Some(face);
        }

        for fallback in query.fallback_chain.iter().take(MAX_FALLBACK_CHAIN) {
            if let Some(face) = self.resolve_single_family(fallback, query.weight, query.italic) {
                return Some(face);
            }
        }

        None
    }

    /// Registers a custom metric-twin family alias mapping `requested_family` to `target_family`.
    ///
    /// Aliases are consulted after explicit/system/direct-bundled matches and before built-in
    /// metric-twin substitutions.
    pub fn register_metric_twin_alias(
        &mut self,
        requested_family: &str,
        target_family: &str,
        metrics: Option<WordLineMetricsOverride>,
    ) -> Result<(), FontError> {
        let req_norm = normalize_family(requested_family);
        let target_trimmed = target_family.trim();
        if req_norm.is_empty() || target_trimmed.is_empty() {
            return Err(FontError::InvalidFontData(
                "metric-twin alias requires non-empty requested and target family names".to_owned(),
            ));
        }
        if !self.custom_metric_twins.contains_key(&req_norm)
            && self.custom_metric_twins.len() >= MAX_CUSTOM_METRIC_TWINS
        {
            return Err(FontError::ResourceLimitExceeded(format!(
                "custom metric-twin count exceeds MAX_CUSTOM_METRIC_TWINS ({MAX_CUSTOM_METRIC_TWINS})"
            )));
        }
        self.custom_metric_twins
            .insert(req_norm.clone(), (target_trimmed.to_owned(), metrics));
        if let Some(cache) = &self.system_cache
            && let Ok(mut guard) = cache.write()
        {
            guard.resolved.retain(|(fam, _, _), _| fam != &req_norm);
        }
        Ok(())
    }

    /// Validates and registers raw SFNT font bytes into the registry.
    pub fn register_font_bytes(
        &mut self,
        family_override: Option<&str>,
        bytes: Vec<u8>,
        face_index: u32,
    ) -> Result<FontKey, FontError> {
        if bytes.len() > MAX_EMBEDDED_FONT_BYTES {
            return Err(FontError::ResourceLimitExceeded(format!(
                "font buffer ({} bytes) exceeds MAX_EMBEDDED_FONT_BYTES ({MAX_EMBEDDED_FONT_BYTES})",
                bytes.len()
            )));
        }

        let key = FontKey::from_font_bytes(&bytes, face_index);
        let font_ref = FontRef::from_index(&bytes, face_index).map_err(|err| {
            FontError::InvalidFontData(format!("invalid SFNT font at index {face_index}: {err}"))
        })?;
        let (family, weight, style) = extract_sfnt_metadata(&font_ref, family_override)?;

        let registration = FaceRegistration {
            key,
            family,
            weight,
            style,
            bundled: false,
        };
        let font_bytes = FontData::Owned(Arc::from(bytes));
        self.insert_registration(registration, font_bytes, face_index)?;
        Ok(key)
    }

    /// De-obfuscates an ECMA-376 `.odttf` payload and registers it into the registry.
    pub fn register_embedded_odttf(
        &mut self,
        family_override: Option<&str>,
        guid: &str,
        obfuscated: &[u8],
        face_index: u32,
    ) -> Result<FontKey, FontError> {
        let restored = deobfuscate_odttf(guid, obfuscated)?;
        self.register_font_bytes(family_override, restored, face_index)
    }

    /// Extracts an unpositioned glyph outline in page-oriented Y-down point coordinates.
    #[must_use]
    pub fn glyph_outline(
        &self,
        key: FontKey,
        glyph_id: u32,
        size_pt: f32,
    ) -> Option<kurbo::BezPath> {
        self.glyph_outline_with_variations(key, glyph_id, size_pt, &[])
    }

    /// Extracts an unpositioned glyph outline instantiated at `variations` in page-oriented
    /// Y-down point coordinates.
    #[must_use]
    pub fn glyph_outline_with_variations(
        &self,
        key: FontKey,
        glyph_id: u32,
        size_pt: f32,
        variations: &[FontVariationCoord],
    ) -> Option<kurbo::BezPath> {
        if !size_pt.is_finite() || size_pt <= 0.0 || size_pt > MAX_OUTLINE_SIZE_PT {
            return None;
        }
        let (bytes, face_index) = self.font_bytes(key)?;
        let font_ref = FontRef::from_index(bytes.as_slice(), face_index).ok()?;
        let gid = GlyphId::new(glyph_id);
        let glyph = font_ref.outline_glyphs().get(gid)?;
        let mut pen = KurboPen::default();
        if variations.is_empty() {
            let settings = DrawSettings::unhinted(Size::new(size_pt), LocationRef::default());
            glyph.draw(settings, &mut pen).ok()?;
        } else {
            let loc = font_ref.axes().location(
                variations
                    .iter()
                    .filter(|coord| coord.value.is_finite())
                    .map(|coord| (skrifa::Tag::new(&coord.tag), coord.value)),
            );
            let settings =
                DrawSettings::unhinted(Size::new(size_pt), LocationRef::new(loc.coords()));
            glyph.draw(settings, &mut pen).ok()?;
        }
        Some(pen.path)
    }

    /// Inspects supported user-facing OpenType GSUB/GPOS features, variable-font axes, and
    /// named instances for `family`.
    #[must_use]
    pub fn inspect_font_capabilities(&self, family: &str) -> FontCapabilities {
        let trimmed = family.trim();
        let Some(resolved) = self.resolve(&FontResolveQuery {
            family: trimmed,
            weight: FontWeight::NORMAL,
            italic: false,
            fallback_chain: &[],
        }) else {
            return FontCapabilities {
                family: trimmed.to_owned(),
                ..FontCapabilities::default()
            };
        };
        let Some((bytes, face_index)) = self.font_bytes(resolved.key) else {
            return FontCapabilities {
                family: resolved.family.to_string(),
                ..FontCapabilities::default()
            };
        };
        let Ok(font_ref) = FontRef::from_index(bytes.as_slice(), face_index) else {
            return FontCapabilities {
                family: resolved.family.to_string(),
                ..FontCapabilities::default()
            };
        };

        let open_type_features = collect_opentype_features(&font_ref);
        let variation_axes = collect_variation_axes(&font_ref);
        let named_instances = collect_named_instances(&font_ref, &variation_axes);

        FontCapabilities {
            family: resolved.family.to_string(),
            open_type_features,
            variation_axes,
            named_instances,
        }
    }

    /// Returns `true` when the identified font face maps `ch` to a non-`.notdef` glyph.
    #[must_use]
    pub fn has_glyph(&self, key: FontKey, ch: char) -> bool {
        let Some((bytes, face_index)) = self.font_bytes(key) else {
            return false;
        };
        let Ok(font_ref) = FontRef::from_index(bytes.as_slice(), face_index) else {
            return false;
        };
        font_ref
            .charmap()
            .map(ch)
            .is_some_and(|gid| gid != GlyphId::NOTDEF)
    }

    pub(super) fn insert_registration(
        &mut self,
        registration: FaceRegistration,
        bytes: FontData,
        face_index: u32,
    ) -> Result<(), FontError> {
        let norm = normalize_family(&registration.family);
        if norm.is_empty() {
            return Err(FontError::InvalidFontData(
                "font registration has empty normalized family name".to_owned(),
            ));
        }

        let is_existing = self.by_family.get(&norm).is_some_and(|entries| {
            entries
                .iter()
                .any(|item| item.key == registration.key && item.bundled == registration.bundled)
        });
        if !is_existing && self.registration_count >= MAX_REGISTERED_FACES {
            return Err(FontError::ResourceLimitExceeded(format!(
                "registered face count reached MAX_REGISTERED_FACES ({MAX_REGISTERED_FACES})"
            )));
        }

        self.font_data
            .entry(registration.key)
            .or_insert_with(|| FontDataEntry::new(bytes, face_index));

        let entries = self.by_family.entry(norm).or_default();
        if let Some(existing) = entries
            .iter_mut()
            .find(|item| item.key == registration.key && item.bundled == registration.bundled)
        {
            *existing = registration;
        } else {
            entries.push(registration);
            entries.sort_by_key(|item| (item.bundled, item.style, item.weight, item.key));
            self.registration_count += 1;
        }
        Ok(())
    }

    /// Returns the shared SFNT bytes and `face_index` for `key`, or `None` for an unknown key.
    ///
    /// The returned [`FontData`] is a cheap clone (static pointer or `Arc` bump), never a copy.
    #[must_use]
    pub fn face_data(&self, key: FontKey) -> Option<(FontData, u32)> {
        self.font_bytes(key)
    }

    pub(crate) fn font_bytes(&self, key: FontKey) -> Option<(FontData, u32)> {
        if let Some(entry) = self.font_data.get(&key) {
            return Some((entry.bytes.clone(), entry.face_index));
        }
        let cache = self.system_cache.as_ref()?;
        let guard = cache.read().ok()?;
        guard
            .faces
            .get(&key)
            .map(|entry| (entry.bytes.clone(), entry.face_index))
    }

    pub(crate) fn face_meta(&self, key: FontKey) -> Option<CachedFaceMeta> {
        if let Some(entry) = self.font_data.get(&key) {
            return *entry
                .face_meta
                .get_or_init(|| extract_cached_face_meta(&entry.bytes, entry.face_index));
        }
        let cache = self.system_cache.as_ref()?;
        let (bytes, face_index, cell) = {
            let guard = cache.read().ok()?;
            let entry = guard.faces.get(&key)?;
            (
                entry.bytes.clone(),
                entry.face_index,
                Arc::clone(&entry.face_meta),
            )
        };
        *cell.get_or_init(|| extract_cached_face_meta(&bytes, face_index))
    }

    pub(crate) fn cached_harfrust_font(&self, key: FontKey) -> Option<Arc<harfrust::Font>> {
        if let Some(entry) = self.font_data.get(&key) {
            return entry
                .harfrust
                .get_or_init(|| {
                    crate::shaper::make_harfrust_font(&entry.bytes, entry.face_index, &[])
                        .ok()
                        .map(Arc::new)
                })
                .clone();
        }
        let cache = self.system_cache.as_ref()?;
        let (bytes, face_index, cell) = {
            let guard = cache.read().ok()?;
            let entry = guard.faces.get(&key)?;
            (
                entry.bytes.clone(),
                entry.face_index,
                Arc::clone(&entry.harfrust),
            )
        };
        cell.get_or_init(|| {
            crate::shaper::make_harfrust_font(&bytes, face_index, &[])
                .ok()
                .map(Arc::new)
        })
        .clone()
    }

    pub(crate) fn registered_custom_families(&self) -> Vec<Arc<str>> {
        let mut families = Vec::new();
        for entries in self.by_family.values() {
            if let Some(entry) = entries.iter().find(|item| !item.bundled) {
                families.push(entry.family.clone());
            }
        }
        families
    }

    pub(super) fn resolve_single_family(
        &self,
        family: &str,
        weight: FontWeight,
        italic: bool,
    ) -> Option<ResolvedFace> {
        let trimmed = family.trim();
        if trimmed.is_empty() {
            return None;
        }
        let norm = normalize_family(trimmed);

        // 1. Embedded / explicitly registered faces always outrank OS and bundled substitutes.
        if let Some(resolved) = self.resolve_local_norm(&norm, weight, italic, false, None) {
            return Some(resolved);
        }

        // 2. Host system fonts when `BundledAndSystem` is active.
        if let Some(resolved) = self.resolve_system_family(trimmed, weight, italic) {
            return Some(resolved);
        }

        // 3. Direct bundled faces (e.g., querying "Carlito" or "Selawik" directly).
        if let Some(resolved) = self.resolve_local_norm(&norm, weight, italic, true, None) {
            return Some(resolved);
        }

        // 4. Custom metric-twin aliases registered via extension hooks.
        if let Some((target_family, registered_metrics)) = self.custom_metric_twins.get(&norm) {
            let override_metrics =
                (*registered_metrics).or_else(|| word_line_metrics_override(trimmed, weight.0));
            let target_norm = normalize_family(target_family);
            if let Some(resolved) = self
                .resolve_local_norm(&target_norm, weight, italic, false, override_metrics)
                .or_else(|| {
                    self.resolve_local_norm(&target_norm, weight, italic, true, override_metrics)
                })
            {
                return Some(resolved);
            }
        }

        // 5. Word metric-twin substitutes (e.g., "Calibri" -> "Carlito", "Segoe UI" -> "Selawik").
        if let Some(twin) = metric_twin_family(trimmed) {
            let override_metrics = word_line_metrics_override(trimmed, weight.0);
            if let Some(resolved) =
                self.resolve_local_family(twin, weight, italic, true, override_metrics)
            {
                return Some(resolved);
            }
        }

        // 6. Generic fallback aliases (`sans-serif`, `serif`, `monospace`).
        if let Some(generic) = generic_bundled_alias(trimmed) {
            return self.resolve_local_family(generic, weight, italic, true, None);
        }

        None
    }

    pub(super) fn resolve_local_family(
        &self,
        family: &str,
        weight: FontWeight,
        italic: bool,
        bundled_only: bool,
        metric_override: Option<WordLineMetricsOverride>,
    ) -> Option<ResolvedFace> {
        let norm = normalize_family(family);
        self.resolve_local_norm(&norm, weight, italic, bundled_only, metric_override)
    }

    fn resolve_local_norm(
        &self,
        norm: &str,
        weight: FontWeight,
        italic: bool,
        bundled_only: bool,
        metric_override: Option<WordLineMetricsOverride>,
    ) -> Option<ResolvedFace> {
        let candidates = self.by_family.get(norm)?;
        let filtered: Vec<&FaceRegistration> = candidates
            .iter()
            .filter(|entry| entry.bundled == bundled_only)
            .collect();
        let (chosen, faux_bold, faux_italic) = select_best_face(&filtered, weight, italic)?;
        if !self.font_data.contains_key(&chosen.key) {
            return None;
        }
        Some(ResolvedFace {
            key: chosen.key,
            family: chosen.family.clone(),
            faux_bold,
            faux_italic,
            metric_scale_to_requested: metric_override,
        })
    }

    pub(super) fn resolve_system_family(
        &self,
        family: &str,
        weight: FontWeight,
        italic: bool,
    ) -> Option<ResolvedFace> {
        let cache = self.system_cache.as_ref()?;
        let cache_key = (normalize_family(family), weight, italic);
        if let Ok(guard) = cache.read()
            && let Some(cached) = guard.resolved.get(&cache_key)
        {
            return cached.clone();
        }

        let loaded = self.load_system_face_uncached(family, weight, italic);
        match loaded {
            Some((face, owned_entry)) => {
                let mut guard = cache.write().ok()?;
                let available = if guard.faces.contains_key(&face.key)
                    || self.font_data.contains_key(&face.key)
                {
                    true
                } else if guard.faces.len() >= MAX_REGISTERED_FACES {
                    false
                } else {
                    guard.faces.insert(face.key, owned_entry);
                    true
                };
                let final_face = available.then_some(face);
                guard.resolved.insert(cache_key, final_face.clone());
                final_face
            }
            None => {
                if let Ok(mut guard) = cache.write() {
                    guard.resolved.insert(cache_key, None);
                }
                None
            }
        }
    }

    pub(super) fn load_system_face_uncached(
        &self,
        family: &str,
        weight: FontWeight,
        italic: bool,
    ) -> Option<(ResolvedFace, FontDataEntry)> {
        let discovery = self.system_discovery.as_ref()?;
        let mut guard = discovery.lock().ok()?;
        let SystemDiscoveryState {
            collection,
            source_cache,
        } = &mut *guard;
        let info = collection.family_by_name(family)?;
        let target_style = if italic {
            fontique::FontStyle::Italic
        } else {
            fontique::FontStyle::Normal
        };
        let target_weight = fontique::FontWeight::new(f32::from(weight.0));
        let font = info.match_font(
            fontique::FontWidth::NORMAL,
            target_style,
            target_weight,
            true,
        )?;
        let blob = font.load(Some(source_cache))?;
        let raw_bytes: &[u8] = blob.as_ref();
        if raw_bytes.len() > MAX_EMBEDDED_FONT_BYTES {
            return None;
        }
        let face_index = font.index();
        FontRef::from_index(raw_bytes, face_index).ok()?;
        let key = FontKey::from_font_bytes(raw_bytes, face_index);

        let matched_weight = font.weight().value().clamp(1.0, 1000.0).round() as u16;
        let matched_style = match font.style() {
            fontique::FontStyle::Normal => FontStyle::Normal,
            fontique::FontStyle::Italic => FontStyle::Italic,
            fontique::FontStyle::Oblique(_) => FontStyle::Oblique,
        };
        let faux_italic = italic && matched_style == FontStyle::Normal;
        let faux_bold = weight.0 >= 600 && matched_weight.saturating_add(200) <= weight.0;
        let resolved_family: Arc<str> = Arc::from(info.name());
        let face = ResolvedFace {
            key,
            family: resolved_family,
            faux_bold,
            faux_italic,
            metric_scale_to_requested: None,
        };
        let entry = FontDataEntry::new(FontData::Owned(Arc::from(raw_bytes)), face_index);
        Some((face, entry))
    }
}

fn extract_cached_face_meta(bytes: &FontData, face_index: u32) -> Option<CachedFaceMeta> {
    use skrifa::raw::TableProvider as _;

    let font_ref = FontRef::from_index(bytes.as_slice(), face_index).ok()?;
    let upem = font_ref.head().ok().map_or(0, |h| h.units_per_em());
    if upem == 0 {
        return None;
    }
    let is_symbol_charmap = font_ref.charmap().is_symbol();
    let supports_smcp = font_ref
        .gsub()
        .ok()
        .and_then(|gsub| gsub.feature_list().ok())
        .is_some_and(|list| {
            list.feature_records()
                .iter()
                .any(|rec| rec.feature_tag() == skrifa::Tag::new(b"smcp"))
        });
    let hhea_metrics = font_ref.hhea().ok().and_then(|hhea| {
        let asc = f64::from(hhea.ascender().to_i16());
        let desc = f64::from(hhea.descender().to_i16());
        let gap = f64::from(hhea.line_gap().to_i16());
        (asc != 0.0 || desc != 0.0).then_some((asc.max(0.0), (-desc).max(0.0), gap.max(0.0)))
    });
    let win_metrics = font_ref.os2().ok().map(|os2| {
        let win_asc = f64::from(os2.us_win_ascent());
        let win_desc = f64::from(os2.us_win_descent());
        let use_typo_metrics = (os2.fs_selection().bits() & 0x0080) != 0;
        (win_asc, win_desc, use_typo_metrics)
    });
    Some(CachedFaceMeta {
        upem,
        is_symbol_charmap,
        supports_smcp,
        hhea_metrics,
        win_metrics,
    })
}
