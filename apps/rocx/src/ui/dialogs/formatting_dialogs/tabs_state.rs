use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabStopDraft {
    pub position_twips: i32,
    pub alignment: String,
    pub leader: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabsDialogState {
    pub stops: Vec<TabStopDraft>,
    pub initial_positions_twips: Vec<i32>,
    pub selected_index: Option<usize>,
    pub position_pt_text: String,
    pub alignment: String,
    pub leader: String,
    pub measurement_system: MeasurementSystem,
    pub validation_error: Option<String>,
}

impl Default for TabsDialogState {
    fn default() -> Self {
        Self {
            stops: Vec::new(),
            initial_positions_twips: Vec::new(),
            selected_index: None,
            position_pt_text: "1.27 cm".to_owned(),
            alignment: "left".to_owned(),
            leader: "none".to_owned(),
            measurement_system: MeasurementSystem::Metric,
            validation_error: None,
        }
    }
}

impl TabsDialogState {
    /// Returns the default tab position unit (`cm` for Metric, `in` for Imperial).
    #[must_use]
    pub const fn unit(&self) -> LengthUnit {
        self.measurement_system.default_length_unit()
    }

    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        Self::from_session_with_system(session, MeasurementSystem::from_locale(session.locale()))
    }

    #[must_use]
    pub fn from_session_with_system(
        session: &EditorSession,
        measurement_system: MeasurementSystem,
    ) -> Self {
        let unit = measurement_system.default_length_unit();
        let caret = resolve_caret_formatting(session);
        let stops: Vec<TabStopDraft> = caret
            .paragraph_style
            .tab_stops
            .iter()
            .filter(|t| t.alignment != TabStopAlignment::Clear)
            .map(|t| TabStopDraft {
                position_twips: (t.position_pt * TWIPS_PER_PT).round() as i32,
                alignment: tab_align_str(t.alignment).to_owned(),
                leader: tab_leader_str(t.leader).to_owned(),
            })
            .collect();
        let initial_positions_twips: Vec<i32> = stops.iter().map(|s| s.position_twips).collect();
        let selected_index = (!stops.is_empty()).then_some(0);
        let first_pt = stops
            .first()
            .map_or(36.0, |s| f64::from(s.position_twips) / TWIPS_PER_PT);
        Self {
            stops,
            initial_positions_twips,
            selected_index,
            position_pt_text: format_length(first_pt, unit),
            alignment: "left".to_owned(),
            leader: "none".to_owned(),
            measurement_system,
            validation_error: None,
        }
    }

    pub fn set_or_add_stop(&mut self, cat: &Catalog) -> Result<(), String> {
        let unit = self.unit();
        let pt = parse_bounded_length_pt(&self.position_pt_text, unit, 0.0, 1584.0, cat)?;
        let pos_twips = (pt * TWIPS_PER_PT).round() as i32;
        if let Some(existing) = self
            .stops
            .iter_mut()
            .find(|s| s.position_twips == pos_twips)
        {
            existing.alignment = self.alignment.clone();
            existing.leader = self.leader.clone();
        } else {
            self.stops.push(TabStopDraft {
                position_twips: pos_twips,
                alignment: self.alignment.clone(),
                leader: self.leader.clone(),
            });
            self.stops.sort_by_key(|s| s.position_twips);
        }
        self.selected_index = self
            .stops
            .iter()
            .position(|s| s.position_twips == pos_twips);
        self.position_pt_text = format_length(f64::from(pos_twips) / TWIPS_PER_PT, unit);
        self.validation_error = None;
        Ok(())
    }

    pub fn remove_selected(&mut self) {
        if let Some(idx) = self.selected_index
            && idx < self.stops.len()
        {
            self.stops.remove(idx);
            self.selected_index = if self.stops.is_empty() {
                None
            } else {
                Some(idx.min(self.stops.len() - 1))
            };
        }
    }

    pub fn clear_all(&mut self) {
        self.stops.clear();
        self.selected_index = None;
        self.validation_error = None;
    }

    pub fn to_command(&self) -> Result<CommandRequest, String> {
        let stops_json: Vec<Value> = self
            .stops
            .iter()
            .map(|s| {
                json!({
                    "positionTwips": s.position_twips,
                    "alignment": s.alignment,
                    "leader": s.leader,
                })
            })
            .collect();
        Ok(cmd_req(
            "paragraph.tabs",
            json!({
                "stops": stops_json,
                "inForcePositionsTwips": self.initial_positions_twips,
            }),
        ))
    }
}
