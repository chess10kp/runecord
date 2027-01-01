//! Forms apps answer with.

use super::*;

/// Dialog keys for a form's inputs; a form has at most five.
const KEYS: [&str; 8] = ["m0", "m1", "m2", "m3", "m4", "m5", "m6", "m7"];

/// An input of the form: how it's wrapped, and itself.
#[derive(Clone)]
struct Input {
    wrapper: u64,
    component: Value,
}

fn inputs(components: &Value) -> Vec<(Option<String>, Input)> {
    let mut out = Vec::new();
    for c in components.as_array().into_iter().flatten() {
        match c["type"].as_u64() {
            Some(kind::ROW) => {
                for inner in c["components"].as_array().into_iter().flatten() {
                    let label = inner["label"].as_str().map(str::to_owned);
                    out.push((label, Input { wrapper: kind::ROW, component: inner.clone() }));
                }
            }
            Some(kind::LABEL) => {
                let mut label = c["label"].as_str().unwrap_or_default().to_owned();
                if let Some(d) = c["description"].as_str().filter(|d| !d.is_empty()) {
                    label = format!("{label} — {d}");
                }
                out.push((Some(label), Input { wrapper: kind::LABEL, component: c["component"].clone() }));
            }
            Some(kind::TEXT) => {
                let words = c["content"].as_str().map(str::to_owned);
                out.push((words, Input { wrapper: 0, component: Value::Null }));
            }
            _ => {}
        }
    }
    out
}

fn required(c: &Value) -> bool {
    if c["type"] == kind::FILE_UPLOAD {
        return c["required"] == true || c["min_values"].as_u64() > Some(0);
    }
    c["required"] != false
}

impl State {
    fn modal_field(&self, key: &'static str, label: String, c: &Value) -> Field {
        let label = if required(c) || c["type"] == kind::CHECKBOX { label } else { format!("{label} (optional)") };
        let value = c["value"].as_str().unwrap_or_default();
        match c["type"].as_u64().unwrap_or(0) {
            kind::TEXT_INPUT if c["style"] == 2 => Field::area(key, label, value),
            kind::TEXT_INPUT => Field::text(key, label, value),
            kind::CHECKBOX => Field::toggle(key, label, c["default"] == true),
            kind::STRING_SELECT | kind::RADIO | kind::CHECKBOXES => {
                let on = |v: &str| {
                    let options = c["options"].as_array().into_iter().flatten();
                    options.filter(|o| o["default"] == true).any(|o| o["value"] == v)
                };
                Field::checks(key, label, string_options(c).into_iter().map(|(v, l)| (v.clone(), l, on(&v))).collect())
            }
            kind::USER_SELECT..=kind::CHANNEL_SELECT => {
                Field::checks(key, label, self.component_entities(c).into_iter().map(|(v, l)| (v, l, false)).collect())
            }
            kind::FILE_UPLOAD => Field::files(key, label, c["max_values"].as_u64().unwrap_or(10) as usize),
            _ => Field::note(tf!("{label}: this kind of answer can't be given here yet.", label = label)),
        }
    }

    pub(super) fn show_modal(&mut self, data: &Value, tx: &mut Tx) {
        let parts = inputs(&data["components"]);
        let mut fields = Vec::new();
        let mut asked: Vec<(&'static str, Input)> = Vec::new();
        for (label, input) in parts {
            let label = label.unwrap_or_default();
            if input.wrapper == 0 {
                fields.push(Field::note(label));
            } else if let Some(key) = KEYS.get(asked.len()) {
                fields.push(self.modal_field(key, label, &input.component));
                asked.push((key, input));
            }
        }
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let (id, custom, app, channel) = (text(&data["id"]), text(&data["custom_id"]), text(&data["application"]["id"]), text(&data["channel_id"]));
        let dialog = Dialog::new(text(&data["title"]), tr("Submit"), fields, move |s, v, _| {
            let mut answers = Vec::new();
            let mut files: Vec<UploadFile> = Vec::new();
            let caps = s.upload_limits();
            for (key, input) in &asked {
                let c = &input.component;
                if c["type"] == kind::FILE_UPLOAD {
                    let mut ids = Vec::new();
                    for path in v.many(key) {
                        let path = std::path::PathBuf::from(path);
                        let filename = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        if std::fs::metadata(&path).is_ok_and(|m| m.len() > caps.file_bytes()) {
                            return s.dialog_error(tf!("{filename} is larger than the {mb} MiB allowed.", filename = filename, mb = caps.file_mb));
                        }
                        ids.push(files.len().to_string());
                        let content_type = crate::worker::content_type_for(&path).to_owned();
                        files.push(UploadFile { source: FileSource::Path(path), filename, content_type });
                    }
                    let least = c["min_values"].as_u64().unwrap_or(0).max(required(c).into()) as usize;
                    if ids.len() < least {
                        return s.dialog_error(tf!("Choose at least {least} files.", least = least));
                    }
                    answers.push(json!({"type": kind::LABEL, "component": {"type": c["type"], "custom_id": c["custom_id"], "values": ids}}));
                    continue;
                }
                let answer = match read_answer(key, c, v) {
                    Ok(a) => a,
                    Err(e) => return s.dialog_error(e),
                };
                answers.push(match input.wrapper {
                    kind::ROW => json!({"type": kind::ROW, "components": [answer]}),
                    _ => json!({"type": kind::LABEL, "component": answer}),
                });
            }
            let mut data = json!({"id": id, "custom_id": custom, "components": answers});
            if !files.is_empty() {
                let listed = files.iter().enumerate();
                data["attachments"] = listed.map(|(i, f)| json!({"id": i.to_string(), "filename": f.filename})).collect();
            }
            if s.interact(MODAL_SUBMIT, &app, &channel, json!({"data": data}), files).is_some() {
                s.close_dialog();
            }
        });
        self.open_dialog(dialog, tx);
    }
}

/// An input's answer as Discord takes it, or what's wrong with it.
fn read_answer(key: &str, c: &Value, v: &super::super::dialog::Values) -> Result<Value, String> {
    let mut out = json!({"type": c["type"], "custom_id": c["custom_id"]});
    let limit = |k: &str, or: u64| c[k].as_u64().unwrap_or(or) as usize;
    match c["type"].as_u64().unwrap_or(0) {
        kind::TEXT_INPUT => {
            let typed = v.text(key);
            let n = typed.chars().count();
            if required(c) && typed.trim().is_empty() {
                return Err(tr("Fill in every required answer.").into());
            }
            if n > 0 && n < limit("min_length", 0) {
                return Err(tf!("An answer needs at least {limit} characters.", limit = limit("min_length", 0)));
            }
            if n > limit("max_length", 4000) {
                return Err(tf!("An answer has at most {limit} characters.", limit = limit("max_length", 4000)));
            }
            out["value"] = typed.into();
        }
        kind::CHECKBOX => out["value"] = v.on(key).into(),
        kind::RADIO => {
            let picked = v.many(key);
            if picked.len() > 1 || required(c) && picked.is_empty() {
                return Err(tr("Choose exactly one answer.").into());
            }
            out["value"] = json!(picked.first());
        }
        kind::STRING_SELECT..=kind::CHANNEL_SELECT | kind::CHECKBOXES => {
            let picked = v.many(key);
            // Checkbox groups may leave out the most; selects take one.
            let most = if c["type"] == kind::CHECKBOXES { limit("max_values", 25) } else { limit("max_values", 1) };
            let least = if required(c) { limit("min_values", 1).max(1) } else { 0 };
            if picked.len() < least || picked.len() > most {
                return Err(if least == most { tf!("Choose {least}.", least = least) } else { tf!("Choose {least} to {most} answers.", least = least, most = most) });
            }
            out["values"] = json!(picked);
        }
        _ if required(c) => return Err(tr("This form needs an answer that can't be given here yet.").into()),
        _ => out["values"] = json!([]),
    }
    Ok(out)
}

fn sample() -> Value {
    json!({"id": "900", "custom_id": "order", "title": "Your order", "channel_id": "20", "application": {"id": "77"}, "components": [
        {"type": 10, "content": "Tell us what you'd like."},
        {"type": 1, "components": [{"type": 4, "custom_id": "name", "label": "Name", "style": 1}]},
        {"type": 18, "label": "Size", "component": {"type": 3, "custom_id": "size", "options": [{"label": "Small", "value": "s"}, {"label": "Large", "value": "l", "default": true}]}},
        {"type": 18, "label": "Notes", "component": {"type": 4, "custom_id": "notes", "style": 2, "required": false}},
        {"type": 18, "label": "Pictures", "component": {"type": 19, "custom_id": "pics", "max_values": 2}}]})
}

pub(in crate::app) fn scene_modal(s: &mut State) {
    scene_main(s);
    s.show_modal(&sample(), &mut Tx::default());
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    #[test]
    fn a_form_checks_answers_then_submits_them_in_their_wrappers() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.slash.session = Some("sess".into());
        s.components_dispatch("INTERACTION_MODAL_CREATE", &sample(), &mut tx);
        s.submit_dialog(&mut tx);
        assert!(testing::next_call(&mut rx).is_none() && s.overlays.dialog.is_some(), "the name is required");
        let mut filled = sample();
        filled["components"][1]["components"][0]["value"] = json!("Ann");
        s.show_modal(&filled, &mut tx);
        s.submit_dialog(&mut tx);
        let (_, r) = testing::next_call(&mut rx).unwrap();
        let body = r.body.unwrap();
        assert_eq!((body["type"].as_u64(), &body["application_id"], &body["data"]["id"]), (Some(5), &json!("77"), &json!("900")));
        assert_eq!(body["data"]["components"], json!([
            {"type": 1, "components": [{"type": 4, "custom_id": "name", "value": "Ann"}]},
            {"type": 18, "component": {"type": 3, "custom_id": "size", "values": ["l"]}},
            {"type": 18, "component": {"type": 4, "custom_id": "notes", "value": ""}},
            {"type": 18, "component": {"type": 19, "custom_id": "pics", "values": []}}]));
        assert!(s.overlays.dialog.is_none() && r.files.is_empty());

        filled["components"][4]["component"]["min_values"] = json!(1);
        s.show_modal(&filled, &mut tx);
        s.submit_dialog(&mut tx);
        assert!(testing::next_call(&mut rx).is_none(), "a file is needed");
        s.choose_files(4, ["/tmp/a.png", "/tmp/b.txt", "/tmp/c.txt"].map(Into::into).to_vec());
        s.submit_dialog(&mut tx);
        let (_, r) = testing::next_call(&mut rx).unwrap();
        let data = &r.body.as_ref().unwrap()["data"];
        assert_eq!(data["components"][3]["component"]["values"], json!(["0", "1"]), "at most two");
        assert_eq!(data["attachments"], json!([{"id": "0", "filename": "a.png"}, {"id": "1", "filename": "b.txt"}]));
        assert_eq!((r.files.len(), r.files[0].content_type.as_str()), (2, "image/png"));
    }
}
