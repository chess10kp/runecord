//! Drawing components, and the list that menus pick from.

use super::*;

/// Choosing in a menu that takes several values or whole-server entities.
pub(in crate::app) struct Picker {
    message: String,
    component: Value,
    query: TextEdit,
    picked: Vec<String>,
}

fn emoji_label(v: &Value) -> Option<String> {
    let name = v["name"].as_str()?;
    Some(if v["id"].is_string() { format!(":{name}:") } else { name.to_owned() })
}

fn media_url(v: &Value) -> Option<String> {
    v["proxy_url"].as_str().or_else(|| v["url"].as_str()).filter(|u| u.starts_with("https://")).map(str::to_owned)
}

impl State {
    fn offered(&self, component: &Value) -> Vec<(String, String)> {
        if component["type"] == kind::STRING_SELECT {
            string_options(component)
        } else {
            self.component_entities(component)
        }
    }

    pub(super) fn open_picker(&mut self, message: &str, component: &Value) {
        let defaults: Vec<String> = if component["type"] == kind::STRING_SELECT {
            let options = component["options"].as_array().into_iter().flatten();
            options.filter(|o| o["default"] == true).filter_map(|o| o["value"].as_str().map(str::to_owned)).collect()
        } else {
            let given = component["default_values"].as_array().into_iter().flatten();
            given.filter_map(|v| v["id"].as_str().map(str::to_owned)).collect()
        };
        self.components.picker = Some(Picker {
            message: message.to_owned(),
            component: component.clone(),
            query: TextEdit::default(),
            picked: defaults,
        });
        let title = component["placeholder"].as_str().filter(|p| !p.is_empty()).unwrap_or(tr("Make a choice"));
        self.open_page(title.to_owned(), picker_page);
    }

    pub(super) fn toggle_pick(&mut self, value: &str) {
        let Some(k) = &mut self.components.picker else { return };
        let max = k.component["max_values"].as_u64().unwrap_or(1) as usize;
        if let Some(at) = k.picked.iter().position(|v| v == value) {
            k.picked.remove(at);
        } else if max == 1 {
            k.picked = vec![value.to_owned()];
        } else if k.picked.len() < max {
            k.picked.push(value.to_owned());
        }
    }

    pub(super) fn submit_picker(&mut self, tx: &mut Tx) {
        let Some(k) = &self.components.picker else { return };
        let min = k.component["min_values"].as_u64().unwrap_or(1) as usize;
        if k.picked.len() < min {
            return self.toast(if min == 1 { tr("Choose something first").into() } else { tf!("Choose at least {min}", min = min) });
        }
        let Some(k) = self.components.picker.take() else { return };
        self.close_page();
        self.use_component(&k.message, &k.component, Some(k.picked), tx);
    }
}

fn picker_page(s: &State, p: &Pal) -> El {
    let mut list = col().w_full().max_w(sc(560.0)).gap(sc(4.0));
    let Some(k) = &s.components.picker else { return list };
    let options = s.offered(&k.component);
    let entities = k.component["type"] != kind::STRING_SELECT;
    if entities || options.len() > 10 {
        list = list.child(
            text_input(&k.query, body_style())
                .key("component-search")
                .label(tr("Search"))
                .placeholder(tr("Search"), p.muted)
                .color(p.text)
                .w_full()
                .padding(sc(10.0))
                .radius(sc(6.0))
                .fill(p.composer)
                .on_edit(|s: &mut State| match &mut s.components.picker {
                    Some(k) => &mut k.query,
                    None => &mut s.overlays.scratch,
                })
                .on_input_change(|s: &mut State, _: &mut Tx| {
                    // Members who haven't been loaded are found by name.
                    let typed = s.components.picker.as_ref().map(|k| k.query.text.trim().to_lowercase());
                    if let Some(typed) = typed {
                        s.look_up_members(&typed);
                    }
                }),
        );
    }
    let query = k.query.text.trim().to_lowercase();
    let shown = options.into_iter().filter(|(_, label)| label.to_lowercase().contains(&query)).take(100);
    for (value, label) in shown {
        let on = k.picked.contains(&value);
        list = list.child(
            super::super::dialog::option_row(format!("pick-{value}"), "checkbox", &label, on, p)
                .on_press(move |s: &mut State| s.toggle_pick(&value)),
        );
    }
    list.child(row().w_full().justify_end().pt(sc(8.0)).child(button("component-submit", tr("Done"), Tone::Primary, p, |s, tx| s.submit_picker(tx))))
}

/// The components of a message, below its text.
pub(in crate::app) fn message_components(s: &State, m: &Message, p: &Pal) -> Vec<El> {
    m.components.iter().enumerate().filter_map(|(i, c)| component(s, m, c, &format!("{}-{i}", m.id), p)).collect()
}

fn component(s: &State, m: &Message, c: &Value, at: &str, p: &Pal) -> Option<El> {
    let kids = |v: &Value| -> Vec<El> {
        let list = v.as_array().into_iter().flatten().enumerate();
        list.filter_map(|(i, c)| component(s, m, c, &format!("{at}-{i}"), p)).collect()
    };
    let covered = |what: &str| {
        let key = State::cover_key(&m.id, what);
        (c["spoiler"] == true && s.is_covered(key)).then_some(key)
    };
    Some(match c["type"].as_u64()? {
        kind::ROW => row().w_full().flex_wrap().gap(sc(8.0)).children(kids(&c["components"])),
        kind::BUTTON => button_view(s, m, c, at, p),
        kind::STRING_SELECT | kind::USER_SELECT..=kind::CHANNEL_SELECT => select_view(s, m, c, at, p),
        kind::TEXT => col().w_full().gap(sc(2.0)).children(reading::prose(s, &m.id, c["content"].as_str()?, &m.mentions, p)),
        kind::SECTION => row()
            .w_full()
            .gap(sc(12.0))
            .child(col().grow(1.0).shrink().gap(sc(4.0)).children(kids(&c["components"])))
            .children(component(s, m, &c["accessory"], &format!("{at}-a"), p)),
        kind::THUMBNAIL => match covered(at) {
            Some(key) => reading::cover(key, p),
            None => picture(s, &c["media"], c["description"].as_str(), 85.0, 85.0, at, p)?,
        },
        kind::GALLERY => {
            let items = c["items"].as_array()?;
            let width = if items.len() == 1 { 400.0 } else { 196.0 };
            row().w_full().flex_wrap().gap(sc(8.0)).children(items.iter().enumerate().filter_map(|(i, item)| {
                let at = format!("{at}-{i}");
                let key = State::cover_key(&m.id, &at);
                if item["spoiler"] == true && s.is_covered(key) {
                    return Some(reading::cover(key, p));
                }
                picture(s, &item["media"], item["description"].as_str(), width, 300.0, &at, p)
            }))
        }
        kind::FILE => {
            if let Some(key) = covered(at) {
                return Some(reading::cover(key, p));
            }
            let url = c["file"]["url"].as_str().filter(|u| u.starts_with("https://"))?.to_owned();
            let name = c["name"].as_str().unwrap_or(tr("File")).to_owned();
            row().child(button(format!("file-{at}"), &tf!("Open {name}", name = name), Tone::Plain, p, move |s, tx| s.follow_link(&url, tx)))
        }
        kind::SEPARATOR => {
            let gap = if c["spacing"] == 2 { 12.0 } else { 4.0 };
            let line = el().w_full().h(sc(1.0)).fill(if c["divider"] == false { Color::TRANSPARENT } else { p.edge });
            col().w_full().py(sc(gap)).child(line)
        }
        kind::CONTAINER => {
            if let Some(key) = covered(at) {
                return Some(reading::cover(key, p));
            }
            let accent = c["accent_color"].as_u64().map(|v| rgb(v as u32));
            let bar = accent.map(|a| el().w(sc(4.0)).h_full().fill(a));
            let inside = col().grow(1.0).shrink().padding(sc(12.0)).gap(sc(8.0)).children(kids(&c["components"]));
            row().w_full().max_w(sc(520.0)).radius(sc(8.0)).fill(p.side).border(1.0, p.edge).children(bar).child(inside)
        }
        // Newer kinds are named, so a message is never blank.
        _ => text(tr("This part of the message can't be shown here.")).font(style(13.0, 400.0)).color(p.muted),
    })
}

fn button_view(s: &State, m: &Message, c: &Value, at: &str, p: &Pal) -> El {
    let style_id = c["style"].as_u64().unwrap_or(2);
    let custom = c["custom_id"].as_str().unwrap_or_default();
    let waiting = !custom.is_empty() && s.is_waiting(&m.id, custom);
    let off = c["disabled"] == true || waiting;
    let mut words: Vec<String> = emoji_label(&c["emoji"]).into_iter().collect();
    words.extend(c["label"].as_str().filter(|l| !l.is_empty()).map(str::to_owned));
    if waiting {
        words.push("…".into());
    }
    if style_id == 5 {
        words.push("↗".into());
    }
    if style_id == 6 && words.is_empty() {
        words.push(tr("Open in store").into());
    }
    let label = words.join(" ");
    // White words have to show on these.
    let (green, red) = (super::super::c("#248046"), super::super::c("#da373c"));
    let (fill, hover) = match style_id {
        1 => (p.blurple, p.blurple_hover),
        3 => (green, green.brightness(0.85)),
        4 => (red, red.brightness(0.85)),
        _ => (p.hover, p.selected),
    };
    let mut b = outlined(el(), p)
        .key(format!("component-{at}"))
        .role("button")
        .label(label.clone())
        .focusable(true)
        .h(sc(32.0))
        .px(sc(14.0))
        .center()
        .radius(sc(6.0))
        .fill(fill)
        .child(text(label).font(style(14.0, 500.0)).color(if matches!(style_id, 1 | 3 | 4) { Color::WHITE } else { p.text }));
    if off {
        return b.usable(false);
    }
    b = if style_id == 2 || style_id > 4 { b.reacts(hover) } else { b.reacts_deep(hover) };
    let store = c["sku_id"].as_str().map(|sku| {
        let app = m.application_id.as_deref().unwrap_or(&m.author.id);
        format!("https://discord.com/application-directory/{app}/store/{sku}")
    });
    if let Some(url) = c["url"].as_str().map(str::to_owned).or(store) {
        return b.on_press(move |s: &mut State, tx: &mut Tx| s.follow_link(&url, tx));
    }
    let (id, c) = (m.id.clone(), c.clone());
    b.on_press(move |s: &mut State, tx: &mut Tx| s.use_component(&id, &c, None, tx))
}

fn select_view(s: &State, m: &Message, c: &Value, at: &str, p: &Pal) -> El {
    let custom = c["custom_id"].as_str().unwrap_or_default();
    let waiting = s.is_waiting(&m.id, custom);
    let off = c["disabled"] == true || waiting;
    let chosen: Vec<&str> = c["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|o| o["default"] == true)
        .filter_map(|o| o["label"].as_str())
        .collect();
    let label = if waiting {
        tr("Waiting for the app…").to_owned()
    } else if !chosen.is_empty() {
        chosen.join(", ")
    } else {
        c["placeholder"].as_str().filter(|t| !t.is_empty()).unwrap_or(tr("Make a selection")).to_owned()
    };
    let single = c["type"] == kind::STRING_SELECT && c["max_values"].as_u64().unwrap_or(1) == 1 && c["min_values"].as_u64() != Some(0);
    let (id, component, key) = (m.id.clone(), c.clone(), format!("component-{at}"));
    outlined(row(), p)
        .key(key.clone())
        .role("combobox")
        .has_popup(if single { rune::HasPopup::Menu } else { rune::HasPopup::Dialog })
        .label(label.clone())
        .focusable(true)
        .w_full()
        .max_w(sc(400.0))
        .h(sc(40.0))
        .px(sc(12.0))
        .gap(sc(8.0))
        .center_y()
        .radius(sc(6.0))
        .fill(p.panel)
        .border(1.0, p.edge)
        .reacts(p.hover)
        .child(text(label).font(style(14.0, 400.0)).color(if chosen.is_empty() { p.muted } else { p.text }).grow(1.0))
        .child(text("▾").font(style(12.0, 600.0)).color(p.muted))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            if !single {
                return s.open_picker(&id, &component);
            }
            let items = string_options(&component).into_iter().map(|(value, label)| {
                let (id, component) = (id.clone(), component.clone());
                MenuItem::new(label, move |s, tx| s.use_component(&id, &component, Some(vec![value.clone()]), tx))
            });
            s.open_menu_from(key.clone(), items.collect(), tx)
        })
        .usable(!off)
}

fn picture(s: &State, media: &Value, about: Option<&str>, width: f32, height: f32, at: &str, p: &Pal) -> Option<El> {
    let url = media_url(media)?;
    let size = |k: &str| media[k].as_f64().filter(|n| *n > 0.0).map(|n| n as f32);
    let (w, h) = match (size("width"), size("height")) {
        (Some(w), Some(h)) => {
            let scale = (width / w).min(height / h).min(1.0);
            (w * scale, h * scale)
        }
        _ => (width, height.min(width)),
    };
    let open = media["url"].as_str().unwrap_or(&url).to_owned();
    let frame = ring_outside(el(), p)
        .key(format!("component-{at}"))
        .role("link")
        .label(about.filter(|a| !a.is_empty()).unwrap_or(tr("Picture")).to_owned())
        .focusable(true)
        .keyboard_focus_only()
        .size(sc(w), sc(h))
        .radius(sc(6.0))
        .fill(p.panel)
        .on_press(move |s: &mut State, tx: &mut Tx| s.follow_link(&open, tx));
    let frame = match s.assets.images.get(&url) {
        Some(img) => frame.pixels_fit(img.pixels(), SurfaceFit::Fit),
        None => frame,
    };
    Some(composing::emoji::wanting(frame, url))
}

fn scene_with(s: &mut State, components: Value) {
    scene_main(s);
    s.composing.take_reply();
    let mut list = s.timeline.messages.take("20");
    list.truncate(2);
    let bot = &mut list[1];
    bot.content = String::new();
    bot.referenced_message = None;
    bot.author = User { bot: true, ..demo_user("77", "Pizza Bot") };
    bot.components = components.as_array().cloned().unwrap_or_default();
    s.timeline.messages.replace("20", list);
}

pub(in crate::app) fn scene_components(s: &mut State) {
    scene_with(
        s,
        json!([
            {"type": 1, "components": [
                {"type": 2, "style": 1, "label": "Order", "custom_id": "a"},
                {"type": 2, "style": 2, "label": "Later", "custom_id": "b"},
                {"type": 2, "style": 3, "label": "Accept", "custom_id": "c"},
                {"type": 2, "style": 4, "label": "Cancel", "custom_id": "d", "disabled": true},
                {"type": 2, "style": 5, "label": "Menu", "url": "https://example.com"}]},
            {"type": 1, "components": [{"type": 3, "custom_id": "s", "placeholder": "Choose a topping", "options": [{"label": "Basil", "value": "b"}]}]},
            {"type": 1, "components": [{"type": 5, "custom_id": "u", "placeholder": "Who is eating?", "max_values": 5}]}
        ]),
    );
    s.timeline.messages.edit("20", |list| list[1].content = "What would you like?".into()).expect("scene channel");
}

pub(in crate::app) fn scene_layout(s: &mut State) {
    scene_with(
        s,
        json!([{"type": 17, "accent_color": 0xf0b232, "components": [
            {"type": 10, "content": "## Tonight's special\nA **margherita** with fresh basil."},
            {"type": 9, "components": [{"type": 10, "content": "Ready in 20 minutes\n-# Delivered warm"}],
                "accessory": {"type": 2, "style": 3, "label": "Order", "custom_id": "o"}},
            {"type": 14, "divider": true, "spacing": 1},
            {"type": 13, "file": {"url": "https://example.com/menu.pdf"}, "name": "menu.pdf"},
            {"type": 1, "components": [{"type": 6, "custom_id": "r", "placeholder": "Choose a role"}]}]}]),
    );
}
