use super::{
    Array, BASE_STATE, BTreeSet, D, Dict, Name, OC, OCGS, OCMD, OCPROPERTIES, OFF, ON, Object,
    OcgTracker, P, Resources, TYPE, XRef, apply_ocg_toggle_array,
};

impl OcgTracker {
    pub(super) fn from_xref(xref: &XRef) -> Self {
        if !xref.has_optional_content_groups() {
            return Self {
                inactive_ocgs: BTreeSet::new(),
                visibility_stack: Vec::new(),
            };
        }
        let Some(catalog) = xref.get::<Dict<'_>>(xref.root_id()) else {
            return Self {
                inactive_ocgs: BTreeSet::new(),
                visibility_stack: Vec::new(),
            };
        };
        let Some(oc_props) = catalog.get::<Dict<'_>>(OCPROPERTIES) else {
            return Self {
                inactive_ocgs: BTreeSet::new(),
                visibility_stack: Vec::new(),
            };
        };
        let Some(config) = oc_props.get::<Dict<'_>>(D) else {
            return Self {
                inactive_ocgs: BTreeSet::new(),
                visibility_stack: Vec::new(),
            };
        };

        let mut inactive = BTreeSet::new();
        let base_off = config
            .get::<Name<'_>>(BASE_STATE)
            .is_some_and(|n| n.as_ref() == b"OFF");
        if base_off && let Some(ocgs) = oc_props.get::<Array<'_>>(OCGS) {
            for item in ocgs.raw_iter() {
                if let Some(r) = item.as_obj_ref() {
                    inactive.insert((r.obj_number, r.gen_number));
                }
            }
        }
        apply_ocg_toggle_array(&config, ON, false, &mut inactive);
        apply_ocg_toggle_array(&config, OFF, true, &mut inactive);

        Self {
            inactive_ocgs: inactive,
            visibility_stack: Vec::new(),
        }
    }

    pub(super) fn is_visible(&self) -> bool {
        self.visibility_stack.last().copied().unwrap_or(true)
    }

    pub(super) fn begin_plain(&mut self) {
        self.visibility_stack.push(self.is_visible());
    }

    pub(super) fn end(&mut self) {
        self.visibility_stack.pop();
    }

    pub(super) fn begin_with_props(&mut self, props: &Object<'_>, resources: &Resources<'_>) {
        if self.inactive_ocgs.is_empty() && props.clone().into_name().is_none() {
            self.begin_plain();
            return;
        }
        if let Some(name) = props.clone().into_name() {
            if let Some(oc_ref) = resources.properties.get_ref(name.as_ref()) {
                let dict = resources
                    .properties
                    .get::<Dict<'_>>(name)
                    .unwrap_or_default();
                self.begin_ocg(&dict, (oc_ref.obj_number, oc_ref.gen_number));
            } else {
                self.begin_plain();
            }
            return;
        }
        let dict_opt = match props {
            Object::Dict(d) => Some(d.clone()),
            Object::Stream(s) => Some(s.dict().clone()),
            _ => None,
        };
        if let Some(dict) = dict_opt
            && let Some(oc_ref) = dict.get_ref(OC)
        {
            let oc_dict = dict.get::<Dict<'_>>(OC).unwrap_or_default();
            self.begin_ocg(&oc_dict, (oc_ref.obj_number, oc_ref.gen_number));
            return;
        }
        self.begin_plain();
    }

    pub(super) fn begin_xobject_oc(&mut self, dict: &Dict<'_>) -> bool {
        let Some(oc_dict) = dict.get::<Dict<'_>>(OC) else {
            return false;
        };
        if let Some(oc_ref) = dict.get_ref(OC) {
            self.begin_ocg(&oc_dict, (oc_ref.obj_number, oc_ref.gen_number));
        } else {
            self.begin_ocmd(&oc_dict);
        }
        true
    }

    pub(super) fn begin_ocg(&mut self, props: &Dict<'_>, id: (u32, i32)) {
        if props.get::<Name<'_>>(TYPE).as_deref() == Some(OCMD) {
            self.begin_ocmd(props);
        } else {
            let active = !self.inactive_ocgs.contains(&id);
            self.visibility_stack.push(self.is_visible() && active);
        }
    }

    pub(super) fn begin_ocmd(&mut self, ocmd: &Dict<'_>) {
        let mut ids = Vec::new();
        if let Some(arr) = ocmd.get::<Array<'_>>(OCGS) {
            for item in arr.raw_iter() {
                if let Some(r) = item.as_obj_ref() {
                    ids.push((r.obj_number, r.gen_number));
                }
            }
        } else if let Some(r) = ocmd.get_ref(OCGS) {
            ids.push((r.obj_number, r.gen_number));
        }

        let active = if ids.is_empty() {
            true
        } else {
            match ocmd.get::<Name<'_>>(P).as_deref() {
                Some(b"AllOn") => ids.iter().all(|id| !self.inactive_ocgs.contains(id)),
                Some(b"AnyOff") => ids.iter().any(|id| self.inactive_ocgs.contains(id)),
                Some(b"AllOff") => ids.iter().all(|id| self.inactive_ocgs.contains(id)),
                _ => ids.iter().any(|id| !self.inactive_ocgs.contains(id)),
            }
        };
        self.visibility_stack.push(self.is_visible() && active);
    }
}
