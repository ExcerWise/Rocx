use super::{
    CancellationToken, ContainerFrame, ContainerKind, FALLBACK_CANCEL_STRIDE_BYTES,
    FallbackDosGuard, IoError, LitTrigger, MAX_ACTIVE_LITERAL_TRIGGERS,
    MAX_FALLBACK_LITERAL_WORK_BYTES, MAX_FALLBACK_NEST_STEPS, MAX_FALLBACK_NESTED_OBJ_PROBE_BYTES,
    MAX_FALLBACK_PROBE_BYTES, MAX_HAYRO_OBJECT_NESTING, MIN_FALLBACK_LITERAL_WORK_BYTES,
    NumTokenState, ObjHeaderStage, VecDeque, is_comment_break, is_pdf_delim_or_ws,
    is_pdf_objstm_name, is_pdf_ws_byte,
};

impl<'a> FallbackDosGuard<'a> {
    pub(super) fn new(bytes: &'a [u8], cancel: &'a CancellationToken) -> Self {
        let lit_limit = bytes.len().saturating_mul(2).clamp(
            MIN_FALLBACK_LITERAL_WORK_BYTES,
            MAX_FALLBACK_LITERAL_WORK_BYTES,
        );
        Self {
            bytes,
            cancel,
            lit_limit,
            next_cancel: 0,
            open_containers: VecDeque::new(),
            active_obj_frames: 0,
            in_lit_containers: VecDeque::new(),
            active_lit_obj_frames: 0,
            lit_triggers: Vec::new(),
            active_objstm_starts: Vec::new(),
            pending_objstm_dict_end: None,
            paren_depth: 0,
            escaped: false,
            lit_from_string_trigger: false,
            lit_entered_container: false,
            lit_saw_ws: false,
            in_comment: false,
            comment_line_armed: false,
            comment_obj_stage: ObjHeaderStage::None,
            comment_pending_obj: false,
            lit_comment: false,
            lit_comment_armed: false,
            lit_comment_obj_stage: ObjHeaderStage::None,
            lit_comment_pending_obj: false,
            comment_lit_triggers: 0,
            lit_comment_lit_triggers: 0,
            container_comment_triggers: Vec::new(),
            top_comment_triggers: Vec::new(),
            lit_comment_triggers: Vec::new(),
            comment_run_active: false,
            comment_run_start: 0,
            comment_run_triggers: 0,
            comment_run_offset_sum: 0,
            obj_stage: ObjHeaderStage::None,
            pending_obj: false,
            inner_trigger_armed: false,
            probe_bytes: 0,
            nested_obj_probe_bytes: 0,
            nest_steps: 0,
            literal_work_bytes: 0,
        }
    }

    pub(super) fn run(mut self) -> Result<(), IoError> {
        let mut i = 0_usize;
        while i < self.bytes.len() {
            if i >= self.next_cancel {
                self.cancel.check()?;
                self.next_cancel = i.saturating_add(FALLBACK_CANCEL_STRIDE_BYTES);
            }
            let step = if self.paren_depth > 0 {
                self.step_in_literal(i)?
            } else if self.in_comment {
                self.step_in_comment(i)?
            } else {
                self.step_normal(i)?
            };
            i = i.saturating_add(step.max(1));
        }
        self.finish()
    }

    pub(super) fn step_in_literal(&mut self, i: usize) -> Result<usize, IoError> {
        let b = self.bytes[i];
        if is_comment_break(b) {
            self.reset_lit_comment();
        }
        if !self.lit_comment && is_pdf_ws_byte(b) {
            self.lit_saw_ws = true;
        }
        if self.escaped {
            self.escaped = false;
            if self.lit_comment {
                return Ok(1);
            }
            return self.track_trigger_tokens_in_literal(i, b);
        }
        match b {
            b'\\' => {
                self.escaped = true;
                if !self.lit_comment {
                    self.obj_stage = ObjHeaderStage::None;
                    self.pending_obj = false;
                    self.pending_objstm_dict_end = None;
                }
                Ok(1)
            }
            b'(' => self.handle_open_paren_in_literal(i),
            b')' => {
                let was_lit_comment = self.lit_comment;
                self.close_literal_paren(i)?;
                if !was_lit_comment {
                    self.obj_stage = ObjHeaderStage::None;
                    self.pending_obj = false;
                    self.pending_objstm_dict_end = None;
                }
                Ok(1)
            }
            _ if self.lit_comment => self.step_in_lit_comment(i, b),
            b'%' => {
                Self::advance_obj_stage_on(
                    &mut self.obj_stage,
                    &mut self.pending_obj,
                    self.bytes,
                    i,
                    b,
                    true,
                );
                self.lit_comment = true;
                self.lit_comment_armed = false;
                self.lit_comment_obj_stage = ObjHeaderStage::None;
                self.lit_comment_pending_obj = false;
                Ok(1)
            }
            _ => self.track_trigger_tokens_in_literal(i, b),
        }
    }

    pub(super) fn reset_lit_comment(&mut self) {
        self.lit_comment = false;
        self.lit_comment_armed = false;
        self.lit_comment_obj_stage = ObjHeaderStage::None;
        self.lit_comment_pending_obj = false;
    }

    pub(super) fn handle_open_paren_in_literal(&mut self, i: usize) -> Result<usize, IoError> {
        if self.lit_comment {
            if self.lit_comment_armed {
                self.lit_comment_armed = false;
                self.lit_comment_lit_triggers = self.lit_comment_lit_triggers.saturating_add(1);
                if self.lit_comment_lit_triggers > MAX_ACTIVE_LITERAL_TRIGGERS {
                    return Err(IoError::LimitExceeded(
                        "PDF fallback literal comment trigger density exceeds cap".to_owned(),
                    ));
                }
            }
            self.paren_depth = self.paren_depth.saturating_add(1);
            return Ok(1);
        }
        if self.inner_trigger_armed || self.pending_obj || !self.in_lit_containers.is_empty() {
            self.push_lit_trigger(i, self.paren_depth.saturating_add(1), false)?;
            self.inner_trigger_armed = false;
            self.pending_obj = false;
        }
        self.paren_depth = self.paren_depth.saturating_add(1);
        self.pending_objstm_dict_end = None;
        self.obj_stage = ObjHeaderStage::None;
        Ok(1)
    }

    pub(super) fn step_in_lit_comment(&mut self, i: usize, b: u8) -> Result<usize, IoError> {
        if !self.active_objstm_starts.is_empty() && self.bytes[i..].starts_with(b"endstream") {
            self.drain_objstm_starts(i)?;
        }
        if self.bytes[i..].starts_with(b"<<") {
            if i > 0 && is_pdf_ws_byte(self.bytes[i - 1]) {
                self.record_lit_comment_deferred_trigger(i)?;
                self.lit_comment_armed = true;
            }
            self.lit_comment_obj_stage = ObjHeaderStage::None;
            self.lit_comment_pending_obj = false;
            return Ok(2);
        }
        let step = Self::advance_obj_stage_on(
            &mut self.lit_comment_obj_stage,
            &mut self.lit_comment_pending_obj,
            self.bytes,
            i,
            b,
            false,
        );
        if self.lit_comment_pending_obj {
            self.record_lit_comment_deferred_trigger(i)?;
            self.lit_comment_armed = true;
            self.lit_comment_pending_obj = false;
        }
        Ok(step)
    }

    pub(super) fn can_start_dict_at(&self, i: usize, in_container: bool) -> bool {
        in_container
            || self.pending_obj
            || i == 0
            || is_pdf_ws_byte(self.bytes[i - 1])
            || self.bytes[..i].ends_with(b"obj")
            || self.bytes[..i].ends_with(b">>")
    }

    pub(super) fn track_trigger_tokens_in_literal(
        &mut self,
        i: usize,
        b: u8,
    ) -> Result<usize, IoError> {
        if self.bytes[i..].starts_with(b"<<") {
            let from_obj = self.pending_obj;
            let allowed = self.can_start_dict_at(i, !self.in_lit_containers.is_empty());
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            if allowed {
                self.inner_trigger_armed = true;
                self.push_in_lit_container(i, ContainerKind::Dict, from_obj)?;
            }
            return Ok(2);
        }
        if self.bytes[i..].starts_with(b">>") {
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            self.pop_in_lit_container(i, ContainerKind::Dict)?;
            if self.in_lit_containers.is_empty() {
                self.inner_trigger_armed = false;
            }
            return Ok(2);
        }
        if b == b'[' {
            let from_obj = self.pending_obj;
            if !self.in_lit_containers.is_empty() || from_obj {
                self.inner_trigger_armed = true;
                self.push_in_lit_container(i, ContainerKind::Array, from_obj)?;
            }
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            return Ok(1);
        }
        if b == b']' {
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            self.pop_in_lit_container(i, ContainerKind::Array)?;
            if self.in_lit_containers.is_empty() {
                self.inner_trigger_armed = false;
            }
            return Ok(1);
        }
        if b == b'>' && !self.in_lit_containers.is_empty() {
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            self.drain_in_lit_containers(i)?;
            return Ok(1);
        }
        if b == b'<' && !self.in_lit_containers.is_empty() {
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            return self.handle_hex_in_lit_container(i);
        }
        if b == b'/'
            && let Some(frame) = self.in_lit_containers.back_mut()
            && is_pdf_objstm_name(&self.bytes[i..])
        {
            frame.saw_objstm = true;
        }
        self.check_objstm_stream_keywords(i, b)?;
        let was_pending = self.pending_obj;
        let step = Self::advance_obj_stage_on(
            &mut self.obj_stage,
            &mut self.pending_obj,
            self.bytes,
            i,
            b,
            true,
        );
        if was_pending && !is_pdf_ws_byte(b) {
            self.pending_obj = false;
        }
        Ok(step)
    }

    pub(super) fn push_in_lit_container(
        &mut self,
        i: usize,
        kind: ContainerKind,
        from_obj_header: bool,
    ) -> Result<(), IoError> {
        self.in_lit_containers.push_back(ContainerFrame {
            kind,
            start_pos: i,
            lit_bytes: 0,
            saw_objstm: false,
            from_obj_header,
        });
        if from_obj_header {
            self.active_lit_obj_frames = self.active_lit_obj_frames.saturating_add(1);
        }
        if self.in_lit_containers.len() > MAX_HAYRO_OBJECT_NESTING
            && let Some(oldest) = self.in_lit_containers.pop_front()
        {
            if oldest.from_obj_header {
                self.active_lit_obj_frames = self.active_lit_obj_frames.saturating_sub(1);
                if self.active_lit_obj_frames > 0 {
                    self.add_nested_obj_probe_bytes(i.saturating_sub(oldest.start_pos))?;
                }
            }
            self.add_probe_bytes(i - oldest.start_pos, MAX_HAYRO_OBJECT_NESTING)?;
        }
        Ok(())
    }

    pub(super) fn pop_in_lit_container(
        &mut self,
        i: usize,
        expected: ContainerKind,
    ) -> Result<(), IoError> {
        let Some(top) = self.in_lit_containers.back().copied() else {
            return Ok(());
        };
        if top.kind == expected {
            let _ = self.in_lit_containers.pop_back();
            if top.from_obj_header {
                self.active_lit_obj_frames = self.active_lit_obj_frames.saturating_sub(1);
                let span = i.saturating_sub(top.start_pos).saturating_add(1);
                let depth_step = self.in_lit_containers.len().saturating_add(1);
                self.add_probe_bytes(span, depth_step)?;
                if self.active_lit_obj_frames > 0 {
                    self.add_nested_obj_probe_bytes(span)?;
                }
            }
            if expected == ContainerKind::Dict && top.saw_objstm {
                self.pending_objstm_dict_end = Some(top.start_pos);
            }
            return Ok(());
        }
        self.drain_in_lit_containers(i)
    }

    pub(super) fn drain_in_lit_containers(&mut self, i: usize) -> Result<(), IoError> {
        self.drain_in_lit_containers_inner(i, false)
    }

    pub(super) fn drain_in_lit_containers_inner(
        &mut self,
        i: usize,
        record_comment: bool,
    ) -> Result<(), IoError> {
        while let Some(frame) = self.in_lit_containers.pop_front() {
            if frame.from_obj_header {
                self.active_lit_obj_frames = self.active_lit_obj_frames.saturating_sub(1);
                if self.active_lit_obj_frames > 0 {
                    self.add_nested_obj_probe_bytes(i.saturating_sub(frame.start_pos))?;
                }
            }
            let depth_rem = self.in_lit_containers.len().saturating_add(1);
            self.add_probe_bytes(i.saturating_sub(frame.start_pos), depth_rem)?;
            if record_comment {
                self.check_deferred_comment_trigger_cap()?;
                self.container_comment_triggers.push(frame.start_pos);
            }
        }
        self.inner_trigger_armed = false;
        Ok(())
    }

    pub(super) fn step_in_comment(&mut self, i: usize) -> Result<usize, IoError> {
        let b = self.bytes[i];
        if is_comment_break(b) {
            self.in_comment = false;
            self.comment_line_armed = false;
            self.comment_obj_stage = ObjHeaderStage::None;
            self.comment_pending_obj = false;
            return Ok(1);
        }
        if !self.active_objstm_starts.is_empty() && self.bytes[i..].starts_with(b"endstream") {
            self.drain_objstm_starts(i)?;
        }
        if self.bytes[i..].starts_with(b"<<") {
            if i > 0 && is_pdf_ws_byte(self.bytes[i - 1]) {
                self.record_comment_trigger(i)?;
                self.record_in_comment_deferred_trigger(i)?;
                self.comment_line_armed = true;
            }
            self.comment_obj_stage = ObjHeaderStage::None;
            self.comment_pending_obj = false;
            return Ok(2);
        }
        if b == b'(' && self.comment_line_armed {
            self.comment_line_armed = false;
            self.comment_lit_triggers = self.comment_lit_triggers.saturating_add(1);
            if self.comment_lit_triggers > MAX_ACTIVE_LITERAL_TRIGGERS {
                return Err(IoError::LimitExceeded(
                    "PDF fallback comment literal trigger density exceeds cap".to_owned(),
                ));
            }
            return Ok(1);
        }
        let step = Self::advance_obj_stage_on(
            &mut self.comment_obj_stage,
            &mut self.comment_pending_obj,
            self.bytes,
            i,
            b,
            false,
        );
        if self.comment_pending_obj {
            self.record_comment_trigger(i)?;
            self.record_in_comment_deferred_trigger(i)?;
            self.comment_line_armed = true;
            self.comment_pending_obj = false;
        }
        Ok(step)
    }

    pub(super) fn check_deferred_comment_trigger_cap(&self) -> Result<(), IoError> {
        let total = self
            .container_comment_triggers
            .len()
            .saturating_add(self.top_comment_triggers.len())
            .saturating_add(self.lit_comment_triggers.len());
        if total >= MAX_ACTIVE_LITERAL_TRIGGERS {
            return Err(IoError::LimitExceeded(
                "PDF fallback comment trigger count exceeds cap".to_owned(),
            ));
        }
        Ok(())
    }

    pub(super) fn record_in_comment_deferred_trigger(&mut self, i: usize) -> Result<(), IoError> {
        self.check_deferred_comment_trigger_cap()?;
        if self.open_containers.is_empty() {
            self.top_comment_triggers.push(i);
        } else {
            self.container_comment_triggers.push(i);
        }
        Ok(())
    }

    pub(super) fn record_lit_comment_deferred_trigger(&mut self, i: usize) -> Result<(), IoError> {
        self.check_deferred_comment_trigger_cap()?;
        self.lit_comment_triggers.push(i);
        Ok(())
    }

    pub(super) fn step_normal(&mut self, i: usize) -> Result<usize, IoError> {
        let b = self.bytes[i];
        if !is_pdf_ws_byte(b) && b != b'%' && self.comment_run_active {
            self.check_comment_run_budget(i)?;
            self.comment_run_active = false;
            self.comment_run_triggers = 0;
            self.comment_run_offset_sum = 0;
        }
        if b == b'%' {
            if !self.comment_run_active {
                self.comment_run_active = true;
                self.comment_run_start = i;
                self.comment_run_triggers = 0;
                self.comment_run_offset_sum = 0;
            }
            Self::advance_obj_stage_on(
                &mut self.obj_stage,
                &mut self.pending_obj,
                self.bytes,
                i,
                b,
                true,
            );
            self.in_comment = true;
            self.comment_line_armed = false;
            self.comment_obj_stage = ObjHeaderStage::None;
            self.comment_pending_obj = false;
            return Ok(1);
        }
        if self.bytes[i..].starts_with(b"<<") {
            let from_obj = self.pending_obj;
            let allowed = self.can_start_dict_at(i, !self.open_containers.is_empty());
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            if allowed {
                if self.comment_run_active && i > 0 && is_pdf_ws_byte(self.bytes[i - 1]) {
                    self.record_comment_trigger(i)?;
                }
                self.push_container(i, ContainerKind::Dict, from_obj)?;
            }
            return Ok(2);
        }
        if self.bytes[i..].starts_with(b">>") {
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            self.pop_container(i, ContainerKind::Dict)?;
            return Ok(2);
        }
        self.step_normal_atom(i, b)
    }

    pub(super) fn step_normal_atom(&mut self, i: usize, b: u8) -> Result<usize, IoError> {
        if b == b'(' {
            let enter_container = !self.open_containers.is_empty();
            let from_string_trigger = enter_container || self.pending_obj;
            if !from_string_trigger {
                self.pending_obj = false;
                self.pending_objstm_dict_end = None;
                self.obj_stage = ObjHeaderStage::None;
                return Ok(1);
            }
            self.push_lit_trigger(i, 1, enter_container)?;
            self.paren_depth = 1;
            self.lit_from_string_trigger = true;
            self.lit_entered_container = enter_container;
            self.lit_saw_ws = false;
            self.reset_lit_comment();
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            return Ok(1);
        }
        if b == b'[' {
            let from_obj = self.pending_obj;
            if !self.open_containers.is_empty() || from_obj {
                self.push_container(i, ContainerKind::Array, from_obj)?;
            }
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            return Ok(1);
        }
        if b == b']' {
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            self.pop_container(i, ContainerKind::Array)?;
            return Ok(1);
        }
        if matches!(b, b')' | b'>' | b'{' | b'}') {
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            self.abort_all_containers(i)?;
            return Ok(1);
        }
        if b == b'<' && !self.open_containers.is_empty() {
            self.pending_obj = false;
            self.pending_objstm_dict_end = None;
            self.obj_stage = ObjHeaderStage::None;
            return self.handle_hex_in_container(i);
        }
        self.step_normal_word(i, b)
    }

    pub(super) fn step_normal_word(&mut self, i: usize, b: u8) -> Result<usize, IoError> {
        if b == b'/'
            && let Some(frame) = self.open_containers.back_mut()
            && is_pdf_objstm_name(&self.bytes[i..])
        {
            frame.saw_objstm = true;
        }
        self.check_objstm_stream_keywords(i, b)?;
        let was_pending = self.pending_obj;
        let step = Self::advance_obj_stage_on(
            &mut self.obj_stage,
            &mut self.pending_obj,
            self.bytes,
            i,
            b,
            true,
        );
        if was_pending && !is_pdf_ws_byte(b) {
            self.pending_obj = false;
        }
        if self.pending_obj && self.comment_run_active {
            self.record_comment_trigger(i)?;
        }
        Ok(step)
    }

    pub(super) fn check_objstm_stream_keywords(&mut self, i: usize, b: u8) -> Result<(), IoError> {
        if self.pending_objstm_dict_end.is_some() && !is_pdf_ws_byte(b) {
            let start = self.pending_objstm_dict_end.take();
            if self.bytes[i..].starts_with(b"stream")
                && let Some(dict_pos) = start
            {
                self.active_objstm_starts.push(dict_pos);
                if self.active_objstm_starts.len() > MAX_ACTIVE_LITERAL_TRIGGERS {
                    return Err(IoError::LimitExceeded(
                        "PDF fallback ObjStm stream count exceeds cap".to_owned(),
                    ));
                }
            }
        }
        if !self.active_objstm_starts.is_empty() && self.bytes[i..].starts_with(b"endstream") {
            self.drain_objstm_starts(i)?;
        }
        Ok(())
    }

    pub(super) fn drain_objstm_starts(&mut self, i: usize) -> Result<(), IoError> {
        let mut work = 0_usize;
        for start in self.active_objstm_starts.drain(..) {
            work = work.saturating_add(i.saturating_sub(start));
        }
        self.add_literal_work(work)
    }

    pub(super) fn scan_hex_end(&mut self, i: usize) -> Result<Result<usize, usize>, IoError> {
        let mut pos = i + 1;
        while pos < self.bytes.len() {
            if pos >= self.next_cancel {
                self.cancel.check()?;
                self.next_cancel = pos.saturating_add(FALLBACK_CANCEL_STRIDE_BYTES);
            }
            let ch = self.bytes[pos];
            if ch == b'>' {
                return Ok(Ok(pos + 1 - i));
            }
            if !ch.is_ascii_hexdigit() && !is_pdf_ws_byte(ch) {
                return Ok(Err(pos));
            }
            pos += 1;
        }
        Ok(Err(pos))
    }

    pub(super) fn handle_hex_in_container(&mut self, i: usize) -> Result<usize, IoError> {
        match self.scan_hex_end(i)? {
            Ok(step) => Ok(step),
            Err(fail_pos) => {
                self.abort_all_containers(fail_pos)?;
                Ok(1)
            }
        }
    }

    pub(super) fn handle_hex_in_lit_container(&mut self, i: usize) -> Result<usize, IoError> {
        match self.scan_hex_end(i)? {
            Ok(step) => Ok(step),
            Err(fail_pos) => {
                self.drain_in_lit_containers(fail_pos)?;
                Ok(1)
            }
        }
    }

    pub(super) fn advance_obj_stage_on(
        stage: &mut ObjHeaderStage,
        pending_obj: &mut bool,
        bytes: &[u8],
        i: usize,
        b: u8,
        allow_comment_ws: bool,
    ) -> usize {
        let obj_tag_ready = match *stage {
            ObjHeaderStage::AfterGenSpace { .. } => true,
            ObjHeaderStage::InGenDigits(num) => num.allows_immediate_obj_tag(),
            _ => false,
        };
        if obj_tag_ready && bytes[i..].starts_with(b"obj") {
            *pending_obj = true;
            *stage = ObjHeaderStage::None;
            return 3;
        }
        if is_pdf_ws_byte(b) || (allow_comment_ws && b == b'%') {
            *stage = match *stage {
                ObjHeaderStage::InObjDigits(num) if num.can_be_obj() => {
                    ObjHeaderStage::AfterObjSpace
                }
                ObjHeaderStage::AfterObjSpace => ObjHeaderStage::AfterObjSpace,
                ObjHeaderStage::InGenDigits(num) if num.is_complete() => {
                    ObjHeaderStage::AfterGenSpace {
                        can_shift: num.can_be_obj(),
                    }
                }
                ObjHeaderStage::AfterGenSpace { can_shift } => {
                    ObjHeaderStage::AfterGenSpace { can_shift }
                }
                _ => ObjHeaderStage::None,
            };
            return 1;
        }
        *stage = match *stage {
            ObjHeaderStage::None => {
                let prev_ok =
                    i == 0 || is_pdf_delim_or_ws(bytes[i - 1]) || bytes[..i].ends_with(b"obj");
                if prev_ok && let Some(num) = NumTokenState::start(b) {
                    ObjHeaderStage::InObjDigits(num)
                } else {
                    ObjHeaderStage::None
                }
            }
            ObjHeaderStage::InObjDigits(num) => num
                .push_byte(b)
                .map_or(ObjHeaderStage::None, ObjHeaderStage::InObjDigits),
            ObjHeaderStage::AfterObjSpace | ObjHeaderStage::AfterGenSpace { can_shift: true } => {
                NumTokenState::start(b).map_or(ObjHeaderStage::None, ObjHeaderStage::InGenDigits)
            }
            ObjHeaderStage::InGenDigits(num) => num
                .push_byte(b)
                .map_or(ObjHeaderStage::None, ObjHeaderStage::InGenDigits),
            ObjHeaderStage::AfterGenSpace { can_shift: false } => {
                NumTokenState::start(b).map_or(ObjHeaderStage::None, ObjHeaderStage::InObjDigits)
            }
        };
        1
    }

    pub(super) fn push_container(
        &mut self,
        i: usize,
        kind: ContainerKind,
        from_obj_header: bool,
    ) -> Result<(), IoError> {
        self.push_container_frame(
            i,
            ContainerFrame {
                kind,
                start_pos: i,
                lit_bytes: 0,
                saw_objstm: false,
                from_obj_header,
            },
        )
    }

    pub(super) fn push_container_frame(
        &mut self,
        i: usize,
        frame: ContainerFrame,
    ) -> Result<(), IoError> {
        self.open_containers.push_back(frame);
        if frame.from_obj_header {
            self.active_obj_frames = self.active_obj_frames.saturating_add(1);
        }
        if self.open_containers.len() > MAX_HAYRO_OBJECT_NESTING
            && let Some(oldest) = self.open_containers.pop_front()
        {
            if oldest.from_obj_header {
                self.active_obj_frames = self.active_obj_frames.saturating_sub(1);
                if self.active_obj_frames > 0 {
                    self.add_nested_obj_probe_bytes(i.saturating_sub(oldest.start_pos))?;
                }
            }
            self.add_probe_bytes(i.saturating_sub(oldest.start_pos), MAX_HAYRO_OBJECT_NESTING)?;
            self.add_literal_work(oldest.lit_bytes)?;
        }
        Ok(())
    }

    pub(super) fn pop_container(
        &mut self,
        i: usize,
        expected: ContainerKind,
    ) -> Result<(), IoError> {
        let Some(top) = self.open_containers.back().copied() else {
            return Ok(());
        };
        if top.kind != expected {
            return self.abort_all_containers(i);
        }
        let _ = self.open_containers.pop_back();
        if top.from_obj_header {
            self.active_obj_frames = self.active_obj_frames.saturating_sub(1);
            let span = i.saturating_sub(top.start_pos).saturating_add(1);
            let depth_step = self.open_containers.len().saturating_add(1);
            self.add_probe_bytes(span, depth_step)?;
            if self.active_obj_frames > 0 {
                self.add_nested_obj_probe_bytes(span)?;
            }
        }
        if expected == ContainerKind::Dict && top.saw_objstm {
            self.pending_objstm_dict_end = Some(top.start_pos);
        }
        if let Some(parent) = self.open_containers.back_mut() {
            parent.lit_bytes = parent.lit_bytes.saturating_add(top.lit_bytes);
        } else {
            self.add_literal_work(top.lit_bytes)?;
            self.comment_lit_triggers = 0;
            if expected == ContainerKind::Dict {
                self.container_comment_triggers.clear();
            }
            for pos in std::mem::take(&mut self.top_comment_triggers) {
                self.add_literal_work(i.saturating_sub(pos))?;
            }
        }
        Ok(())
    }

    pub(super) fn abort_all_containers(&mut self, i: usize) -> Result<(), IoError> {
        while let Some(frame) = self.open_containers.pop_front() {
            if frame.from_obj_header {
                self.active_obj_frames = self.active_obj_frames.saturating_sub(1);
                if self.active_obj_frames > 0 {
                    self.add_nested_obj_probe_bytes(i.saturating_sub(frame.start_pos))?;
                }
            }
            let depth_rem = self.open_containers.len().saturating_add(1);
            self.add_probe_bytes(i.saturating_sub(frame.start_pos), depth_rem)?;
            self.add_literal_work(frame.lit_bytes)?;
        }
        for pos in std::mem::take(&mut self.container_comment_triggers) {
            self.add_literal_work(i.saturating_sub(pos))?;
        }
        for pos in std::mem::take(&mut self.top_comment_triggers) {
            self.add_literal_work(i.saturating_sub(pos))?;
        }
        Ok(())
    }

    pub(super) fn push_lit_trigger(
        &mut self,
        start_pos: usize,
        entry_depth: usize,
        in_container: bool,
    ) -> Result<(), IoError> {
        if self.lit_triggers.len() >= MAX_ACTIVE_LITERAL_TRIGGERS {
            return Err(IoError::LimitExceeded(
                "PDF fallback literal-string trigger nesting exceeds cap".to_owned(),
            ));
        }
        self.lit_triggers.push(LitTrigger {
            start_pos,
            entry_depth,
            in_container,
        });
        Ok(())
    }

    pub(super) fn close_literal_paren(&mut self, i: usize) -> Result<(), IoError> {
        let depth = self.paren_depth;
        while let Some(top) = self.lit_triggers.last().copied() {
            if top.entry_depth < depth {
                break;
            }
            let _ = self.lit_triggers.pop();
            let span = i.saturating_sub(top.start_pos).saturating_add(1);
            if top.in_container
                && let Some(frame) = self.open_containers.back_mut()
            {
                frame.lit_bytes = frame.lit_bytes.saturating_add(span);
            } else {
                self.add_literal_work(span)?;
            }
        }
        self.paren_depth -= 1;
        if self.paren_depth == 0 {
            self.escaped = false;
            self.inner_trigger_armed = false;
            self.migrate_lit_comment_on_close(i)?;
            self.lit_comment_lit_triggers = 0;
            self.lit_from_string_trigger = false;
            self.lit_entered_container = false;
            self.lit_saw_ws = false;
            self.reset_lit_comment();
        }
        Ok(())
    }

    pub(super) fn migrate_lit_comment_on_close(&mut self, i: usize) -> Result<(), IoError> {
        let has_top_level_comment_carry = self.lit_comment
            && (!self.lit_from_string_trigger
                || (!self.lit_entered_container
                    && self.lit_saw_ws
                    && (!self.in_lit_containers.is_empty()
                        || self.obj_stage != ObjHeaderStage::None
                        || self.pending_obj
                        || !self.lit_comment_triggers.is_empty()
                        || self.lit_comment_armed)));
        if has_top_level_comment_carry {
            self.in_comment = true;
            self.comment_line_armed = self.lit_comment_armed;
            self.comment_obj_stage = self.lit_comment_obj_stage;
            self.comment_pending_obj = self.lit_comment_pending_obj;
            self.comment_lit_triggers = self
                .comment_lit_triggers
                .saturating_add(self.lit_comment_lit_triggers);
            if self.comment_lit_triggers > MAX_ACTIVE_LITERAL_TRIGGERS {
                return Err(IoError::LimitExceeded(
                    "PDF fallback comment literal trigger density exceeds cap".to_owned(),
                ));
            }
            self.move_lit_comment_triggers_to_comment();
            while let Some(frame) = self.in_lit_containers.pop_front() {
                if frame.from_obj_header {
                    self.active_lit_obj_frames = self.active_lit_obj_frames.saturating_sub(1);
                }
                self.push_container_frame(i, frame)?;
            }
            return Ok(());
        }
        if self.lit_comment && !self.open_containers.is_empty() {
            self.drain_in_lit_containers_inner(i, true)?;
            self.move_lit_comment_triggers_to_comment();
            return Ok(());
        }
        self.drain_in_lit_containers(i)?;
        for pos in std::mem::take(&mut self.lit_comment_triggers) {
            self.add_literal_work(i.saturating_sub(pos))?;
        }
        Ok(())
    }

    pub(super) fn move_lit_comment_triggers_to_comment(&mut self) {
        let dest = if self.open_containers.is_empty() {
            &mut self.top_comment_triggers
        } else {
            &mut self.container_comment_triggers
        };
        dest.append(&mut self.lit_comment_triggers);
    }

    pub(super) fn record_comment_trigger(&mut self, i: usize) -> Result<(), IoError> {
        if !self.comment_run_active {
            return Ok(());
        }
        self.comment_run_triggers = self.comment_run_triggers.saturating_add(1);
        self.comment_run_offset_sum = self
            .comment_run_offset_sum
            .saturating_add(i.saturating_sub(self.comment_run_start));
        self.check_comment_run_budget(i)
    }

    pub(super) fn check_comment_run_budget(&self, end: usize) -> Result<(), IoError> {
        if self.comment_run_triggers == 0 {
            return Ok(());
        }
        let span = end.saturating_sub(self.comment_run_start);
        let total = self
            .comment_run_triggers
            .saturating_mul(span)
            .saturating_sub(self.comment_run_offset_sum);
        if self.literal_work_bytes.saturating_add(total) > self.lit_limit {
            return Err(IoError::LimitExceeded(
                "PDF fallback comment-run scan exceeds CPU budget".to_owned(),
            ));
        }
        Ok(())
    }

    pub(super) fn add_probe_bytes(
        &mut self,
        amount: usize,
        depth_steps: usize,
    ) -> Result<(), IoError> {
        self.probe_bytes = self.probe_bytes.saturating_add(amount);
        self.nest_steps = self.nest_steps.saturating_add(depth_steps);
        if self.probe_bytes > MAX_FALLBACK_PROBE_BYTES || self.nest_steps > MAX_FALLBACK_NEST_STEPS
        {
            return Err(IoError::LimitExceeded(
                "PDF fallback dictionary nesting scan exceeds CPU budget".to_owned(),
            ));
        }
        Ok(())
    }

    pub(super) fn add_nested_obj_probe_bytes(&mut self, amount: usize) -> Result<(), IoError> {
        self.nested_obj_probe_bytes = self.nested_obj_probe_bytes.saturating_add(amount);
        if self.nested_obj_probe_bytes > MAX_FALLBACK_NESTED_OBJ_PROBE_BYTES {
            return Err(IoError::LimitExceeded(
                "PDF fallback nested indirect object container scan exceeds CPU budget".to_owned(),
            ));
        }
        Ok(())
    }

    pub(super) fn add_literal_work(&mut self, amount: usize) -> Result<(), IoError> {
        self.literal_work_bytes = self.literal_work_bytes.saturating_add(amount);
        if self.literal_work_bytes > self.lit_limit {
            return Err(IoError::LimitExceeded(
                "PDF fallback literal-string scan exceeds CPU budget".to_owned(),
            ));
        }
        Ok(())
    }

    pub(super) fn finish(mut self) -> Result<(), IoError> {
        let len = self.bytes.len();
        if self.comment_run_active {
            self.check_comment_run_budget(len)?;
        }
        self.abort_all_containers(len)?;
        self.drain_in_lit_containers(len)?;
        for pos in std::mem::take(&mut self.lit_comment_triggers) {
            self.add_literal_work(len.saturating_sub(pos))?;
        }
        for trig in std::mem::take(&mut self.lit_triggers) {
            self.add_literal_work(len.saturating_sub(trig.start_pos))?;
        }
        self.drain_objstm_starts(len)?;
        Ok(())
    }
}
