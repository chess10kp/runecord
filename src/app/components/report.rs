//! Discord's report flow: menus it sends, walked one question at a time.

use super::*;

pub(in crate::app) struct Report {
    kind: &'static str,
    target: Value,
    menu: Value,
    /// Questions passed so far, the shown one last.
    path: Vec<u64>,
    /// Checked or chosen answers, by element.
    answers: HashMap<String, Vec<String>>,
    typed: HashMap<String, TextEdit>,
    sending: bool,
}

impl Report {
    fn node(&self) -> &Value {
        let id = self.path.last().map(u64::to_string).unwrap_or_default();
        &self.menu["nodes"][id]
    }
}

fn elements(node: &Value) -> impl Iterator<Item = &Value> {
    node["elements"].as_array().into_iter().flatten()
}

impl State {
    pub(super) fn start_report(&mut self, kind: &'static str, target: Value) {
        self.call(Request::get(format!("/reporting/menu/{kind}")), move |s, result, _| match result {
            Ok(menu) if menu["root_node_id"].is_u64() => s.show_report(kind, target, menu),
            Ok(_) => s.overlays.notice = Some(tr("Discord sent a report form runecord can't read.").into()),
            Err(e) => s.overlays.notice = Some(tf!("Could not start a report: {e}", e = e)),
        });
    }

    fn show_report(&mut self, kind: &'static str, target: Value, menu: Value) {
        let root = menu["root_node_id"].as_u64().unwrap_or(0);
        self.components.report = Some(Report {
            kind,
            target,
            menu,
            path: vec![root],
            answers: HashMap::new(),
            typed: HashMap::new(),
            sending: false,
        });
        self.open_page(tr("Report"), page);
    }

    fn report_go(&mut self, node: u64) {
        if let Some(r) = &mut self.components.report {
            r.path.push(node);
            if r.node()["is_auto_submit"] == true {
                self.submit_report();
            }
        }
    }

    fn submit_report(&mut self) {
        let Some(r) = self.components.report.as_mut().filter(|r| !r.sending) else { return };
        r.sending = true;
        let mut elements = r.answers.clone();
        elements.extend(r.typed.iter().map(|(k, t)| (k.clone(), vec![t.text.trim().to_owned()])));
        let mut body = json!({
            "version": r.menu["version"],
            "variant": r.menu["variant"],
            "name": r.kind,
            "language": r.menu["language"].as_str().unwrap_or("en"),
            "breadcrumbs": r.path,
            "elements": elements,
        });
        for (k, v) in r.target.as_object().into_iter().flatten() {
            body[k] = v.clone();
        }
        let path = format!("/reporting/{}", r.kind);
        self.call(Request::post(path, body), |s, result, _| {
            let Some(r) = &mut s.components.report else { return };
            r.sending = false;
            let end = if result.is_ok() { "success_node_id" } else { "fail_node_id" };
            if let Some(node) = r.menu[end].as_u64().filter(|n| r.menu["nodes"][n.to_string()].is_object()) {
                r.path = vec![node];
            } else {
                s.close_page();
                s.components.report = None;
            }
            match result {
                Ok(_) => s.toast(tr("Report sent")),
                Err(e) => s.overlays.notice = Some(tf!("The report wasn't sent: {e}", e = e)),
            }
        });
    }

    fn report_done(&mut self) {
        self.components.report = None;
        self.close_page();
    }

    fn report_next(&mut self) {
        let Some(r) = &self.components.report else { return };
        let node = r.node();
        let checks: Vec<&str> = elements(node).filter(|e| e["type"] == "checkbox").filter_map(|e| e["name"].as_str()).collect();
        let answered = |k: &&str| r.answers.get(*k).is_some_and(|a| !a.is_empty());
        if node["is_multi_select_required"] == true && !checks.iter().any(answered) {
            return self.toast(tr("Choose at least one answer"));
        }
        match (node["button"]["type"].as_str(), node["button"]["target"].as_u64()) {
            (Some("next"), Some(target)) => self.report_go(target),
            (Some("submit"), _) => self.submit_report(),
            _ => self.report_done(),
        }
    }
}

fn page(s: &State, p: &Pal) -> El {
    let mut out = col().w_full().max_w(sc(560.0)).gap(sc(8.0));
    let Some(r) = &s.components.report else { return out };
    let node = r.node();
    let words = |v: &Value, size: f32, weight: f32, color: Color| {
        let t = v.as_str().filter(|t| !t.is_empty())?;
        Some(text(t.to_owned()).font(style(size, weight)).color(color).w_full().wrap())
    };
    out = out
        .children(words(&node["header"], 20.0, 700.0, p.text))
        .children(words(&node["subheader"], 14.0, 400.0, p.muted))
        .children(words(&node["info"], 14.0, 400.0, p.body));
    for (i, child) in node["children"].as_array().into_iter().flatten().enumerate() {
        let (Some(label), Some(target)) = (child[0].as_str(), child[1].as_u64()) else { continue };
        out = out.child(
            row()
                .key(format!("report-{i}"))
                .role("button")
                .label(label.to_owned())
                .focusable(true)
                .w_full()
                .min_h(sc(44.0))
                .px(sc(12.0))
                .center_y()
                .radius(sc(6.0))
                .fill(p.side)
                .reacts(p.hover)
                .child(text(label.to_owned()).font(style(15.0, 500.0)).color(p.text).grow(1.0).wrap())
                .child(text("›").font(style(18.0, 500.0)).color(p.muted))
                .on_press(move |s: &mut State| s.report_go(target)),
        );
    }
    for e in elements(node) {
        out = out.children(element(r, e, p));
    }
    let mut foot = row().w_full().gap(sc(8.0)).justify_end().pt(sc(8.0));
    if r.path.len() > 1 {
        foot = foot.child(button("report-back", tr("Back"), Tone::Plain, p, |s, _| {
            if let Some(r) = &mut s.components.report {
                r.path.pop();
            }
        }));
    }
    let next = match node["button"]["type"].as_str() {
        Some("submit") if r.sending => Some(tr("Sending…")),
        Some("submit") => Some(tr("Submit report")),
        Some("next") => Some(tr("Next")),
        Some("done" | "cancel") => Some(tr("Done")),
        _ => None,
    };
    if let Some(label) = next {
        foot = foot.child(button("report-next", label, Tone::Primary, p, |s, _| s.report_next()));
    }
    out.child(foot)
}

fn element(r: &Report, e: &Value, p: &Pal) -> Vec<El> {
    let name = e["name"].as_str().unwrap_or_default().to_owned();
    let picked = |v: &str| r.answers.get(&name).is_some_and(|a| a.iter().any(|x| x == v));
    let line = |t: String| text(t).font(style(14.0, 400.0)).color(p.body).w_full().wrap();
    let data = &e["data"];
    let pick = |value: &str, label: String, many: bool| {
        let (element, v) = (name.clone(), value.to_owned());
        let role = if many { "checkbox" } else { "radio" };
        super::super::dialog::option_row(format!("report-{name}-{value}"), role, &label, picked(value), p).on_press(move |s: &mut State| {
            let Some(r) = &mut s.components.report else { return };
            let list = r.answers.entry(element.clone()).or_default();
            match list.iter().position(|x| *x == v) {
                Some(at) => _ = list.remove(at),
                None if many => list.push(v.clone()),
                None => *list = vec![v.clone()],
            }
        })
    };
    match e["type"].as_str().unwrap_or_default() {
        "checkbox" => data
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let label = match c[2].as_str() {
                    Some(d) => format!("{} — {d}", c[1].as_str()?),
                    None => c[1].as_str()?.to_owned(),
                };
                Some(pick(c[0].as_str()?, label, true))
            })
            .collect(),
        "dropdown" => {
            let options = data["options"].as_array().into_iter().flatten();
            let title = data["title"].as_str().map(|t| line(t.to_owned()));
            title
                .into_iter()
                .chain(options.filter_map(|o| Some(pick(o["value"].as_str()?, o["label"].as_str()?.to_owned(), false))))
                .collect()
        }
        "free_text" => {
            static EMPTY: std::sync::OnceLock<TextEdit> = std::sync::OnceLock::new();
            let title = data["title"].as_str().unwrap_or(tr("Details")).to_owned();
            let edit = r.typed.get(&name).unwrap_or_else(|| EMPTY.get_or_init(TextEdit::default));
            let input = text_input(edit, body_style())
                .key(format!("report-{name}"))
                .label(title.clone())
                .color(p.text)
                .w_full()
                .h(sc(90.0))
                .padding(sc(10.0))
                .radius(sc(6.0))
                .fill(p.composer)
                .on_edit(move |s: &mut State| match &mut s.components.report {
                    Some(r) => r.typed.entry(name.clone()).or_default(),
                    None => &mut s.overlays.scratch,
                });
            vec![line(title), input]
        }
        "text" => data["body"].as_str().or_else(|| data["header"].as_str()).map(|t| line(t.to_owned())).into_iter().collect(),
        "external_link" => {
            let Some(url) = data["url"].as_str().filter(|u| u.starts_with("https://")).map(str::to_owned) else { return Vec::new() };
            let label = data["link_text"].as_str().unwrap_or(&url).to_owned();
            vec![row().child(button(format!("report-{name}"), &label, Tone::Plain, p, move |s, tx| s.follow_link(&url, tx)))]
        }
        // Previews and follow-up actions: runecord has those in its own menus.
        _ => Vec::new(),
    }
}

fn sample() -> Value {
    json!({"name": "message", "version": "1.0", "variant": "3", "root_node_id": 1, "success_node_id": 9, "fail_node_id": 8, "nodes": {
        "1": {"id": 1, "header": "What's happening?", "subheader": "Only you and Discord see this report.", "children": [["I don't like it", 2], ["Abuse or harassment", 3], ["Something else", 2]], "elements": []},
        "2": {"id": 2, "header": "Thanks for telling us", "children": [], "elements": [], "button": {"type": "submit"}},
        "3": {"id": 3, "header": "What kind of abuse?", "children": [], "is_multi_select_required": true, "button": {"type": "next", "target": 2},
            "elements": [{"name": "abuse", "type": "checkbox", "data": [["threat", "Threats"], ["hate", "Hate", "About who someone is"]]}]},
        "9": {"id": 9, "header": "Report received", "children": [], "elements": [], "button": {"type": "done"}}}})
}

pub(in crate::app) fn scene_report(s: &mut State) {
    scene_main(s);
    s.show_report("message", json!({}), sample());
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    #[test]
    fn a_report_sends_the_path_and_answers() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.start_report("message", json!({"channel_id": "20", "message_id": "1"}));
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!(r.path, "/reporting/menu/message");
        s.answer_call(id, Ok(sample()), &mut tx);
        s.report_go(3);
        s.report_next();
        assert_eq!(s.components.report.as_ref().unwrap().path, [1, 3], "an answer is required");
        let r = s.components.report.as_mut().unwrap();
        r.answers.insert("abuse".into(), vec!["hate".into()]);
        s.report_next();
        s.report_next();
        let (id, r) = testing::next_call(&mut rx).unwrap();
        let body = r.body.unwrap();
        assert_eq!((r.path.as_str(), &body["breadcrumbs"], &body["elements"]), ("/reporting/message", &json!([1, 3, 2]), &json!({"abuse": ["hate"]})));
        assert_eq!((&body["message_id"], &body["name"]), (&json!("1"), &json!("message")));
        s.answer_call(id, Ok(json!({"report_id": "5"})), &mut tx);
        assert_eq!(s.components.report.as_ref().unwrap().path, [9]);
        s.report_next();
        assert!(s.components.report.is_none() && s.overlays.pages.is_empty());
    }
}
