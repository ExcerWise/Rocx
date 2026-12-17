use super::*;

// ---------------------------------------------------------------------------
// Numbering Catalog & List Counters
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ListFormat {
    Bullet,
    Ordered,
    None,
}

impl ListFormat {
    pub(super) fn from_num_fmt(raw: &str) -> Self {
        match raw.trim() {
            "bullet" => Self::Bullet,
            "none" => Self::None,
            _ => Self::Ordered,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct NumLevelDef {
    pub(super) start: u32,
    pub(super) format: ListFormat,
}

impl Default for NumLevelDef {
    fn default() -> Self {
        Self {
            start: 1,
            format: ListFormat::Bullet,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct NumLevelOverride {
    pub(super) start_override: Option<u32>,
    pub(super) level: Option<NumLevelDef>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct NumInstanceDef {
    pub(super) abstract_num_id: String,
    pub(super) overrides: BTreeMap<u8, NumLevelOverride>,
}

pub(super) struct NumberingCatalog {
    pub(super) abstract_nums: BTreeMap<String, BTreeMap<u8, NumLevelDef>>,
    pub(super) nums: BTreeMap<String, NumInstanceDef>,
}

impl NumberingCatalog {
    pub(super) fn from_package(pkg: &OoxmlPackage) -> Self {
        let mut catalog = Self {
            abstract_nums: BTreeMap::new(),
            nums: BTreeMap::new(),
        };
        let Some(part) =
            find_related_or_fallback_part(pkg, REL_TYPE_NUMBERING, "word/numbering.xml")
        else {
            return catalog;
        };

        for child in &part.root.children {
            let Some(el) = child.as_element() else {
                continue;
            };
            if el.is_wml("abstractNum") {
                catalog.parse_abstract_num(el);
            } else if el.is_wml("num") {
                catalog.parse_num(el);
            }
        }
        catalog
    }

    pub(super) fn parse_abstract_num(&mut self, el: &OoxmlElement) {
        let Some(abs_id) = el.wml_attr("abstractNumId").map(str::trim) else {
            return;
        };
        let mut levels = BTreeMap::new();
        for child in &el.children {
            if let Some(lvl_el) = child.as_element()
                && lvl_el.is_wml("lvl")
                && let Some((ilvl, def)) = parse_lvl_def(lvl_el)
            {
                levels.insert(ilvl, def);
            }
        }
        self.abstract_nums.insert(abs_id.to_owned(), levels);
    }

    pub(super) fn parse_num(&mut self, el: &OoxmlElement) {
        let Some(num_id) = el.wml_attr("numId").map(str::trim) else {
            return;
        };
        let Some(abs_id) = find_wml_val(el, "abstractNumId").map(str::trim) else {
            return;
        };
        let mut overrides = BTreeMap::new();
        for child in &el.children {
            let Some(ov_el) = child.as_element() else {
                continue;
            };
            if !ov_el.is_wml("lvlOverride") {
                continue;
            }
            let Some(ilvl) = ov_el
                .wml_attr("ilvl")
                .and_then(|v| v.trim().parse::<u8>().ok())
                .filter(|&v| v <= MAX_LIST_LEVEL)
            else {
                continue;
            };
            let start_override =
                find_wml_val(ov_el, "startOverride").and_then(|v| v.trim().parse::<u32>().ok());
            let level = find_wml_child(ov_el, "lvl")
                .and_then(|lvl_el| parse_lvl_def(lvl_el).map(|(_, d)| d));
            overrides.insert(
                ilvl,
                NumLevelOverride {
                    start_override,
                    level,
                },
            );
        }
        self.nums.insert(
            num_id.to_owned(),
            NumInstanceDef {
                abstract_num_id: abs_id.to_owned(),
                overrides,
            },
        );
    }

    pub(super) fn resolve_level(&self, num_id: &str, ilvl: u8) -> NumLevelDef {
        let Some(num) = self.nums.get(num_id) else {
            return NumLevelDef::default();
        };
        let base = self
            .abstract_nums
            .get(&num.abstract_num_id)
            .and_then(|lvls| lvls.get(&ilvl))
            .copied()
            .unwrap_or_default();
        let Some(ov) = num.overrides.get(&ilvl) else {
            return base;
        };
        let mut merged = ov.level.unwrap_or(base);
        if let Some(start) = ov.start_override {
            merged.start = start;
        }
        merged
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ListMarker {
    Bullet,
    Ordered(u32),
}

#[derive(Default)]
pub(super) struct ListCounters {
    pub(super) counters: BTreeMap<String, [u32; 9]>,
    pub(super) initialized: BTreeMap<String, [bool; 9]>,
    pub(super) indent_widths: BTreeMap<String, [usize; 9]>,
}

impl ListCounters {
    pub(super) fn advance(
        &mut self,
        catalog: &NumberingCatalog,
        num_id: &str,
        ilvl: u8,
    ) -> (ListMarker, usize) {
        let lvl = catalog.resolve_level(num_id, ilvl);
        let idx = usize::from(ilvl.min(MAX_LIST_LEVEL));

        let counts = self.counters.entry(num_id.to_owned()).or_insert([0; 9]);
        let init = self
            .initialized
            .entry(num_id.to_owned())
            .or_insert([false; 9]);
        let widths = self
            .indent_widths
            .entry(num_id.to_owned())
            .or_insert([2; 9]);

        let next_val = if !init[idx] {
            init[idx] = true;
            lvl.start
        } else {
            counts[idx].saturating_add(1)
        };
        counts[idx] = next_val;

        for deeper in (idx + 1)..9 {
            init[deeper] = false;
            counts[deeper] = 0;
        }

        let marker = match lvl.format {
            ListFormat::Bullet | ListFormat::None => {
                widths[idx] = 2;
                ListMarker::Bullet
            }
            ListFormat::Ordered => {
                let marker_len = next_val.to_string().len() + 2;
                widths[idx] = marker_len;
                ListMarker::Ordered(next_val)
            }
        };

        let indent = widths[..idx].iter().sum();
        (marker, indent)
    }
}
