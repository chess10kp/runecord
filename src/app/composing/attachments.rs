use crate::app::*;

impl State {
    /// The most one file and all files of a message may have here, in MiB, and who sets it.
    pub(in crate::app) fn upload_limits(&self) -> UploadCaps {
        let cfg = crate::config::get();
        // Discord's own numbers: its docs, "Upload Limits".
        let account = match self.session.me.as_ref().map_or(0, |me| me.premium_type) {
            2 => 500,
            1 | 3 => 50,
            _ => 10,
        };
        let server = self.location.channel.as_deref().and_then(|c| self.channel_guild(c)).and_then(|g| self.guilds.info(g)).map_or(0, |g| match g.premium_tier {
            0 | 1 => 0,
            2 => 50,
            _ => 100,
        });
        let (mut file_mb, mut by) = if server > account { (server, UploadCap::Server) } else { (account, UploadCap::Account) };
        if (1..file_mb).contains(&cfg.upload_file_limit_mb) {
            (file_mb, by) = (cfg.upload_file_limit_mb, UploadCap::Config);
        }
        let total_mb = match cfg.upload_total_limit_mb {
            0 => MOST_UPLOAD_MB,
            mb => mb.min(MOST_UPLOAD_MB),
        };
        UploadCaps { file_mb, total_mb, by }
    }

    fn attachment_total_size(&self) -> Option<u64> {
        self.composing
            .attachments()
            .iter()
            .try_fold(0u64, |total, file| total.checked_add(file.size?))
    }

    /// Why this file can't be sent yet.
    pub fn attachment_error(&self, file: &PendingAttachment) -> Option<String> {
        self.attachment_fault(file).or_else(|| is_checking(file).then(|| tr("Checking file…").into()))
    }

    /// What is wrong with this file, as far as it is known.
    pub(in crate::app) fn attachment_fault(&self, file: &PendingAttachment) -> Option<String> {
        let caps = self.upload_limits();
        if file.size.is_some_and(|size| size > caps.file_bytes()) {
            return Some(match caps.by {
                UploadCap::Account => tf!("Larger than the {mb} MiB your account can send.", mb = caps.file_mb),
                UploadCap::Server => tf!("Larger than the {mb} MiB this server allows.", mb = caps.file_mb),
                UploadCap::Config => tf!("Larger than the {mb} MiB set in config.toml.", mb = caps.file_mb),
            });
        }
        if let Some(error) = &file.error {
            return Some(error.clone());
        }
        let over = !is_checking(file) && self.attachment_total_size().is_some_and(|total| total > caps.total_bytes());
        over.then(|| tf!("Combined attachments exceed the {total_mb} MiB limit.", total_mb = caps.total_mb))
    }

    pub fn can_send(&self) -> bool {
        if self.location.channel.is_none() || self.composing.is_uploading() || self.slow_left() > 0 {
            return false;
        }
        let has_files = !self.composing.attachments().is_empty();
        if self.composing.draft().text.trim().is_empty() && !has_files {
            return false;
        }
        if has_files
            && self
                .composing
                .attachments()
                .iter()
                .any(|file| self.attachment_error(file).is_some())
        {
            return false;
        }
        true
    }

    /// The composer is on screen and takes files: a writable channel, no panel in its place
    /// and no upload in flight.
    pub fn can_attach(&self) -> bool {
        self.location.channel.is_some()
            && !self.chat_covered()
            && !self.composing.is_uploading()
            && !self.is_read_only_channel()
            && self.location.channel.as_deref().is_some_and(|c| self.can(c, perm::ATTACH_FILES))
    }

    /// Asks for files to attach to the next message.
    /// What the button beside the message box offers.
    pub(in crate::app) fn attach_menu(&self) -> Vec<menu::MenuItem> {
        use menu::MenuItem;
        let mut items = vec![
            MenuItem::new(tr("Attach files"), |s, tx| s.pick_attachments(tx)),
            MenuItem::new(tr("Create a poll"), |s, tx| s.create_poll(tx)),
        ];
        if self.can_record() {
            items.push(MenuItem::new(tr("Record a voice message"), |s, tx| s.start_recording(tx)));
        }
        items.extend(self.game_invite_items());
        items
    }

    pub(in crate::app) fn pick_attachments(&mut self, tx: &mut Tx) {
        if !self.can_attach() {
            return;
        }
        tx.open_files(
            FileDialogOptions {
                title: tr("Attach files to message").into(),
                ..Default::default()
            },
            |s: &mut State, result, _| match result {
                Ok(Some(paths)) => s.add_attachment_paths(paths),
                Ok(None) => {}
                Err(e) => s.overlays.notice = Some(tf!("File picker failed: {e}", e = e)),
            },
        );
    }

    pub fn add_attachment_paths(&mut self, paths: Vec<PathBuf>) {
        if self.composing.is_uploading() {
            return;
        }
        let max_file_bytes = self.upload_limits().file_bytes();
        let mut requests = Vec::new();
        for path in paths {
            if self
                .composing
                .attachments()
                .iter()
                .any(|file| matches!(&file.source, FileSource::Path(p) if *p == path))
            {
                continue;
            }
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "file".into());
            let source = FileSource::Path(path.clone());
            let id = self.composing.attach(|id| PendingAttachment {
                id,
                source,
                name,
                size: None,
                content_type: String::new(),
                loading: true,
                error: None,
                preview: None,
            });
            requests.push(FileRequest { id, path });
        }
        if !requests.is_empty() {
            self.overlays.notice = None;
            self.cmd(Cmd::InspectFiles {
                files: requests,
                max_file_bytes,
            });
        }
    }

    /// Attaches the files or image a paste carries. `false` leaves the paste to the editor.
    pub fn paste_attachments(&mut self, content: &ClipboardContent) -> bool {
        if !self.can_attach() {
            return false;
        }
        if !content.files().is_empty() {
            self.add_attachment_paths(content.files().to_vec());
            return true;
        }
        // Next to real text (copied spreadsheet cells) an image is only a rendering of it, but
        // a browser's "Copy image" may add the image's address, which is not what was meant.
        let text = content.text().trim();
        let address = (text.starts_with("https://") || text.starts_with("http://"))
            && !text.contains(char::is_whitespace);
        match content.image() {
            Some(image) if text.is_empty() || address => {
                self.add_pasted_image(image.png().into());
                true
            }
            _ => false,
        }
    }

    pub(in crate::app) fn add_pasted_image(&mut self, png: Arc<[u8]>) {
        self.overlays.notice = None;
        let preview = self
            .assets.cache
            .as_ref()
            .map(|cache| cache.load_scaled(png.clone(), 64.0, 1.0));
        self.composing.attach(|id| PendingAttachment {
            id,
            name: "image.png".into(),
            size: Some(png.len() as u64),
            content_type: "image/png".into(),
            loading: false,
            error: None,
            preview,
            source: FileSource::Memory(png),
        });
    }

    pub fn remove_attachment(&mut self, id: u64) {
        self.composing.remove_attachment(id);
    }

    /// Stops the open channel's upload; its text and files stay in the box.
    pub fn cancel_upload(&mut self) {
        if let Some(nonce) = self.composing.cancel_upload() {
            self.cmd(Cmd::CancelSend { nonce });
        }
    }

    pub(in crate::app) fn files_inspected(&mut self, files: Vec<worker::InspectedFile>) {
        for inspected in files {
            let preview = inspected.preview.and_then(|bytes| {
                self.assets.cache
                    .as_ref()
                    .map(|cache| cache.load_scaled(bytes, 64.0, 1.0))
            });
            if let Some(file) = self.draft_files().find(|file| file.id == inspected.id)
            {
                file.name = inspected.name;
                file.size = inspected.size;
                file.content_type = inspected.content_type;
                file.loading = false;
                file.error = inspected.error;
                file.preview = preview;
            }
        }
    }
}

pub(in crate::app) fn attachment_size(size: Option<u64>) -> String {
    match size {
        None => tr("Checking size…").into(),
        Some(bytes) if bytes < 1024 => format!("{bytes} B"),
        Some(bytes) if bytes < 1024 * 1024 => format!("{:.1} KiB", bytes as f64 / 1024.0),
        Some(bytes) => format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0)),
    }
}

pub(in crate::app) fn composer_attachments(s: &State, p: &Pal) -> Option<El> {
    if s.composing.attachments().is_empty() {
        return None;
    }
    let mut list = col().w_full().gap(sc(4.0));
    for file in s.composing.attachments() {
        let id = file.id;
        let mut detail = col().w(0.0).grow(1.0).min_w(0.0).gap(sc(2.0)).child(
            text(format!("{} · {}", file.name, attachment_size(file.size)))
                .font(style(13.0, 500.0))
                .color(p.text)
                .w_full()
                .max_lines(1),
        );
        // Under the name where both don't fit on a line.
        let mut options = (!s.composing.is_uploading()).then(|| media::pending_buttons(s, id, p));
        if s.is_narrow() {
            detail = detail.children(options.take());
        }
        if let Some(error) = s.attachment_fault(file) {
            detail = detail.child(
                text(error)
                    .font(style(11.0, 500.0))
                    .color(p.danger)
                    .w_full()
                    .wrap(),
            );
        }
        let icon = match &file.preview {
            Some(img) => el()
                .size(sc(36.0), sc(36.0))
                .radius(sc(4.0))
                .pixels_fit(img.pixels(), SurfaceFit::Fit),
            None => el()
                .size(sc(36.0), sc(36.0))
                .center()
                .radius(sc(4.0))
                .fill(p.hover)
                .child(text("▤").font(style(16.0, 500.0)).color(p.muted)),
        };
        let mut row = row()
            .key(format!("upload-file-{}", file.id))
            .w_full()
            .gap(sc(8.0))
            .px(sc(8.0))
            .py(sc(5.0))
            .center_y()
            .radius(sc(6.0))
            .fill(p.rail)
            .child(icon)
            .child(detail);
        if !s.composing.is_uploading() {
            row = row.children(options).child(
                keyed(el())
                    .key(format!("remove-upload-{}", file.id))
                    .role("button")
                    .label(tf!("Remove {name}", name = file.name))
                    .h(sc(28.0))
                    .px(sc(8.0))
                    .center()
                    .radius(sc(4.0))
                    .reacts(p.selected)
                    .child(text("✕").font(style(13.0, 600.0)).color(p.muted))
                    .on_press(move |s: &mut State| s.remove_attachment(id)),
            );
        }
        list = list.child(row);
    }
    if s.composing.is_uploading() {
        list = list.child(
            row()
                .gap(sc(8.0))
                .center_y()
                .child(text(tr("Sending…")).font(style(12.0, 400.0)).color(p.muted))
                .child(dialog::button("cancel-upload", tr("Cancel upload"), dialog::Tone::Plain, p, |s, _| {
                    s.cancel_upload()
                })),
        );
    }
    Some(list)
}

fn is_checking(file: &PendingAttachment) -> bool {
    file.loading || file.size.is_none()
}
