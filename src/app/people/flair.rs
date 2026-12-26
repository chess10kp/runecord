//! What people wear: avatar decorations, nameplates and server tags.

use super::*;

const CDN: &str = "https://cdn.discordapp.com";

fn decoration_url(u: &User) -> Option<String> {
    let asset = &u.avatar_decoration_data.as_ref()?.asset;
    // Without `passthrough` they are animations, which we show one picture of.
    (!asset.is_empty()).then(|| format!("{CDN}/avatar-decoration-presets/{asset}.png?size=96&passthrough=false"))
}

fn nameplate_url(u: &User) -> Option<String> {
    let asset = &u.collectibles.as_ref()?.nameplate.as_ref()?.asset;
    (!asset.is_empty()).then(|| format!("{CDN}/assets/collectibles/{asset}static.png"))
}

/// `picture`, an avatar of `size`, with the person's decoration around it.
pub(in crate::app) fn decorated(s: &State, u: &User, size: f32, picture: El) -> El {
    let Some(url) = decoration_url(u).filter(|_| crate::config::get().decorations) else { return picture };
    let over = -sc(size) * 0.1;
    let frame = el().pin(Some(over), Some(over), Some(over), Some(over)).a11y_hidden();
    let frame = match s.images.get(&url) {
        Some(img) => frame.pixels_fit(img.pixels(), SurfaceFit::Fit),
        None => frame,
    };
    el().child(picture).child(composing::emoji::wanting(frame.key(format!("decoration-{}", u.id)), url))
}

/// The picture behind a person's row in a list.
pub(in crate::app) fn nameplate(s: &State, u: &User) -> Option<El> {
    let url = nameplate_url(u).filter(|_| crate::config::get().decorations)?;
    let plate = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).radius(sc(4.0)).a11y_hidden();
    let plate = match s.images.get(&url) {
        // Dimmed, so that the name stays readable on any picture.
        Some(img) => plate.pixels_fit(img.pixels(), SurfaceFit::Fill).group_opacity(0.5, 0.5),
        None => plate,
    };
    Some(composing::emoji::wanting(plate.key(format!("nameplate-{}", u.id)), url))
}

/// The tag of the server a person shows they belong to.
pub(in crate::app) fn tag(s: &State, u: &User, p: &Pal) -> Option<El> {
    let home = u.primary_guild.as_ref().filter(|g| g.identity_enabled != Some(false) && crate::config::get().decorations)?;
    let word = home.tag.as_deref().filter(|t| !t.is_empty())?;
    let badge = home.identity_guild_id.as_deref().zip(home.badge.as_deref()).map(|(guild, badge)| {
        let url = format!("{CDN}/guild-tag-badges/{guild}/{badge}.png?size=16");
        let mark = el().size(sc(12.0), sc(12.0));
        let mark = match s.images.get(&url) {
            Some(img) => mark.pixels_fit(img.pixels(), SurfaceFit::Fit),
            None => mark,
        };
        composing::emoji::wanting(mark, url)
    });
    Some(
        row()
            .label(tf!("Server tag {word}", word = word))
            .h(sc(18.0))
            .px(sc(5.0))
            .gap(sc(3.0))
            .center_y()
            .radius(sc(4.0))
            .fill(p.hover)
            .children(badge)
            .child(text(word.to_owned()).font(style(11.0, 700.0)).color(p.text)),
    )
}

/// A person wearing everything, next to one who doesn't.
pub(in crate::app) fn scene_flair(s: &mut State) {
    scene_main(s);
    let dress = |u: &mut User| {
        *u = User {
            avatar_decoration_data: Some(Box::new(crate::model::Asset { asset: "a_demo".into() })),
            collectibles: Some(Box::new(crate::model::Collectibles { nameplate: Some(crate::model::Asset { asset: "nameplates/demo/".into() }) })),
            primary_guild: Some(Box::new(crate::model::PrimaryGuild { identity_enabled: Some(true), identity_guild_id: Some("100".into()), tag: Some("RUNE".into()), badge: Some("b".into()) })),
            ..u.clone()
        }
    };
    let who = s.current_messages()[0].author.id.clone();
    for m in s.messages.values_mut().flatten().filter(|m| m.author.id == who) {
        dress(&mut m.author);
    }
    for item in s.members.values_mut().flatten() {
        if let MemberItem::Member { user, .. } = item
            && user.id == who
        {
            dress(user);
        }
    }
    let worn = s.current_messages()[0].author.clone();
    let cache = ImageCache::new(Arc::new(|| {}));
    for (url, w, h, color) in [(decoration_url(&worn), 96, 96, [240, 180, 60]), (nameplate_url(&worn), 224, 42, [90, 60, 140])] {
        s.images.insert(url.unwrap(), cache.load(demo_png(w, h, color)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worn_things_have_their_addresses_and_odd_ones_are_ignored() {
        let u: User = serde_json::from_value(serde_json::json!({"id": "1",
            "avatar_decoration_data": {"asset": "a_x", "sku_id": "2"},
            "collectibles": {"nameplate": {"asset": "nameplates/a/b/", "palette": "sky"}},
            "primary_guild": {"identity_enabled": true, "tag": "ABCD"}})).unwrap();
        assert_eq!(decoration_url(&u).as_deref(), Some("https://cdn.discordapp.com/avatar-decoration-presets/a_x.png?size=96&passthrough=false"));
        assert_eq!(nameplate_url(&u).as_deref(), Some("https://cdn.discordapp.com/assets/collectibles/nameplates/a/b/static.png"));
        assert_eq!(u.primary_guild.unwrap().tag.as_deref(), Some("ABCD"));
        let odd: User = serde_json::from_value(serde_json::json!({"id": "1", "avatar_decoration_data": 3, "collectibles": {"nameplate": null}, "primary_guild": null})).unwrap();
        assert!(decoration_url(&odd).is_none() && nameplate_url(&odd).is_none());
    }
}
