use super::*;

#[derive(Debug, Clone, Default)]
pub struct ManageSourcesDialogState {
    pub sources: Vec<BibSource>,
    pub selected_style: CitationStyle,
    pub search_query: String,
    pub selected_tag: Option<String>,
    pub source_type: BibSourceType,
    pub tag: String,
    pub title: String,
    pub author_first: String,
    pub author_middle: String,
    pub author_last: String,
    pub corporate_author: String,
    pub trailing_authors: Vec<BibAuthor>,
    pub year: String,
    pub publisher: String,
    pub city: String,
    pub journal_name: String,
    pub volume: String,
    pub issue: String,
    pub pages: String,
    pub url: String,
    pub doi: String,
    pub access_date: String,
    pub read_only: bool,
    pub validation_error: Option<String>,
}

impl ManageSourcesDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let mut st = Self::default();
        st.refresh_from_session(session, None);
        st
    }

    pub fn refresh_from_session(&mut self, session: &EditorSession, prefer_tag: Option<&str>) {
        let bib = read_bibliography_from_package(session.package());
        self.selected_style = bib.selected_style;
        self.sources = bib.sources.into_values().collect();
        self.read_only = is_bib_lifecycle_protected(session.package());
        self.validation_error = None;

        let target = prefer_tag
            .and_then(|t| self.sources.iter().find(|s| s.tag == t).cloned())
            .or_else(|| {
                self.selected_tag
                    .as_deref()
                    .and_then(|t| self.sources.iter().find(|s| s.tag == t).cloned())
            })
            .or_else(|| self.sources.first().cloned());

        if let Some(src) = target {
            self.load_from_source(&src);
        } else {
            self.clear_form_for_new();
        }
    }

    pub fn load_from_source(&mut self, src: &BibSource) {
        self.selected_tag = Some(src.tag.clone());
        self.source_type = src.source_type;
        self.tag = src.tag.clone();
        self.title = src.title.clone();
        if let Some(first) = src.authors.first() {
            self.author_first = first.first.clone();
            self.author_middle = first.middle.clone();
            self.author_last = first.last.clone();
            self.corporate_author = first.corporate.clone().unwrap_or_default();
            self.trailing_authors = src.authors[1..].to_vec();
        } else {
            self.author_first.clear();
            self.author_middle.clear();
            self.author_last.clear();
            self.corporate_author.clear();
            self.trailing_authors.clear();
        }
        self.year = src.year.clone();
        self.publisher = src.publisher.clone();
        self.city = src.city.clone();
        self.journal_name = src.journal_name.clone();
        self.volume = src.volume.clone();
        self.issue = src.issue.clone();
        self.pages = src.pages.clone();
        self.url = src.url.clone();
        self.doi = src.doi.clone();
        self.access_date = src.access_date.clone();
        self.validation_error = None;
    }

    pub fn clear_form_for_new(&mut self) {
        self.selected_tag = None;
        self.source_type = BibSourceType::Book;
        self.tag.clear();
        self.title.clear();
        self.author_first.clear();
        self.author_middle.clear();
        self.author_last.clear();
        self.corporate_author.clear();
        self.trailing_authors.clear();
        self.year.clear();
        self.publisher.clear();
        self.city.clear();
        self.journal_name.clear();
        self.volume.clear();
        self.issue.clear();
        self.pages.clear();
        self.url.clear();
        self.doi.clear();
        self.access_date.clear();
        self.validation_error = None;
    }

    #[must_use]
    pub fn filtered_sources(&self) -> Vec<&BibSource> {
        let q = self.search_query.trim().to_lowercase();
        self.sources
            .iter()
            .filter(|src| source_matches_query(src, &q))
            .collect()
    }

    pub(super) fn assemble_source(&self, fallback_tag: Option<&str>) -> BibSource {
        let first = self.author_first.trim().to_owned();
        let middle = self.author_middle.trim().to_owned();
        let last = self.author_last.trim().to_owned();
        let corp = self.corporate_author.trim();
        let corporate = (!corp.is_empty()).then(|| corp.to_owned());
        let mut authors =
            if first.is_empty() && middle.is_empty() && last.is_empty() && corporate.is_none() {
                Vec::new()
            } else {
                vec![BibAuthor {
                    first,
                    middle,
                    last,
                    corporate,
                }]
            };
        authors.extend(self.trailing_authors.iter().cloned());
        let raw_tag = self.tag.trim();
        let tag = if raw_tag.is_empty() {
            fallback_tag.unwrap_or("").to_owned()
        } else {
            raw_tag.to_owned()
        };
        BibSource {
            tag,
            source_type: self.source_type,
            title: self.title.trim().to_owned(),
            authors,
            year: self.year.trim().to_owned(),
            publisher: self.publisher.trim().to_owned(),
            city: self.city.trim().to_owned(),
            journal_name: self.journal_name.trim().to_owned(),
            volume: self.volume.trim().to_owned(),
            issue: self.issue.trim().to_owned(),
            pages: self.pages.trim().to_owned(),
            url: self.url.trim().to_owned(),
            doi: self.doi.trim().to_owned(),
            access_date: self.access_date.trim().to_owned(),
        }
    }

    #[must_use]
    pub fn live_previews(&self) -> (String, String) {
        let src = self.assemble_source(Some("Preview"));
        let ieee_idx = (self.selected_style == CitationStyle::Ieee).then_some(1);
        (
            format_inline_citation(
                &src,
                self.selected_style,
                ieee_idx,
                None,
                false,
                false,
                false,
            ),
            format_bibliography_entry(&src, self.selected_style, ieee_idx),
        )
    }

    pub fn upsert_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let src = self.assemble_source(None);
        if let Err(err) = src.validate() {
            let msg = err.to_string();
            if src.tag.is_empty() || msg.contains("tag") {
                return Err(cat.translate("dialogs.manageSources.invalidTag"));
            }
            return Err(msg);
        }
        let authors_json: Vec<Value> = src
            .authors
            .iter()
            .map(|a| {
                json!({
                    "first": a.first,
                    "middle": a.middle,
                    "last": a.last,
                    "corporate": a.corporate,
                })
            })
            .collect();
        Ok(cmd_req(
            "bibliography.upsertSource",
            json!({
                "tag": src.tag,
                "sourceType": src.source_type.as_ooxml_str(),
                "title": src.title,
                "authors": authors_json,
                "year": src.year,
                "publisher": src.publisher,
                "city": src.city,
                "journalName": src.journal_name,
                "volume": src.volume,
                "issue": src.issue,
                "pages": src.pages,
                "url": src.url,
                "doi": src.doi,
                "accessDate": src.access_date,
            }),
        ))
    }

    #[must_use]
    pub fn delete_selected_command(&self) -> Option<CommandRequest> {
        let tag = self
            .selected_tag
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        Some(cmd_req("bibliography.deleteSource", json!({ "tag": tag })))
    }

    #[must_use]
    pub fn set_style_command(style: CitationStyle) -> CommandRequest {
        cmd_req(
            "bibliography.setStyle",
            json!({ "style": style.as_id_str() }),
        )
    }
}

#[derive(Debug, Clone, Default)]
pub struct InsertCitationDialogState {
    pub sources: Vec<BibSource>,
    pub selected_style: CitationStyle,
    pub cited_tags: Vec<String>,
    pub search_query: String,
    pub selected_tag: Option<String>,
    pub pages: String,
    pub suppress_author: bool,
    pub suppress_year: bool,
    pub suppress_title: bool,
    pub validation_error: Option<String>,
}

impl InsertCitationDialogState {
    #[must_use]
    pub fn from_session(session: &mut EditorSession) -> Self {
        let bib = read_bibliography_from_package(session.package());
        let cited_tags = session
            .ensure_print_layout_arc()
            .map(|layout| layout.cited_tags.to_vec())
            .unwrap_or_default();
        let sources: Vec<BibSource> = bib.sources.into_values().collect();
        let selected_tag = sources.first().map(|s| s.tag.clone());
        Self {
            sources,
            selected_style: bib.selected_style,
            cited_tags,
            search_query: String::new(),
            selected_tag,
            pages: String::new(),
            suppress_author: false,
            suppress_year: false,
            suppress_title: false,
            validation_error: None,
        }
    }

    #[must_use]
    pub fn filtered_sources(&self) -> Vec<&BibSource> {
        let q = self.search_query.trim().to_lowercase();
        self.sources
            .iter()
            .filter(|src| source_matches_query(src, &q))
            .collect()
    }

    pub(super) fn preview_ieee_index(&self, tag: &str) -> Option<usize> {
        if self.selected_style != CitationStyle::Ieee {
            return None;
        }
        let mut count = 0usize;
        for cited in self
            .cited_tags
            .iter()
            .filter(|t| self.sources.iter().any(|s| s.tag == t.as_str()))
        {
            if cited == tag {
                return Some(count + 1);
            }
            count += 1;
        }
        Some(count + 1)
    }

    #[must_use]
    pub fn live_preview(&self) -> String {
        let Some(tag) = self.selected_tag.as_deref() else {
            return String::new();
        };
        let Some(src) = self.sources.iter().find(|s| s.tag == tag) else {
            return String::new();
        };
        let pages = self.pages.trim();
        let pages_opt = (!pages.is_empty()).then_some(pages);
        format_inline_citation(
            src,
            self.selected_style,
            self.preview_ieee_index(tag),
            pages_opt,
            self.suppress_author,
            self.suppress_year,
            self.suppress_title,
        )
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let Some(tag) = self
            .selected_tag
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Err(cat.translate("dialogs.insertCitation.noSelection"));
        };
        let mut payload = json!({
            "tag": tag,
            "suppressAuthor": self.suppress_author,
            "suppressYear": self.suppress_year,
            "suppressTitle": self.suppress_title,
        });
        let pages = self.pages.trim();
        if !pages.is_empty()
            && let Some(obj) = payload.as_object_mut()
        {
            obj.insert("pages".to_owned(), Value::String(pages.to_owned()));
        }
        Ok(cmd_req("bibliography.insertCitation", payload))
    }
}
