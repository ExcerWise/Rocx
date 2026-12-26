use std::sync::Arc;

use super::{
    DiscoveryMode, FontData, FontDataEntry, FontKey, FontRegistry, FontResolveQuery, FontWeight,
    MAX_REGISTERED_FACES,
};

#[test]
fn system_cache_at_capacity_never_returns_dangling_font_key() {
    let reg = FontRegistry::new(DiscoveryMode::BundledAndSystem);
    let sample = include_bytes!("../../assets/Selawik-Regular.ttf");
    let mut distinct = sample.to_vec();
    let head_checksum_offset = sfnt_head_checksum_offset(&distinct);
    distinct[head_checksum_offset..head_checksum_offset + 4]
        .copy_from_slice(&0xDEAD_BEEFu32.to_be_bytes());

    {
        let mut disc = reg
            .system_discovery
            .as_ref()
            .expect("system discovery")
            .lock()
            .unwrap();
        let blob = fontique::Blob::new(Arc::new(distinct));
        disc.collection.register_fonts(
            blob,
            Some(fontique::FontInfoOverride {
                family_name: Some("SyntheticSystemOnly"),
                ..Default::default()
            }),
        );
        let mut cache = reg
            .system_cache
            .as_ref()
            .expect("system cache")
            .write()
            .unwrap();
        for idx in 0..MAX_REGISTERED_FACES {
            cache.faces.insert(
                FontKey(idx as u64 + 1),
                FontDataEntry::new(FontData::Static(sample), 0),
            );
        }
    }

    // System state is full and SyntheticSystemOnly has a new FontKey not in font_data:
    // must return None rather than a dangling FontKey absent from font_bytes.
    assert!(
        reg.resolve(&FontResolveQuery {
            family: "SyntheticSystemOnly",
            weight: FontWeight::NORMAL,
            italic: false,
            fallback_chain: &[],
        })
        .is_none()
    );

    // With a fallback chain, it cleanly falls back to bundled Carlito whose FontKey resolves.
    let resolved = reg
        .resolve(&FontResolveQuery {
            family: "SyntheticSystemOnly",
            weight: FontWeight::NORMAL,
            italic: false,
            fallback_chain: &["Calibri"],
        })
        .expect("falls back to bundled twin");
    assert_eq!(resolved.family.as_ref(), "Carlito");
    assert!(reg.has_glyph(resolved.key, 'A'));
}

#[test]
fn system_cache_and_clone_sharing_preserve_cached_resolutions_and_negative_misses() {
    let reg = FontRegistry::new(DiscoveryMode::BundledAndSystem);
    let sample = include_bytes!("../../assets/Selawik-Regular.ttf").to_vec();
    {
        let mut disc = reg
            .system_discovery
            .as_ref()
            .expect("system discovery")
            .lock()
            .unwrap();
        disc.collection.register_fonts(
            fontique::Blob::new(Arc::new(sample)),
            Some(fontique::FontInfoOverride {
                family_name: Some("CachedSyntheticSystem"),
                ..Default::default()
            }),
        );
    }

    let warmed = reg.prewarm_families(&[
        "CachedSyntheticSystem".to_owned(),
        "CachedSyntheticSystem".to_owned(),
        "DefinitelyMissingFontFamilyXYZ".to_owned(),
    ]);
    assert_eq!(warmed, 1);

    let shared_clone = reg.clone_sharing_system_fonts();
    let face = shared_clone
        .resolve(&FontResolveQuery {
            family: "CachedSyntheticSystem",
            weight: FontWeight::NORMAL,
            italic: false,
            fallback_chain: &[],
        })
        .expect("shared clone sees prewarmed system font");
    assert_eq!(face.family.as_ref(), "CachedSyntheticSystem");

    let cache = shared_clone
        .system_cache
        .as_ref()
        .expect("system cache")
        .read()
        .unwrap();
    assert_eq!(
        cache.resolved.get(&(
            "definitelymissingfontfamilyxyz".to_owned(),
            FontWeight::NORMAL,
            false
        )),
        Some(&None)
    );
}

#[test]
fn background_system_registration_handles_bundled_only_and_priority_idempotency() {
    let bundled = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    assert!(bundled.background_registration_complete());
    assert!(
        bundled
            .spawn_background_system_registration(vec!["Arial".to_owned()])
            .is_none()
    );

    let reg = Arc::new(FontRegistry::new(DiscoveryMode::BundledAndSystem));
    let handle = reg
        .spawn_background_system_registration(vec!["Carlito".to_owned()])
        .expect("starts once in BundledAndSystem");
    assert!(
        reg.spawn_background_system_registration(Vec::new())
            .is_none(),
        "second call must be idempotent no-op"
    );
    handle
        .join()
        .expect("background registration thread joins cleanly");
    assert!(reg.background_registration_complete());
}

fn sfnt_head_checksum_offset(font_bytes: &[u8]) -> usize {
    let num_tables = u16::from_be_bytes([font_bytes[4], font_bytes[5]]) as usize;
    for idx in 0..num_tables {
        let record = 12 + idx * 16;
        if &font_bytes[record..record + 4] == b"head" {
            let table_offset = u32::from_be_bytes([
                font_bytes[record + 8],
                font_bytes[record + 9],
                font_bytes[record + 10],
                font_bytes[record + 11],
            ]) as usize;
            return table_offset + 8;
        }
    }
    panic!("Selawik-Regular.ttf must contain a head table");
}

#[test]
fn custom_metric_twin_alias_resolves_case_insensitively_and_enforces_limits() {
    use crate::FontError;
    use crate::limits::MAX_CUSTOM_METRIC_TWINS;
    use crate::metrics::WordLineMetricsOverride;

    let mut reg = FontRegistry::new(DiscoveryMode::BundledOnly);
    let custom_metrics = WordLineMetricsOverride {
        ascent_ratio: 1.0,
        descent_ratio: 0.25,
        line_gap_ratio: 0.0,
    };
    reg.register_metric_twin_alias("Custom Sans", "Carlito", Some(custom_metrics))
        .expect("register custom metric twin");

    let resolved = reg
        .resolve(&FontResolveQuery {
            family: "  custom sans ",
            weight: FontWeight::NORMAL,
            italic: false,
            fallback_chain: &[],
        })
        .expect("custom alias resolves");
    assert_eq!(resolved.family.as_ref(), "Carlito");
    assert_eq!(resolved.metric_scale_to_requested, Some(custom_metrics));

    // Built-in metric twins remain intact.
    let calibri = reg
        .resolve(&FontResolveQuery {
            family: "Calibri",
            weight: FontWeight::NORMAL,
            italic: false,
            fallback_chain: &[],
        })
        .expect("Calibri built-in twin resolves");
    assert_eq!(calibri.family.as_ref(), "Carlito");

    // Empty family names are rejected.
    assert!(matches!(
        reg.register_metric_twin_alias("   ", "Carlito", None),
        Err(FontError::InvalidFontData(_))
    ));
    assert!(matches!(
        reg.register_metric_twin_alias("ValidName", "", None),
        Err(FontError::InvalidFontData(_))
    ));

    // Capacity cap is enforced for distinct aliases; overwriting an existing alias still succeeds.
    for idx in 1..MAX_CUSTOM_METRIC_TWINS {
        reg.register_metric_twin_alias(&format!("AliasFamily{idx}"), "Carlito", None)
            .expect("within MAX_CUSTOM_METRIC_TWINS");
    }
    reg.register_metric_twin_alias("Custom Sans", "Caladea", None)
        .expect("updating existing alias within cap succeeds");
    assert!(matches!(
        reg.register_metric_twin_alias("OverflowAlias", "Carlito", None),
        Err(FontError::ResourceLimitExceeded(_))
    ));
}

#[test]
fn cached_harfrust_font_and_face_meta_cache_lock_free_for_bundled_and_system_entries() {
    let reg = FontRegistry::new(DiscoveryMode::BundledAndSystem);
    let resolved = reg
        .resolve(&FontResolveQuery {
            family: "Carlito",
            weight: FontWeight::NORMAL,
            italic: false,
            fallback_chain: &[],
        })
        .expect("resolve bundled Carlito");

    // Bundled entry initializes and returns the same cached Arc<harfrust::Font> and CachedFaceMeta.
    let hf1 = reg
        .cached_harfrust_font(resolved.key)
        .expect("bundled harfrust");
    let hf2 = reg
        .cached_harfrust_font(resolved.key)
        .expect("bundled harfrust cached");
    assert!(std::sync::Arc::ptr_eq(&hf1, &hf2));
    let meta = reg.face_meta(resolved.key).expect("bundled face meta");
    assert!(meta.upem > 0);

    // System-cache entry also uses per-entry OnceLock without needing a separate RwLock map.
    let (sample_bytes, sample_idx) = reg.font_bytes(resolved.key).expect("sample bytes");
    let sys_key = FontKey(0xCAFE_BABE_1234_5678);
    {
        let mut cache = reg
            .system_cache
            .as_ref()
            .expect("system cache")
            .write()
            .expect("write lock");
        cache
            .faces
            .insert(sys_key, FontDataEntry::new(sample_bytes, sample_idx));
    }
    let sys_hf1 = reg.cached_harfrust_font(sys_key).expect("system harfrust");
    let sys_hf2 = reg
        .cached_harfrust_font(sys_key)
        .expect("system harfrust cached");
    assert!(std::sync::Arc::ptr_eq(&sys_hf1, &sys_hf2));
    let sys_meta = reg.face_meta(sys_key).expect("system face meta");
    assert_eq!(sys_meta.upem, meta.upem);

    // Unknown key returns None cleanly.
    let missing = FontKey(0xDEAD_BEEF_0000_0001);
    assert!(reg.cached_harfrust_font(missing).is_none());
    assert!(reg.face_meta(missing).is_none());
}
