//! Server Discovery: public servers, by category or by words, and joining them.

use super::*;

const PAGE: usize = 24;

#[derive(Default)]
pub struct Discovery {
    query: TextEdit,
    category: Option<u64>,
    /// Ids and names; empty until they arrive.
    categories: Vec<(u64, String)>,
    found: Vec<Value>,
    total: u64,
    loading: bool,
    error: Option<String>,
    /// Counts searches, so that a slow answer to an old one is dropped.
    search: u64,
}

fn count(v: &Value, key: &str) -> u64 {
    v[key].as_u64().unwrap_or(0)
}

fn icon(g: &Value) -> Option<String> {
    let guild: crate::model::Guild = serde_json::from_value(g.clone()).ok()?;
    guild.icon_url()
}

impl State {
    pub(in crate::app) fn open_discovery(&mut self) {
        self.open_page(tr("Discover servers"), page);
        if self.servers.discovery.categories.is_empty() {
            self.call(Request::get("/discovery/categories?primary_only=true"), |s, result, _| {
                // Without them the search still works.
                let list = result.unwrap_or_default();
                s.servers.discovery.categories = list.as_array().into_iter().flatten().filter_map(|c| Some((c["id"].as_u64()?, c["name"].as_str()?.to_owned()))).collect();
            });
        }
        if self.servers.discovery.found.is_empty() {
            self.search_discovery(false);
        }
    }

    /// Starts over, or adds the next page.
    fn search_discovery(&mut self, more: bool) {
        let d = &mut self.servers.discovery;
        if more && d.loading {
            return;
        }
        if !more {
            d.found.clear();
            d.total = 0;
        }
        d.loading = true;
        d.error = None;
        d.search += 1;
        let (search, offset) = (d.search, d.found.len());
        let words: String = d.query.text.trim().chars().take(100).collect();
        let mut path = if words.is_empty() {
            format!("/discoverable-guilds?limit={PAGE}&offset={offset}")
        } else {
            format!("/discoverable-guilds/search?query={}&limit={PAGE}&offset={offset}", crate::model::percent_encode(&words))
        };
        if let Some(id) = d.category {
            path.push_str(&format!("&{}={id}", if words.is_empty() { "categories" } else { "category_id" }));
        }
        self.call(Request::get(path), move |s, result, _| {
            let d = &mut s.servers.discovery;
            if d.search != search {
                return;
            }
            d.loading = false;
            match result {
                Ok(v) => {
                    let list = v["guilds"].as_array().cloned().unwrap_or_default();
                    // A short page ends the list, whatever the total says.
                    d.total = if list.is_empty() { d.found.len() as u64 } else { count(&v, "total") };
                    for g in list {
                        if d.found.iter().all(|f| f["id"] != g["id"]) {
                            d.found.push(g);
                        }
                    }
                }
                Err(e) => d.error = Some(e),
            }
        });
    }

    fn preview_server(&mut self, id: &str) {
        self.call(Request::get(format!("/guilds/{id}/preview")), |s, result, tx| {
            let g = match result {
                Ok(g) => g,
                Err(e) => return s.overlays.notice = Some(tf!("Could not load the server: {e}", e = e)),
            };
            let words = |k: &str| g[k].as_str().unwrap_or_default().to_owned();
            let named = |k: &str| g[k].as_array().into_iter().flatten().filter_map(|e| e["name"].as_str()).take(12).collect::<Vec<_>>().join(", ");
            let mut fields = vec![Field::note(tf!("{online} online · {members} members", online = count(&g, "approximate_presence_count"), members = count(&g, "approximate_member_count")))];
            let about = words("description");
            fields.extend((!about.is_empty()).then(|| Field::note(about)));
            fields.extend(crate::app::people::profile::created(&words("id")).map(|day| Field::note(tf!("Made on {day}", day = day))));
            for (label, list) in [(tr("Emoji"), named("emojis")), (tr("Stickers"), named("stickers"))] {
                fields.extend((!list.is_empty()).then(|| Field::note(format!("{label}: {list}"))));
            }
            let joined = s.guilds.list().iter().any(|have| have.id == words("id"));
            let id = words("id");
            let action = if joined { tr("Open") } else { tr("Join") };
            s.open_dialog(Dialog::new(words("name"), action, fields, move |s, _, tx| s.join_public(&id, tx)), tx);
        });
    }

    /// Joins a server found here, or opens it when we're in it.
    fn join_public(&mut self, id: &str, tx: &mut Tx) {
        self.close_dialog();
        if self.guilds.list().iter().any(|g| g.id == id) {
            self.close_page();
            return self.visit_guild(id, tx);
        }
        let guild = json!({"id": id});
        self.call(Request::put(format!("/guilds/{id}/members/@me?lurker=false"), json!({})), move |s, result, tx| match result {
            Ok(_) => {
                s.close_page();
                s.await_guild(&guild, tx);
            }
            Err(e) => s.overlays.notice = Some(tf!("Could not join: {e}", e = e)),
        });
    }
}

fn page(s: &State, p: &Pal) -> El {
    let d = &s.servers.discovery;
    let search = row()
        .w_full()
        .gap(sc(8.0))
        .center_y()
        .child(
            text_input(&d.query, body_style())
                .key("discovery-search")
                .label(tr("Search public servers"))
                .placeholder(tr("Search public servers"), p.muted)
                .color(p.text)
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .padding(sc(10.0))
                .radius(sc(4.0))
                .fill(p.input)
                .on_edit(|s: &mut State| &mut s.servers.discovery.query)
                .on_submit(|s: &mut State, _: &mut Tx| s.search_discovery(false)),
        )
        .child(button("discovery-go", tr("Search"), Tone::Primary, p, |s, _| s.search_discovery(false)));
    let chip = |key: String, name: &str, id: Option<u64>| {
        segment(&key, name, d.category == id, p, move |s: &mut State| {
            s.servers.discovery.category = id;
            s.search_discovery(false);
        })
    };
    let chips = row().w_full().flex_wrap().gap(sc(6.0)).child(chip("discovery-all".into(), tr("All"), None)).children(d.categories.iter().map(|(id, name)| chip(format!("discovery-{id}"), name, Some(*id))));
    let rows = d.found.iter().map(|g| {
        let of = |k: &str| g[k].as_str().unwrap_or_default().to_owned();
        let (id, name) = (of("id"), of("name"));
        let joined = s.guilds.list().iter().any(|have| have.id == id);
        let (a, b) = (id.clone(), id.clone());
        row()
            .key(format!("discovered-{id}"))
            .w_full()
            .padding(sc(14.0))
            .gap(sc(14.0))
            .center_y()
            .radius(sc(8.0))
            .fill(p.side)
            .border(1.0, p.edge)
            .child(avatar(s, &name, &id, 48.0, icon(g), p))
            .child(
                col()
                    .w(0.0)
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(sc(3.0))
                    .child(text(name.clone()).font(style(16.0, 700.0)).color(p.text).w_full().max_lines(1))
                    .child(text(of("description")).font(style(14.0, 400.0)).color(p.body).w_full().wrap().max_lines(2))
                    .child(text(tf!("{online} online · {members} members", online = count(g, "approximate_presence_count"), members = count(g, "approximate_member_count"))).font(style(12.0, 500.0)).color(p.muted)),
            )
            .child(button(format!("discovery-preview-{id}"), tr("Preview"), Tone::Plain, p, move |s, _| s.preview_server(&a)))
            .child(button(format!("discovery-join-{id}"), if joined { tr("Open") } else { tr("Join") }, Tone::Primary, p, move |s, tx| s.join_public(&b, tx)))
    });
    let note = |words: String, color| text(words).font(style(14.0, 500.0)).color(color).w_full().wrap();
    let mut out = col().w_full().gap(sc(12.0)).child(search).child(chips).children(rows);
    if let Some(e) = &d.error {
        out = out.child(note(e.clone(), p.danger));
    }
    if d.loading {
        out = out.child(note(tr("Loading…").into(), p.muted));
    } else if d.error.is_some() || (d.found.len() as u64) < d.total {
        let label = if d.error.is_some() { tr("Try again") } else { tr("Load more") };
        out = out.child(row().child(button("discovery-more", label, Tone::Plain, p, |s, _| s.search_discovery(true))));
    } else if d.found.is_empty() {
        out = out.child(note(tr("No public servers match.").into(), p.muted));
    }
    out
}

pub(in crate::app) fn scene_discovery(s: &mut State) {
    scene_main(s);
    let d = &mut s.servers.discovery;
    d.categories = vec![(1, "Gaming".into()), (2, "Music".into()), (5, "Science & Tech".into())];
    d.total = 60;
    d.found = vec![
        json!({"id": "700", "name": "Shader School", "description": "Learn to light a scene, from the first triangle to global illumination, with weekly challenges and patient teachers.", "icon": null, "approximate_member_count": 48210, "approximate_presence_count": 3911}),
        json!({"id": "701", "name": "Pixel Art", "description": "Small pictures, big fun.", "icon": null, "approximate_member_count": 9120, "approximate_presence_count": 640}),
    ];
    s.open_page(tr("Discover servers"), page);
}

#[cfg(test)]
mod tests {
    use super::super::super::rest::testing;
    use super::*;

    #[test]
    fn searching_pages_and_joining() {
        let (mut s, mut rx) = testing::state();
        let mut tx = Tx::default();
        s.open_discovery();
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!(r.path, "/discovery/categories?primary_only=true");
        s.answer_call(id, Ok(json!([{"id": 1, "name": "Gaming", "is_primary": true}])), &mut tx);
        let (old, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!(r.path, "/discoverable-guilds?limit=24&offset=0");
        s.servers.discovery.query.text = "pixel art".into();
        s.servers.discovery.category = Some(1);
        s.search_discovery(false);
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!(r.path, "/discoverable-guilds/search?query=pixel%20art&limit=24&offset=0&category_id=1");
        s.answer_call(old, Ok(json!({"guilds": [{"id": "9"}], "total": 1})), &mut tx);
        assert!(s.servers.discovery.found.is_empty(), "an answer to the search before");
        s.answer_call(id, Ok(json!({"guilds": [{"id": "700", "name": "A"}], "total": 2})), &mut tx);
        s.search_discovery(true);
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert!(r.path.contains("offset=1"));
        s.answer_call(id, Ok(json!({"guilds": [], "total": 2})), &mut tx);
        assert_eq!((s.servers.discovery.found.len(), s.servers.discovery.total), (1, 1));
        s.join_public("700", &mut tx);
        let (id, r) = testing::next_call(&mut rx).unwrap();
        assert_eq!((r.method, r.path.as_str()), ("PUT", "/guilds/700/members/@me?lurker=false"));
        s.answer_call(id, Ok(Value::Null), &mut tx);
        assert_eq!(s.servers.awaited.as_deref(), Some("700"));
    }
}
