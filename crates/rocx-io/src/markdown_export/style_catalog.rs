use super::{
    BTreeMap, BTreeSet, MAX_STYLE_CHAIN_DEPTH, OoxmlElement, OoxmlPackage, RunFlags,
    StyleDefinition, TableColAlign, apply_ooxml_props_to_run, apply_rpr_element_to_run,
    find_wml_val, has_visible_bottom_border, is_code_block_style_name, is_inline_code_style_name,
    is_quote_style_name, list_styles, resolve_heading_level, resolve_paragraph_num_pr,
};

#[derive(Debug, Clone, Default)]
pub(super) struct ParagraphStyleMeta {
    pub(super) heading_level: Option<u8>,
    pub(super) is_quote: bool,
    pub(super) is_code_block: bool,
    pub(super) num_pr: Option<(String, u8)>,
    pub(super) alignment: TableColAlign,
    pub(super) has_bottom_rule: bool,
    pub(super) base_run: RunFlags,
}

pub(super) struct StyleCatalog {
    pub(super) by_id: BTreeMap<String, StyleDefinition>,
    pub(super) default_para_id: Option<String>,
}

impl StyleCatalog {
    pub(super) fn from_package(pkg: &OoxmlPackage) -> Self {
        let mut by_id = BTreeMap::new();
        let mut default_para_id = None;
        for def in list_styles(pkg) {
            if def.is_default
                && def.kind == rocx_store::StyleKind::Paragraph
                && default_para_id.is_none()
            {
                default_para_id = Some(def.style_id.clone());
            }
            by_id.insert(def.style_id.clone(), def);
        }
        Self {
            by_id,
            default_para_id,
        }
    }

    pub(super) fn resolve_chain(&self, start_id: &str) -> Vec<&StyleDefinition> {
        let mut chain = Vec::new();
        let mut seen = BTreeSet::new();
        let mut cur = Some(start_id.to_owned());
        while let Some(id) = cur {
            if chain.len() >= MAX_STYLE_CHAIN_DEPTH || !seen.insert(id.clone()) {
                break;
            }
            let Some(def) = self.by_id.get(&id) else {
                break;
            };
            cur = def.based_on.clone();
            chain.push(def);
        }
        chain
    }

    pub(super) fn resolve_paragraph_meta(&self, p_pr: Option<&OoxmlElement>) -> ParagraphStyleMeta {
        let style_id = p_pr
            .and_then(|p| find_wml_val(p, "pStyle"))
            .map(str::to_owned)
            .or_else(|| self.default_para_id.clone());
        let chain = style_id
            .as_deref()
            .map(|id| self.resolve_chain(id))
            .unwrap_or_default();

        let heading_level = resolve_heading_level(p_pr, &chain);
        let is_quote = chain.iter().any(|s| is_quote_style_name(s));
        let is_code_block = chain.iter().any(|s| is_code_block_style_name(s));
        let num_pr = resolve_paragraph_num_pr(p_pr, &chain);
        let alignment = p_pr
            .and_then(|p| find_wml_val(p, "jc"))
            .map_or(TableColAlign::Unspecified, TableColAlign::from_wml);
        let has_bottom_rule = p_pr.is_some_and(has_visible_bottom_border);

        let mut base_run = RunFlags::default();
        for def in chain.iter().rev() {
            apply_ooxml_props_to_run(&def.r_pr, &mut base_run);
        }
        if heading_level.is_some() {
            base_run.bold = false;
        }
        if is_quote {
            base_run.italic = false;
        }

        ParagraphStyleMeta {
            heading_level,
            is_quote,
            is_code_block,
            num_pr,
            alignment,
            has_bottom_rule,
            base_run,
        }
    }

    pub(super) fn resolve_run_flags(
        &self,
        base: &RunFlags,
        r_pr: Option<&OoxmlElement>,
    ) -> RunFlags {
        let mut flags = *base;
        let Some(pr) = r_pr else {
            return flags;
        };
        if let Some(r_style_id) = find_wml_val(pr, "rStyle") {
            let chain = self.resolve_chain(r_style_id);
            let is_code_style = chain.iter().any(|s| is_inline_code_style_name(s));
            for def in chain.iter().rev() {
                apply_ooxml_props_to_run(&def.r_pr, &mut flags);
            }
            if is_code_style {
                flags.code = true;
            }
        }
        apply_rpr_element_to_run(pr, &mut flags);
        flags
    }
}
